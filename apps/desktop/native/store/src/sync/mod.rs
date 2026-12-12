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
//! 没注册钩子的连接（外部工具、手工 SQL）写入时触发器也会标脏，但 flush 只认 update_hook 记下的本连接的行，
//! 外部的标脏不发出（ADR §2.1「直接改库」不同步），留在表里由 [`withheld`] 列出。库里有这种标脏时出站整体暂停
//! （[`paused`]，用户决定 ATM-D-794）：本机之后的写入照常成功，但所有项目、知识库什么都不发，手机同步也停
//! （`atm_sync::outbound`）。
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
    let Some(hooks) = sync_hooks::of(conn) else {
        return flush_unhooked(conn);
    };
    if hooks.has_failed() {
        return Err(internal(
            "SYNC_FLUSH_FAILED",
            "本事务的一次 flush 已经失败，只能回滚",
        ));
    }
    // 本连接留下的外部修改证据（`sync_touch`）收回：那是 ATM 自己的写入（评审 R7-P1-03）。
    let touches = hooks.take_touches();
    if !touches.is_empty() {
        delete_rowids(conn, "sync_touch", &touches)?;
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
    state::put(&hooks, st);
    let touched = match out {
        Ok(touched) => touched,
        Err(e) => {
            hooks.failed();
            return Err(e);
        }
    };
    hooks.flushed();
    match project(&hooks, conn, &touched) {
        Ok(changed) => Ok(Flushed { changed }),
        Err(e) => {
            hooks.failed();
            Err(e)
        }
    }
}

/// 读返回视图之前调用（§6.1.1）：`sync_dirty` 有本事务未落账的行就 flush，否则什么都不做。
pub fn settle(conn: &Connection) -> rusqlite::Result<Flushed> {
    flush(conn)
}

/// 没有注册钩子的连接（维护连接、外部工具）：认不出哪些标脏是自己的，什么都不落账（ADR §2.1「直接改库」
/// 不同步）。它留下的标脏见 [`withheld`]。
fn flush_unhooked(_conn: &Connection) -> rusqlite::Result<Flushed> {
    Ok(Flushed::default())
}

/// 暂停中的内容：`sync_dirty` 里不属于本连接本事务、还没落账的行，加上 `sync_touch` 里别的连接留下的外部修改
/// 证据（列为 `("", "$touch", 表名)`）。来源：
///
/// - 没注册钩子的连接（外部工具、手工 SQL）在同步范围打开时改了复制列。ADR §2.1：这类修改不同步。
/// - 同样的连接改了 `sync_schema::WATCHED` 里任何表的任何列（不只复制列，评审 R7-P1-03），或者 ATM 自己不经
///   flush 的出口改了这些表（没被收回，宁可错停）。这类只有表名，WI-11 只能让用户确认后清掉，无从恢复。
/// - 暂停期间本机经 ATM 写过的单元（含事件）。ATM 的输出可能取自任何一行（镜像整行、事件载荷里没改的标题、
///   摘要草稿汇总别的任务、Quick 晋升带上别的项目的会话作者、提炼进知识库的记录正文……），无法逐个证明没带上
///   外部修改，所以本机写入照常成功，但什么都不发，每个写过的单元留一行标脏在这里。
///
/// 只要还有一行，出站就整体暂停（[`paused`]）。暂停不改原始状态：`sync_heads`、`sync_acts`、`sync_rows`、
/// `sync_known`、流水位都停在上一次发出时。
///
/// TODO(WI-11)：设置页列出这些单元，让用户二选一，在一个经 flush 的写事务里做完并删掉**全部**行（一次处理
/// 全部，不按项目分批：只剩一行也仍然整体暂停）：
/// - 「发布这些本机修改」：按当前行重新捕获列出的单元（与它们的闭包、新行的各组），事件按原样发出。
/// - 「丢弃、按云端恢复」：按单元类型恢复——L 有头版本的按头版本改回、没有头的（本机新行）删掉或保留为本机数据
///   需由 WI-11 定；M 按 `sync_acts` 改回；A 已有事实的不动、未发布的新事实删掉或保留同上；`$ev` 没有恢复基线，
///   只能保留为本机历史。恢复写入本身不能再被当成外部修改。
/// - 解除与手机出口：解除只能在宿主进程里做（CLI、MCP 桥经宿主 HTTP 写入，不是独立写者）。做之前先停下手机
///   连接器的出站（等在途的发布、命令处理结束），解除事务提交后让派单器等由库内容派生的内存状态失效，再恢复
///   出站并强制全量重发。这样「读内容时还没解除、发出时已经解除」的在途输出不会存在（`atm_sync::outbound`
///   只在发出前查一次 [`paused`]，不另设解除计数）。
///
/// 返回 `(project_id, unit_type, unit_id)`，按第一次标脏的顺序，同一单元只列一次。
pub fn withheld(conn: &Connection) -> rusqlite::Result<Vec<(String, String, String)>> {
    if !has_table(conn, "sync_dirty")? {
        return Ok(Vec::new());
    }
    let own: std::collections::HashSet<i64> = sync_hooks::of(conn)
        .map(|h| h.marks().into_iter().collect())
        .unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut st = conn
        .prepare("SELECT rowid, project_id, unit_type, unit_id FROM sync_dirty ORDER BY rowid")?;
    let rows = st.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
    })?;
    for row in rows {
        let (rowid, key): (i64, (String, String, String)) = row?;
        if !own.contains(&rowid) && seen.insert(key.clone()) {
            out.push(key);
        }
    }
    if has_table(conn, "sync_touch")? {
        let own: std::collections::HashSet<i64> = sync_hooks::of(conn)
            .map(|h| h.touches().into_iter().collect())
            .unwrap_or_default();
        let mut st =
            conn.prepare("SELECT rowid, json_quote(tbl) FROM sync_touch ORDER BY rowid")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (rowid, table) = row?;
            let key = (String::new(), "$touch".to_owned(), table);
            if !own.contains(&rowid) && seen.insert(key.clone()) {
                out.push(key);
            }
        }
    }
    Ok(out)
}

/// 出站是否整体暂停：`sync_dirty` 里有不属于本连接本事务的行，或 `sync_touch` 里有别的连接留下的外部修改证据
/// （见 [`withheld`]）。从读连接上看，两张表里的每一行都是。从未开启多机捕获的库两张表永远为空（或者还不存在），
/// 返回 `false`。
pub fn paused(conn: &Connection) -> rusqlite::Result<bool> {
    if !has_table(conn, "sync_dirty")? {
        return Ok(false);
    }
    let own: std::collections::HashSet<i64> = sync_hooks::of(conn)
        .map(|h| h.marks().into_iter().collect())
        .unwrap_or_default();
    let mut st = conn.prepare("SELECT rowid FROM sync_dirty")?;
    let rows = st.query_map([], |r| r.get::<_, i64>(0))?;
    for row in rows {
        if !own.contains(&row?) {
            return Ok(true);
        }
    }
    touched(conn)
}

fn delete_rowids(conn: &Connection, table: &str, rowids: &[i64]) -> rusqlite::Result<()> {
    for chunk in rowids.chunks(500) {
        let list = chunk
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        conn.execute(&format!("DELETE FROM {table} WHERE rowid IN ({list})"), [])?;
    }
    Ok(())
}

/// 没有钩子的 ATM 自己的连接（整库恢复的收尾）用：写之前记下 `sync_touch` 有没有行（`Some(最大 rowid)`），
/// 写完用 [`drop_touch_after`] 删掉这期间多出来的那一行。表里本来有行时触发器不会再加，什么都不删。
///
/// 只能用在当前事务独占的库上（整库恢复的暂存库，换入之前）：写之前与删之间不能有别的连接提交，否则会把别人
/// 留下的证据当成自己的删掉。不是并发维护的通用清理接口（评审 R8）。
pub(crate) fn touch_mark(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    if !has_table(conn, "sync_touch")? {
        return Ok(None);
    }
    conn.query_row("SELECT max(rowid) FROM sync_touch", [], |r| r.get(0))
}

/// 见 [`touch_mark`]。
pub(crate) fn drop_touch_after(conn: &Connection, mark: Option<i64>) -> rusqlite::Result<()> {
    if !has_table(conn, "sync_touch")? {
        return Ok(());
    }
    conn.execute(
        "DELETE FROM sync_touch WHERE rowid > ?1",
        [mark.unwrap_or(0)],
    )?;
    Ok(())
}

/// 库里有没有别的连接留下的外部修改证据（`sync_touch`，评审 R7-P1-03）。本连接的已在 flush 时收回；从读连接上看
/// 表里每一行都是。
pub(crate) fn touched(conn: &Connection) -> rusqlite::Result<bool> {
    if !has_table(conn, "sync_touch")? {
        return Ok(false);
    }
    let own: std::collections::HashSet<i64> = sync_hooks::of(conn)
        .map(|h| h.touches().into_iter().collect())
        .unwrap_or_default();
    let mut st = conn.prepare("SELECT rowid FROM sync_touch")?;
    let rows = st.query_map([], |r| r.get::<_, i64>(0))?;
    for row in rows {
        if !own.contains(&row?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn has_table(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |r| r.get(0),
    )
}

/// 把一个单元记成本事务必须发出，即使值没变（§6.1.2「被 touch」；ADR §2.5：评审 CHANGES_REQUESTED 时原样重写
/// 父检查项）。范围没在捕获时什么都不做。`id` 是单元身份（§2.7）。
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
    let Some(row) = units::read_row(conn, unit, project_id, id, None)? else {
        return Ok(());
    };
    if !units::scope_open(conn, project_id, &row.scope)? {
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
