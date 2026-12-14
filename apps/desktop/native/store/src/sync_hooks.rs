//! 读写连接上的同步钩子（规格 `docs/multi-device-sync.md` §3.4；WI-02）。
//!
//! ```text
//! conn_flag: 只属于这个连接
//! update_hook(op, db, table, rowid):   table == "sync_dirty" && op == INSERT → conn_flag = true，记下 rowid
//!                                      table == "sync_touch" && op == INSERT → 记下 rowid（不置 conn_flag）
//! rollback_hook():                     conn_flag = false；清空本事务的 TxState
//! commit_hook() -> bool:               conn_flag 为真（或本事务 flush 失败过）→ 清掉状态并否决提交
//!                                      否则清空 TxState，放行
//! sync::flush 成功后:                   conn_flag = false（[`ConnHooks::flushed`]）
//! ```
//!
//! 状态是一个原子字节（`DIRTY` 即 conn_flag、`ENGAGED`、`FAILED`）。没碰过同步记账的事务（从未开启同步的库
//! 永远如此）提交、回滚时只做一次原子读，不加锁（评审 R2-P2-04）；进程级计数 [`any_engaged`] 让 flush 在没有
//! 连接用同步记账时连注册表都不查。
//!
//! 作用是兜底「标了脏却忘了 flush」：触发器往 `sync_dirty` 插过行、而本事务没有 flush 掉，提交就被否决，
//! 不会出现「业务行已提交、发件表里没有」的状态。从未开启同步的库里触发器从不写 `sync_dirty`，钩子永远放行。
//!
//! **标脏的归属**（WI-03 评审 R1-P1-01）：触发器在库里，没有注册钩子的连接（外部工具、手工 SQL）写复制列时
//! 照样往 `sync_dirty` 插行，而 ADR §2.1 规定这类修改不同步。所以 flush 只认本连接本事务插入的行：
//! update_hook 记下每一行的 rowid（[`ConnHooks::take_marks`]），别的行不读、不删，留在表里作为「有未经 ATM 的
//! 直接修改」的证据（[`crate::sync::withheld`]）。
//!
//! 钩子里不执行任何 SQL。`TxState`（§6.1.2 的本事务状态：ltx、hlc、base、ops…）属于 WI-03 的 flush，
//! 这里只提供一个按连接存放、在提交与回滚时清空的槽位（[`ConnHooks::with_tx_state`]）。
//!
//! 保存点（WI-03 的处理）：`ROLLBACK TO SAVEPOINT` 不触发 rollback_hook，保存点里标的脏行被撤销后标志仍为真。
//! flush 看到标志为真时按记下的 rowid 复核，这些行都不在了就只清标志（[`crate::sync::flush`]），所以经 flush 的出口
//! 不会被误否决；`TxState` 却不随保存点回滚，flush 过的内容回滚掉以后它会与库不一致。所以生产代码不用保存点，
//! `tests/sync_exits.rs` 守着（出现即红）。
//!
//! 投影（WI-05）由 flush 调用。`store` 不依赖服务层，投影函数从外面注入：进程级默认值
//! [`crate::sync::set_projector`]，单个连接可以用 [`ConnHooks::set_projector`] 覆盖（测试用）。

use rusqlite::Connection;
use rusqlite::hooks::Action;
use std::any::Any;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

type TxSlot = Option<Box<dyn Any + Send>>;

/// 连接状态位：本事务有未落账的标脏。
const DIRTY: u8 = 1;
/// 本事务碰过同步记账（标过脏或建过 `TxState`）：提交、回滚时要清空。
const ENGAGED: u8 = 2;
/// 本事务的一次 flush 失败过：之后的 flush 一律报错，提交一律否决，直到回滚（评审 R2-P2-01）。
const FAILED: u8 = 4;

/// 此刻碰过同步记账的连接数。为 0 时 [`crate::sync::flush`] / [`crate::sync::settle`] 不查注册表、不加锁就返回，
/// 从未开启同步的库每次调用只多一次原子读（评审 R2-P2-04）。
static ENGAGED_CONNS: AtomicUsize = AtomicUsize::new(0);

/// 有没有连接正在用同步记账（flush 的快速路径）。
pub fn any_engaged() -> bool {
    ENGAGED_CONNS.load(Ordering::SeqCst) != 0
}

/// 一个读写连接的钩子状态。
#[derive(Default)]
pub struct ConnHooks {
    state: AtomicU8,
    /// 本事务里本连接插进 `sync_dirty` 的 rowid（按插入顺序）。
    marks: Mutex<Vec<i64>>,
    /// 本事务里本连接插进 `sync_touch` 的 rowid（外部修改的证据触发器，`sync_schema::WATCHED`）。flush 收回它们；
    /// 没收回就提交的（不经 flush 的出口）留在表里，按外部修改处理：出站暂停，宁可错停（评审 R7-P1-03）。
    touches: Mutex<Vec<i64>>,
    tx_state: Mutex<TxSlot>,
    projector: Mutex<Option<crate::sync::Projector>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl ConnHooks {
    /// 本事务里触发器标过脏、且还没有 flush。
    pub fn is_dirty(&self) -> bool {
        self.state.load(Ordering::SeqCst) & DIRTY != 0
    }

    /// 本事务碰过同步记账（标过脏或建过本事务状态）。从未开启同步的库永远为假。
    pub fn is_engaged(&self) -> bool {
        self.state.load(Ordering::SeqCst) & ENGAGED != 0
    }

    /// 本事务的一次 flush 失败过（之后的 flush 报错、提交被否决，直到回滚）。
    pub fn has_failed(&self) -> bool {
        self.state.load(Ordering::SeqCst) & FAILED != 0
    }

    /// flush 把本事务的标脏落账之后调用（WI-03）。
    pub fn flushed(&self) {
        self.state.fetch_and(!DIRTY, Ordering::SeqCst);
    }

    /// flush 失败时调用：锁存到本事务结束（评审 R2-P2-01）。
    pub(crate) fn failed(&self) {
        self.engage(FAILED);
    }

    fn engage(&self, bits: u8) {
        let before = self.state.fetch_or(bits | ENGAGED, Ordering::SeqCst);
        if before & ENGAGED == 0 {
            ENGAGED_CONNS.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// 本事务里本连接插进 `sync_dirty`、还没取走的 rowid。
    pub fn marks(&self) -> Vec<i64> {
        lock(&self.marks).clone()
    }

    /// 取走本事务里本连接插进 `sync_dirty` 的 rowid（flush 用；取走后清空）。
    pub fn take_marks(&self) -> Vec<i64> {
        std::mem::take(&mut *lock(&self.marks))
    }

    /// 本事务里本连接插进 `sync_touch`、还没收回的 rowid。
    pub fn touches(&self) -> Vec<i64> {
        lock(&self.touches).clone()
    }

    /// 取走本事务里本连接插进 `sync_touch` 的 rowid（flush 收回用）。
    pub fn take_touches(&self) -> Vec<i64> {
        std::mem::take(&mut *lock(&self.touches))
    }

    /// 本事务的状态槽：第一次访问时按 `T::default()` 建，提交或回滚时清空。槽里已经是别的类型时也重建。
    pub fn with_tx_state<T, R>(&self, f: impl FnOnce(&mut T) -> R) -> R
    where
        T: Any + Send + Default,
    {
        self.engage(0);
        let mut slot = lock(&self.tx_state);
        if !slot.as_ref().is_some_and(|s| s.is::<T>()) {
            *slot = Some(Box::new(T::default()));
        }
        let state = slot
            .as_mut()
            .and_then(|s| s.downcast_mut::<T>())
            .expect("the slot was just filled with T");
        f(state)
    }

    /// 这个连接上 flush 用的投影函数，覆盖进程级默认值；`None` 恢复默认。
    pub fn set_projector(&self, projector: Option<crate::sync::Projector>) {
        *lock(&self.projector) = projector;
    }

    pub(crate) fn projector(&self) -> Option<crate::sync::Projector> {
        *lock(&self.projector)
    }

    /// 本事务是否已经有状态（测试与诊断用）。
    pub fn has_tx_state(&self) -> bool {
        lock(&self.tx_state).is_some()
    }

    /// 事务结束：没碰过同步记账就什么都不做（不加锁）。
    fn end_tx(&self) {
        if self.state.swap(0, Ordering::SeqCst) & ENGAGED != 0 {
            ENGAGED_CONNS.fetch_sub(1, Ordering::SeqCst);
            *lock(&self.tx_state) = None;
            lock(&self.marks).clear();
            lock(&self.touches).clear();
        }
    }

    fn on_update(&self, action: Action, table: &str, rowid: i64) {
        if action == Action::SQLITE_INSERT && table == "sync_dirty" {
            self.engage(DIRTY);
            lock(&self.marks).push(rowid);
        } else if action == Action::SQLITE_INSERT && table == "sync_touch" {
            self.engage(0);
            lock(&self.touches).push(rowid);
        }
    }

    /// 返回 `true` 否决提交。没碰过同步记账的事务只有一次原子读。
    fn on_commit(&self) -> bool {
        let state = self.state.load(Ordering::SeqCst);
        if state == 0 {
            return false;
        }
        self.end_tx();
        state & (DIRTY | FAILED) != 0
    }

    fn on_rollback(&self) {
        if self.state.load(Ordering::SeqCst) != 0 {
            self.end_tx();
        }
    }
}

impl Drop for ConnHooks {
    /// 连接带着没结束的事务关闭（SQLite 回滚，但不调 rollback_hook）：计数照样减掉。
    fn drop(&mut self) {
        if *self.state.get_mut() & ENGAGED != 0 {
            ENGAGED_CONNS.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// 连接（按 `sqlite3*` 句柄的地址）到它的钩子状态。只存弱引用：连接关闭时钩子闭包随之释放，条目自然失效。
static REGISTRY: Mutex<Vec<(usize, Weak<ConnHooks>)>> = Mutex::new(Vec::new());

fn key(conn: &Connection) -> usize {
    // SAFETY: 只取句柄指针的数值当作连接的身份，不解引用、不经它调用 SQLite。
    unsafe { conn.handle() as usize }
}

/// 给一个读写连接注册钩子（[`crate::configure`] 对每个读写连接调用）。重复注册会换掉旧的状态。
pub fn install(conn: &Connection) -> rusqlite::Result<()> {
    let hooks = Arc::new(ConnHooks::default());
    let (u, c, r) = (hooks.clone(), hooks.clone(), hooks.clone());
    conn.update_hook(Some(
        move |action: Action, _db: &str, table: &str, rowid: i64| u.on_update(action, table, rowid),
    ))?;
    conn.commit_hook(Some(move || c.on_commit()))?;
    conn.rollback_hook(Some(move || r.on_rollback()))?;
    let k = key(conn);
    let mut reg = lock(&REGISTRY);
    reg.retain(|(at, w)| *at != k && w.strong_count() > 0);
    reg.push((k, Arc::downgrade(&hooks)));
    Ok(())
}

/// 这个连接的钩子状态；没有注册过（只读连接、迁移前的旁路连接）时为 `None`。
/// 返回的 `Arc` 只在当前事务里用，不要跨事务保存。
pub fn of(conn: &Connection) -> Option<Arc<ConnHooks>> {
    let k = key(conn);
    lock(&REGISTRY)
        .iter()
        .find(|(at, _)| *at == k)
        .and_then(|(_, w)| w.upgrade())
}
