//! 本机写入的捕获（ADR-019 §2.1、§2.6；规格 `docs/multi-device-sync.md` §2.3.1、§6.1；WI-03）。
//!
//! ```text
//! ① 业务 action 写业务行            触发器往 sync_dirty 标脏（§3.3），update_hook 置连接标志（§3.4）
//! ② flush(tx)                      读本连接本事务标的 sync_dirty 行 → 按事务末尾的当前行组镜像 → sync_heads / sync_acts / sync_rows
//!                                  → 引用闭包 → 拆成事务记录写进 sync_outbox → 清 sync_dirty 与标志 → 投影（WI-05）
//! ③ 读最终返回视图                  `Work::view` 开头先 settle（服务层）
//! ④ 心跳续租 → flush 再一次         投影又变了就是 SYNC_FLUSH_ORDER（服务层）
//! ⑤ 存回执；⑥ 提交                  run_write 提交前再 settle 一次；commit_hook 兜底「忘了 flush」
//! ```
//!
//! 没注册钩子的连接（外部工具、手工 SQL）写入时触发器照样标脏，只是没有 flush：已经提交的 `sync_dirty` 行就是
//! 「改过、还没发出」。每一轮同步先把它们收归自己的事务（[`lifecycle::adopt`]），按当前行作为普通修改发出。flush
//! 只认 update_hook 记下的本连接的行，所以 ATM 的写入只发自己改的，不受外部那些行的数量与内容影响。
//!
//! 从未开启同步的库：`sync_scope` 是空的，触发器不写 `sync_dirty`，没有连接碰过同步记账；进程里也没有别的连接
//! 在用同步记账时，[`flush`] / [`settle`] 只做一次原子读就返回，提交钩子也只做一次原子读：不进入捕获 SQL、锁和
//! 事务记账路径。这是结构上的保证，没有做耗时实测。
//!
//! 本事务的状态（[`state::TxState`]：ltx、hlc、各单元在事务开始时的头版本、累积的 op 与事件、各项目的首个 `q`）
//! 放在连接钩子的槽里（`sync_hooks`），提交与回滚时清空。同一事务里 flush 可以调多次：每次把累积的 op 整体重新
//! 拆分、重写本事务在发件表里的记录，`q` 从本事务第一次分到的 `q0` 起连续。

pub mod apply;
mod capture;
pub mod clock;
pub mod lifecycle;
pub mod outbox;
mod plan;
mod records;
mod state;
pub mod units;

use rusqlite::Connection;
use serde_json::Value;
use std::sync::OnceLock;

pub use clock::{TimeSource, absorb_hlc, set_clock, tx_hlc};

use crate::sync_hooks::{self, ConnHooks};

/// 同步内部错误：实现缺陷或库里的同步状态不一致，不是 Agent 能靠重试解决的。服务层按 `INTERNAL_ERROR` 返回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncInternal {
    /// 机器可读的原因，例如 `SYNC_EVENT_SHELL`、`SYNC_HLC_ORDER`。
    pub reason: &'static str,
    pub detail: String,
}

impl std::fmt::Display for SyncInternal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.detail.is_empty() {
            write!(f, "{}", self.reason)
        } else {
            write!(f, "{}: {}", self.reason, self.detail)
        }
    }
}

impl std::error::Error for SyncInternal {}

/// 包成 rusqlite 错误，好与 SQL 错误走同一条 `?`。
pub(crate) fn internal(reason: &'static str, detail: impl Into<String>) -> rusqlite::Error {
    rusqlite::Error::UserFunctionError(Box::new(SyncInternal {
        reason,
        detail: detail.into(),
    }))
}

/// 错误里的同步内部原因（不是同步内部错误时 `None`）。
pub fn internal_reason(e: &rusqlite::Error) -> Option<&'static str> {
    match e {
        rusqlite::Error::UserFunctionError(b) => b.downcast_ref::<SyncInternal>().map(|s| s.reason),
        _ => None,
    }
}

pub(crate) fn protocol(e: atm_sync_protocol::SyncError) -> rusqlite::Error {
    internal("SYNC_PROTOCOL", e.to_string())
}

/// flush 的结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flushed {
    /// 投影或派生进度改变了本机行（§6.1.2 的 `changed`）。服务层的投影（WI-05，`atm_service::sync_project`）只在
    /// 应用远端时工作，本机 flush 时恒为 `false`（ATM-D-796）。
    pub changed: bool,
}

/// 本次 flush 捕获的一个单元（投影的输入，WI-05 据此找受影响的任务）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touched {
    pub project_id: String,
    pub unit_type: &'static str,
    pub id: Value,
}

/// 投影函数（§6.5，WI-05）：读原始头版本、在 `sync_applying` 下写业务行，返回是否改变了本机行。
pub type Projector = fn(&Connection, &[Touched]) -> rusqlite::Result<bool>;

static PROJECTOR: OnceLock<Projector> = OnceLock::new();

/// 安装进程级的投影函数（WI-05 在服务启动时调用一次）。已经装过时返回 `false`，不替换。
pub fn set_projector(p: Projector) -> bool {
    PROJECTOR.set(p).is_ok()
}

/// 应用器（WI-04）在物化之后调同一个投影注入点：连接上覆盖的优先，否则进程级默认值；都没有时不投影。
pub(crate) fn run_projector(conn: &Connection, touched: &[Touched]) -> rusqlite::Result<bool> {
    match sync_hooks::of(conn) {
        Some(hooks) => project(&hooks, conn, touched),
        None => match PROJECTOR.get() {
            Some(p) if !touched.is_empty() => p(conn, touched),
            _ => Ok(false),
        },
    }
}

fn project(hooks: &ConnHooks, conn: &Connection, touched: &[Touched]) -> rusqlite::Result<bool> {
    // 本机写入：服务层的投影（WI-05）不改本机行（进度、完成门、搜索在服务层同一事务里已经算好，ATM-D-796）。
    match hooks.projector().or_else(|| PROJECTOR.get().copied()) {
        Some(p) if !touched.is_empty() => p(conn, touched),
        _ => Ok(false),
    }
}

/// 把本事务标过的脏单元落账（§6.1.2）。可以在同一事务里调多次；没有标脏就什么都不做。
///
/// 进程里没有任何连接在用同步记账时（只开了从未同步的库就是如此）只做一次原子读就返回：不查连接注册表、
/// 不加锁（评审 R2-P2-04）。一次 flush 失败后，本事务之后的 flush 一律报 `SYNC_FLUSH_FAILED`、提交一律被否决，
/// 直到回滚（评审 R2-P2-01：失败可能发生在删掉标脏之后、写完发件表之前，不能让下一次 flush 当成没事）。
pub fn flush(conn: &Connection) -> rusqlite::Result<Flushed> {
    if !sync_hooks::any_engaged() {
        return Ok(Flushed::default());
    }
    // 没有钩子的连接认不出哪些标脏是自己的：不落账，留给下一轮同步收走（[`lifecycle::adopt`]）。
    let Some(hooks) = sync_hooks::of(conn) else {
        return Ok(Flushed::default());
    };
    if hooks.has_failed() {
        return Err(internal(
            "SYNC_FLUSH_FAILED",
            "本事务的一次 flush 已经失败，只能回滚",
        ));
    }
    if !hooks.is_dirty() {
        return Ok(Flushed::default());
    }
    if conn.is_autocommit() {
        return Err(internal("SYNC_NOT_IN_TX", "flush 只能在写事务里调用"));
    }
    let marks = hooks.take_marks();
    let mut st = state::take(&hooks);
    let out = capture::run(conn, &mut st, &marks);
    // 写到一半被中断（超时）时 SQLite 已经把整个事务滚掉、钩子状态也清了：再记什么都会留给下一个事务。
    let gone = conn.is_autocommit();
    if !gone {
        state::put(&hooks, st);
    }
    let touched = match out {
        Ok(touched) => touched,
        Err(e) => {
            if !gone {
                hooks.failed();
            }
            return Err(e);
        }
    };
    hooks.flushed();
    match project(&hooks, conn, &touched) {
        Ok(changed) => Ok(Flushed { changed }),
        Err(e) => {
            if !conn.is_autocommit() {
                hooks.failed();
            }
            Err(e)
        }
    }
}

/// 读返回视图之前调用（§6.1.1）：`sync_dirty` 有本事务未落账的行就 flush，否则什么都不做。
pub fn settle(conn: &Connection) -> rusqlite::Result<Flushed> {
    flush(conn)
}

fn has_table(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |r| r.get(0),
    )
}

/// 标脏，并定下它的版本时间（[`state::TxState::at`]）。
fn mark_at(
    conn: &Connection,
    project_id: &str,
    unit_type: &str,
    id: &Value,
    at: atm_sync_protocol::desk::ids::Hlc,
) -> rusqlite::Result<()> {
    let hooks = sync_hooks::of(conn)
        .ok_or_else(|| internal("SYNC_NO_HOOKS", "mark_at 需要注册了钩子的连接"))?;
    let key = atm_sync_protocol::desk::units::unit_key(unit_type, id).map_err(protocol)?;
    let mut st = state::take(&hooks);
    st.at.insert((project_id.to_owned(), key), at);
    state::put(&hooks, st);
    conn.execute(
        "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            project_id,
            unit_type,
            atm_sync_protocol::jcs::to_string(id).map_err(protocol)?
        ],
    )?;
    Ok(())
}

/// 把一个单元记成本事务必须发出，即使值没变（§6.1.2「被 touch」；ADR §2.5：评审 CHANGES_REQUESTED 时原样重写
/// 父检查项；交接时任务不再搁置，本机没有搁置行也要说，另一台可能正搁置着）。范围没在捕获时什么都不做。`id` 是
/// 单元身份（§2.7）。
pub fn touch(
    conn: &Connection,
    project_id: &str,
    unit_type: &str,
    id: &Value,
) -> rusqlite::Result<()> {
    let unit = units::unit(unit_type)
        .ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", unit_type.to_owned()))?;
    let Some(hooks) = sync_hooks::of(conn) else {
        return Err(internal("SYNC_NO_HOOKS", "touch 需要注册了钩子的连接"));
    };
    let scope = match units::read_row(conn, unit, project_id, id, None)? {
        Some(row) => row.scope,
        None if unit.delete => units::static_scope(unit),
        None => return Ok(()),
    };
    if !units::scope_open(conn, project_id, &scope)? {
        return Ok(());
    }
    let key = atm_sync_protocol::desk::units::unit_key(unit.code, id).map_err(protocol)?;
    let mut st = state::take(&hooks);
    st.touched.insert((project_id.to_owned(), key));
    state::put(&hooks, st);
    conn.execute(
        "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            project_id,
            unit.code,
            atm_sync_protocol::jcs::to_string(id).map_err(protocol)?
        ],
    )?;
    Ok(())
}

/// 这个项目（`""` 是知识库）是否在同步里：有正在捕获的范围，或在空间里且没有退出、没有脱离。
/// 按范围恢复（N7）据此拒绝。
pub fn is_synced(conn: &Connection, project_id: &str) -> rusqlite::Result<bool> {
    if !has_table(conn, "sync_scope")? {
        return Ok(false);
    }
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sync_scope WHERE project_id = ?1)
             OR EXISTS (SELECT 1 FROM sync_projects WHERE project_id = ?1 AND state NOT IN ('LEFT', 'DETACHED'))",
        [project_id],
        |r| r.get(0),
    )
}

/// `sync_applying` 的持有（§6.1.5）：谁插入谁删除。外层拿到持有者，内层拿到非持有者，不会提前删除。
#[must_use = "守卫一丢弃就释放"]
pub struct ApplyingGuard<'c> {
    conn: &'c Connection,
    owner: bool,
}

impl ApplyingGuard<'_> {
    pub fn is_owner(&self) -> bool {
        self.owner
    }

    /// 显式释放并检查结果（丢弃也会释放，但吞掉错误）。
    pub fn release(mut self) -> rusqlite::Result<()> {
        let owner = std::mem::replace(&mut self.owner, false);
        if owner {
            self.conn.execute("DELETE FROM sync_applying", [])?;
        }
        Ok(())
    }
}

impl Drop for ApplyingGuard<'_> {
    fn drop(&mut self) {
        if self.owner {
            let _ = self.conn.execute("DELETE FROM sync_applying", []);
        }
    }
}

/// 拿 `sync_applying`（WI-04 应用、WI-05 投影、安装检查点、重建用）。
pub fn applying_guard(conn: &Connection) -> rusqlite::Result<ApplyingGuard<'_>> {
    let inserted = conn.execute("INSERT OR IGNORE INTO sync_applying VALUES (1)", [])?;
    Ok(ApplyingGuard {
        conn,
        owner: inserted == 1,
    })
}
