//! 应用器（ADR-019 §2.3、规格 §6.2～§6.4、§6.7.2、§6.10 接收侧；WI-04）。
//!
//! ```text
//! receive(stream, rec, blocks)   已覆盖或已应用 → 跳过；读到的外置块就地拼回（h 校验）；进 sync_inbox（RECEIVED）；推进已接收水位
//! apply_ready()                  按 (hlc, stream, q) 逐条 try_apply，直到一轮没有任何事务被应用
//! try_apply(stream, q)           一个写事务：
//!   出站暂停中（库里有外部修改，WI-03）→ 不应用，留在收件表（保守：不让远端覆盖本机未发布的修改）
//!   route（§6.10）→ SKIP_COVERED | STAGED(MISSING_BLOCK) | 去掉已拥有的缺失项
//!   LEVEL → BASELINE → FK          只读判断（check）
//!   合并进叠加视图（§6.3、§6.4 冲突）→ INCOMPLETE → 规划物化 → NUMBER   仍然只读（view、rows）
//!   拿 sync_applying：写原始状态 → 物化业务行 → 推计数器 → 写事件（原 ULID）→ absorb_hlc → 投影（WI-05 注入点）
//!   → 标 APPLIED，推进已应用水位或记进例外
//! ```
//!
//! 判断全在写之前完成，暂存时库里只改收件表那一行，所以不需要保存点（生产代码禁用保存点，WI-03）。
//! 四种进度（ADR §2.3）：已接收 `sync_streams.received_q`、已应用 `applied_q` + `sync_applied_extra`、暂存
//! `sync_inbox.state = STAGED`、检查点覆盖（清单，WI-07）。
//!
//! 留给后续 WI 的：清单的覆盖判断（`receive` 只认 `ever_p` 与已应用集合，读到清单后的跳过由连接器先做，WI-07）；
//! 「等待中的数据」的提示与人工出口（WI-11）；异常时间提示（WI-08）；搜索索引与投影经 [`super::set_projector`]
//! 的注入点（WI-05）；「接手改号」（USER，WI-11）。

mod check;
mod events;
mod number;
mod review;
mod rows;
mod view;

use atm_sync_protocol::desk::blob;
use atm_sync_protocol::desk::ids::StreamId;
use atm_sync_protocol::desk::record::{Body, OpKind, Row, TxRecord};
use atm_sync_protocol::jcs;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Map, Value};

use super::{Touched, applying_guard, clock, internal, protocol, units};
use check::Routed;
use view::View;

/// 应用时的本机时间（`BASELINE_WAIT`、冲突的发现时间、N4 的事件保留期都按它算；测试可以给定）。
#[derive(Clone, Copy, Debug)]
pub struct Ctx {
    pub now_ms: i64,
}

impl Ctx {
    pub fn now() -> Ctx {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        Ctx { now_ms: ms }
    }
}

/// 暂存原因（`sync_inbox.stage_reason`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Level,
    Baseline,
    Fk,
    Number,
    Incomplete,
    MissingBlock,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Level => "LEVEL",
            Stage::Baseline => "BASELINE",
            Stage::Fk => "FK",
            Stage::Number => "NUMBER",
            Stage::Incomplete => "INCOMPLETE",
            Stage::MissingBlock => "MISSING_BLOCK",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Applied,
    Staged(Stage),
    /// 出站整体暂停中（WI-03）：没有应用，收件表不变。
    Paused,
    /// 收件表里没有、已经应用过，或已被覆盖（标 APPLIED，不重放）。
    Skipped,
}

/// 读到的一条事务记录与它的外置块明文（下标 = 记录内块序号 `k`；`None` = 404）。读取失败（分片不全、解密失败、
/// 格式错误）由连接器处理，不进这里（§6.10 F4）。
#[derive(Clone, Debug)]
pub struct Incoming {
    pub rec: TxRecord,
    pub blocks: Vec<Option<Vec<u8>>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub applied: usize,
    pub renumbered: usize,
    pub staged: usize,
    pub paused: bool,
}

/// ISO 时间串 → Unix 毫秒（解析不了时 `None`）。
pub(crate) fn ms_of(conn: &Connection, iso: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT CAST(round((julianday(?1) - 2440587.5) * 86400000.0) AS INTEGER)",
        [iso],
        |r| r.get(0),
    )
}

fn iso(conn: &Connection, ms: i64) -> rusqlite::Result<String> {
    conn.query_row(
        "SELECT strftime('%Y-%m-%dT%H:%M:%fZ', ?1 / 1000.0, 'unixepoch')",
        [ms],
        |r| r.get(0),
    )
}

/// 外置块：全部读到就拼回、校验 `h`，返回内容；有一块 404 就 `None`。块内容不对是读取错误（F4）。
fn assemble(blocks: &[Option<Vec<u8>>], ks: &[u32], h: &str) -> rusqlite::Result<Option<Vec<u8>>> {
    let mut chunks = Vec::new();
    for k in ks {
        let Some(Some(b)) = blocks.get(*k as usize) else {
            return Ok(None);
        };
        chunks.push(
            serde_json::from_slice::<Value>(b)
                .map_err(|e| internal("SYNC_BLOCK_INVALID", e.to_string()))?,
        );
    }
    blob::assemble(&chunks, h).map(Some).map_err(protocol)
}

fn object(bytes: &[u8]) -> rusqlite::Result<Map<String, Value>> {
    serde_json::from_slice(bytes).map_err(|e| internal("SYNC_BLOCK_INVALID", e.to_string()))
}

/// 读到的外置项就地拼回（镜像、事实、事件载荷）；读不到的保持外置，由 `route` 决定去向。
fn resolve(mut rec: TxRecord, blocks: &[Option<Vec<u8>>]) -> rusqlite::Result<TxRecord> {
    for op in &mut rec.ops {
        match &mut op.kind {
            OpKind::L { body, .. } => {
                if let Body::External { blocks: ks, h } = body
                    && let Some(b) = assemble(blocks, ks, h)?
                {
                    *body = Body::Mirror(object(&b)?);
                }
            }
            OpKind::A { row, .. } => {
                if let Row::External { blocks: ks, h } = row
                    && let Some(b) = assemble(blocks, ks, h)?
                {
                    *row = Row::Inline(object(&b)?);
                }
            }
            OpKind::M { .. } => {}
        }
    }
    for ev in &mut rec.ev {
        let ks: Option<Vec<u32>> = ev.get("po").and_then(Value::as_array).map(|xs| {
            xs.iter()
                .filter_map(|k| k.as_u64().and_then(|k| u32::try_from(k).ok()))
                .collect()
        });
        let h = ev.get("ph").and_then(Value::as_str).map(str::to_owned);
        if let (Some(ks), Some(h)) = (ks, h)
            && let Some(b) = assemble(blocks, &ks, &h)?
        {
            let payload: Value = serde_json::from_slice(&b)
                .map_err(|e| internal("SYNC_BLOCK_INVALID", e.to_string()))?;
            if let Some(m) = ev.as_object_mut() {
                m.remove("po");
                m.remove("ph");
                m.insert("payload".into(), payload);
            }
        }
    }
    Ok(rec)
}

/// 只有关系边会被硬删（§4）：别的 L 单元的墓碑是协议违例，整条记录拒收（`SYNC_RECORD_INVALID`）。
fn validate(rec: &TxRecord) -> rusqlite::Result<()> {
    for op in &rec.ops {
        if let OpKind::L {
            body: Body::Deleted,
            ..
        } = op.kind
            && op.t != "rel"
        {
            return Err(internal("SYNC_RECORD_INVALID", format!("{} 的墓碑", op.t)));
        }
        if units::unit(&op.t).is_none() {
            return Err(internal(
                "SYNC_RECORD_INVALID",
                format!("不认识的单元 {}", op.t),
            ));
        }
    }
    Ok(())
}

fn i(q: u64) -> i64 {
    i64::try_from(q).unwrap_or(i64::MAX)
}

/// 收下一条读到的事务记录（§6.2 `receive`）。`stream` 是流 ID。返回是否写了收件表。
///
/// 调用方（连接器，WI-07）先按已加载的清单跳过已覆盖的记录；这里只认 `ever_p` 与本机已应用集合。
/// 同一条记录以 `MISSING_BLOCK` 暂存着时再收到（补读到了块），把新读到的项拼回去，等下一次重试。
pub fn receive(
    conn: &Connection,
    project: &str,
    stream: &str,
    incoming: &Incoming,
    ctx: &Ctx,
) -> rusqlite::Result<bool> {
    StreamId::parse(stream).map_err(protocol)?;
    let q = incoming.rec.q;
    if check::applied_or_covered(conn, project, stream, q)? {
        return Ok(false);
    }
    validate(&incoming.rec)?;
    let have: Option<(String, Option<String>, String)> = conn
        .query_row(
            "SELECT state, stage_reason, tx_json FROM sync_inbox WHERE project_id = ?1 AND stream = ?2 AND q = ?3",
            params![project, stream, i(q)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match have {
        Some((state, Some(reason), old)) if state == "STAGED" && reason == "MISSING_BLOCK" => {
            let old = TxRecord::parse(
                &serde_json::from_str(&old).map_err(|e| internal("SYNC_INBOX", e.to_string()))?,
            )
            .map_err(protocol)?;
            let rec = resolve(old, &incoming.blocks)?;
            conn.execute(
                "UPDATE sync_inbox SET tx_json = ?4 WHERE project_id = ?1 AND stream = ?2 AND q = ?3",
                params![project, stream, i(q), rec.to_json().to_string()],
            )?;
            return Ok(true);
        }
        Some(_) => return Ok(false),
        None => {}
    }
    let rec = resolve(incoming.rec.clone(), &incoming.blocks)?;
    conn.execute(
        "INSERT INTO sync_inbox (project_id, stream, q, hlc, tx_json, state, first_seen)
         VALUES (?1, ?2, ?3, ?4, ?5, 'RECEIVED', ?6)",
        params![
            project,
            stream,
            i(q),
            rec.hlc.to_string(),
            rec.to_json().to_string(),
            iso(conn, ctx.now_ms)?
        ],
    )?;
    advance_received(conn, project, stream)?;
    Ok(true)
}

/// 已接收水位：从头连续收到（或已应用）的最大 `q`。
fn advance_received(conn: &Connection, project: &str, stream: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO sync_streams (project_id, stream) VALUES (?1, ?2)",
        [project, stream],
    )?;
    let (mut r, a): (i64, i64) = conn.query_row(
        "SELECT received_q, applied_q FROM sync_streams WHERE project_id = ?1 AND stream = ?2",
        [project, stream],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    r = r.max(a);
    loop {
        let next = r + 1;
        let here: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_inbox WHERE project_id = ?1 AND stream = ?2 AND q = ?3)
                 OR EXISTS (SELECT 1 FROM sync_applied_extra WHERE project_id = ?1 AND stream = ?2 AND q = ?3)",
            params![project, stream, next],
            |row| row.get(0),
        )?;
        if !here {
            break;
        }
        r = next;
    }
    conn.execute(
        "UPDATE sync_streams SET received_q = ?3 WHERE project_id = ?1 AND stream = ?2 AND received_q < ?3",
        params![project, stream, r],
    )?;
    Ok(())
}

/// 已应用水位：`q` 接在前缀后面就推进前缀（并吸收接上的例外），否则记进例外（§6.2：暂存不挡后面的事务）。
fn advance_applied(conn: &Connection, project: &str, stream: &str, q: u64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO sync_streams (project_id, stream) VALUES (?1, ?2)",
        [project, stream],
    )?;
    let mut a: i64 = conn.query_row(
        "SELECT applied_q FROM sync_streams WHERE project_id = ?1 AND stream = ?2",
        [project, stream],
        |r| r.get(0),
    )?;
    let q = i(q);
    if q <= a {
        return Ok(());
    }
    if q > a + 1 {
        conn.execute(
            "INSERT OR IGNORE INTO sync_applied_extra (project_id, stream, q) VALUES (?1, ?2, ?3)",
            params![project, stream, q],
        )?;
        return Ok(());
    }
    a = q;
    while conn.execute(
        "DELETE FROM sync_applied_extra WHERE project_id = ?1 AND stream = ?2 AND q = ?3",
        params![project, stream, a + 1],
    )? == 1
    {
        a += 1;
    }
    conn.execute(
        "UPDATE sync_streams SET applied_q = ?3 WHERE project_id = ?1 AND stream = ?2",
        params![project, stream, a],
    )?;
    advance_received(conn, project, stream)
}

/// 待应用的事务（RECEIVED 与 STAGED），按 `(hlc, stream, q)`。
pub fn queue(conn: &Connection) -> rusqlite::Result<Vec<(String, String, u64)>> {
    let mut st = conn.prepare(
        "SELECT project_id, stream, q FROM sync_inbox WHERE state IN ('RECEIVED', 'STAGED') ORDER BY hlc, stream, q",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    rows.map(|r| r.map(|(p, s, q)| (p, s, u64::try_from(q).unwrap_or(0))))
        .collect()
}

/// 收件表一行的去向：`Some` 是暂存（原因与缺什么），`None` 是已应用。
fn mark(
    conn: &Connection,
    project: &str,
    stream: &str,
    q: u64,
    staged: Option<(Stage, &Value)>,
    ctx: &Ctx,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sync_inbox SET state = ?4, stage_reason = ?5, missing_json = ?6, last_try = ?7
          WHERE project_id = ?1 AND stream = ?2 AND q = ?3",
        params![
            project,
            stream,
            i(q),
            if staged.is_some() {
                "STAGED"
            } else {
                "APPLIED"
            },
            staged.map(|(s, _)| s.as_str()),
            staged.map(|(_, m)| m.to_string()),
            iso(conn, ctx.now_ms)?
        ],
    )?;
    Ok(())
}

fn stage(
    conn: &Connection,
    project: &str,
    stream: &str,
    q: u64,
    why: Stage,
    missing: Value,
    ctx: &Ctx,
) -> rusqlite::Result<Outcome> {
    mark(conn, project, stream, q, Some((why, &missing)), ctx)?;
    Ok(Outcome::Staged(why))
}

/// 应用收件表里的一条事务（§6.2 `try_apply`）。在一个写事务里调用；调用方提交前 flush（`run_write` 会做），
/// 好收回本连接写业务表时留下的外部修改证据（`sync_touch`）。
pub fn try_apply(
    tx: &Transaction<'_>,
    project: &str,
    stream: &str,
    q: u64,
    ctx: &Ctx,
) -> rusqlite::Result<Outcome> {
    let row: Option<(String, String, String)> = tx
        .query_row(
            "SELECT tx_json, state, first_seen FROM sync_inbox WHERE project_id = ?1 AND stream = ?2 AND q = ?3",
            params![project, stream, i(q)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((tx_json, state, first_seen)) = row.filter(|r| r.1 != "APPLIED") else {
        return Ok(Outcome::Skipped);
    };
    let _ = state;
    if super::paused(tx)? {
        return Ok(Outcome::Paused);
    }
    let site = StreamId::parse(stream).map_err(protocol)?.site;
    let rec = TxRecord::parse(
        &serde_json::from_str(&tx_json).map_err(|e| internal("SYNC_INBOX", e.to_string()))?,
    )
    .map_err(protocol)?;
    let rec = match check::route(tx, project, stream, rec, ctx)? {
        Routed::Skip => {
            mark(tx, project, stream, q, None, ctx)?;
            return Ok(Outcome::Skipped);
        }
        Routed::Waiting(w) => {
            return stage(
                tx,
                project,
                stream,
                q,
                Stage::MissingBlock,
                Value::Array(w),
                ctx,
            );
        }
        Routed::Apply(rec) => rec,
    };
    if let Some(m) = check::level(&rec) {
        return stage(tx, project, stream, q, Stage::Level, Value::Array(m), ctx);
    }
    let first_seen_ms = ms_of(tx, &first_seen)?.unwrap_or(ctx.now_ms);
    if let Some(m) = check::baseline(tx, project, stream, &rec, first_seen_ms, ctx)? {
        return stage(
            tx,
            project,
            stream,
            q,
            Stage::Baseline,
            Value::Array(m),
            ctx,
        );
    }
    let mut view = View::new(tx, project);
    if let Some(m) = check::fk(&view, &rec)? {
        return stage(tx, project, stream, q, Stage::Fk, Value::Array(m), ctx);
    }
    for op in &rec.ops {
        view.merge(op)?;
    }
    let missing = rows::incomplete(&view, &rec.ops)?;
    if !missing.is_empty() {
        return stage(
            tx,
            project,
            stream,
            q,
            Stage::Incomplete,
            Value::Array(missing),
            ctx,
        );
    }
    let me: Option<i64> = tx
        .query_row("SELECT site FROM sync_space WHERE singleton = 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    let plan = rows::plan(&view, me.and_then(|s| u16::try_from(s).ok()))?;
    if let Some(c) = number::collision(tx, project, &plan)? {
        return stage(tx, project, stream, q, Stage::Number, c, ctx);
    }
    let guard = applying_guard(tx)?;
    view.write(ctx.now_ms)?;
    rows::execute(tx, project, &plan)?;
    number::push_counters(tx, project, &plan)?;
    for ev in &rec.ev {
        events::insert(tx, project, site, ev)?;
    }
    clock::absorb_hlc(tx, rec.hlc)?;
    let touched: Vec<Touched> = view
        .changed
        .iter()
        .filter_map(|c| {
            units::unit(&c.code).map(|u| Touched {
                project_id: project.to_owned(),
                unit_type: u.code,
                id: c.id.clone(),
            })
        })
        .collect();
    super::run_projector(tx, &touched)?;
    mark(tx, project, stream, q, None, ctx)?;
    advance_applied(tx, project, stream, q)?;
    guard.release()?;
    Ok(Outcome::Applied)
}

/// §6.2 `apply_ready`：逐条重试，直到一轮没有任何事务被应用。每条一个写事务。编号相撞一律稳定暂存（自动改号
/// 暂不启用，[`number::AUTO_RENUMBER`]；启用时本机是 owner 就另开一个本机写事务改号，§6.7.2，然后再重试）。
/// 出站暂停时立即停下（[`Report::paused`]）。
///
/// 给连接器（WI-07）与测试用的驱动：连接要注册过钩子（`atm_store::open` 打开的读写连接）。
pub fn apply_ready(conn: &mut Connection, ctx: &Ctx) -> rusqlite::Result<Report> {
    let mut report = Report::default();
    loop {
        let mut progressed = false;
        for (p, s, q) in queue(conn)? {
            let tx = conn.transaction()?;
            let out = try_apply(&tx, &p, &s, q, ctx)?;
            crate::sync::settle(&tx)?;
            tx.commit()?;
            match out {
                Outcome::Applied => {
                    report.applied += 1;
                    progressed = true;
                }
                Outcome::Paused => {
                    report.paused = true;
                    return Ok(report);
                }
                Outcome::Staged(Stage::Number) if number::AUTO_RENUMBER => {
                    let tx = conn.transaction()?;
                    let done = number::renumber(&tx, &p, &s, q)?;
                    crate::sync::settle(&tx)?;
                    tx.commit()?;
                    if done {
                        report.renumbered += 1;
                        progressed = true;
                    }
                }
                _ => {}
            }
        }
        if !progressed {
            break;
        }
    }
    report.staged = conn.query_row(
        "SELECT count(*) FROM sync_inbox WHERE state = 'STAGED'",
        [],
        |r| r.get::<_, i64>(0),
    )? as usize;
    Ok(report)
}

/// 「继续同步」（WI-11 最小，ATM-D-794）：把一个项目里暂停期间改过的单元所在的业务行，按**原始状态**（头版本、
/// 各列的最大值、事实）重新物化。与应用远端事务同一套规划与写法（[`rows::plan`]、[`rows::execute`]），在
/// `sync_applying` 下写，触发器不标脏：不写发件表、不分配新版本。没有头版本的单元（暂停期间新建、从没发出过的行）
/// 规划时自然跳过，行原样留在本机。编号会与本机别的行相撞时报 `SYNC_RESTORE_NUMBER`，调用方回滚，暂停保持。
/// 返回规划里写到的业务行数。
pub fn restore_units(
    tx: &Transaction<'_>,
    project: &str,
    units: &[(String, Value)],
) -> rusqlite::Result<usize> {
    let mut view = View::new(tx, project);
    for (code, id) in units {
        view.restore(code, id)?;
    }
    let me: Option<i64> = tx
        .query_row("SELECT site FROM sync_space WHERE singleton = 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    let plan = rows::plan(&view, me.and_then(|s| u16::try_from(s).ok()))?;
    if number::collision(tx, project, &plan)?.is_some() {
        return Err(internal(
            "SYNC_RESTORE_NUMBER",
            format!("{project}：按同步版本恢复会与本机别的行编号相撞"),
        ));
    }
    let guard = applying_guard(tx)?;
    rows::execute(tx, project, &plan)?;
    let touched: Vec<Touched> = view
        .changed
        .iter()
        .filter_map(|c| {
            units::unit(&c.code).map(|u| Touched {
                project_id: project.to_owned(),
                unit_type: u.code,
                id: c.id.clone(),
            })
        })
        .collect();
    super::run_projector(tx, &touched)?;
    guard.release()?;
    Ok(plan.writes.len())
}

/// USER「知道了」（§6.4「确认」）：写一条 `ack` 事实。在一个写事务里调用；调用方提交前 flush（`run_write` 会做），
/// 事实随之发出。`base` 范围没在捕获时只记在本机。服务层的 USER_ONLY 入口归 WI-08 / WI-10。
pub fn ack_conflict(conn: &Connection, project: &str, conflict_id: &str) -> rusqlite::Result<()> {
    let added = conn.execute(
        "INSERT OR IGNORE INTO sync_conflict_acks (project_id, conflict_id) VALUES (?1, ?2)",
        [project, conflict_id],
    )?;
    if added == 1 && units::scope_open(conn, project, "base")? {
        conn.execute(
            "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (?1, 'ack', ?2)",
            params![
                project,
                jcs::to_string(&Value::String(conflict_id.to_owned())).map_err(protocol)?
            ],
        )?;
    }
    Ok(())
}
