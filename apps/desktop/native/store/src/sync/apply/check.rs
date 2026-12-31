//! 应用前的判断：§6.10 `route`（外置块读不到）与 §6.2 `blocked` 的前三条（`LEVEL`、`BASELINE`、`FK`）。
//! `INCOMPLETE`、`NUMBER` 要先合并、规划物化才知道，见 [`super::rows`]。
//!
//! 这里全是只读的：判断出要暂存时库里什么都没动。

use atm_sync_protocol::desk::limits::{BASELINE_WAIT, CONFLICT_KEEP};
use atm_sync_protocol::desk::record::{Body, Op, OpKind, Row, TxRecord};
use atm_sync_protocol::desk::units::unit_key;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashSet;

use super::super::plan::read_head;
use super::super::protocol;
use super::super::units::{REFS, Ref};
use super::view::View;
use super::{Ctx, ms_of};

/// §4 引用闭包表里没有数据库外键的引用：缺了不暂存（投影按「会话未知」处理，§4 末段）。
const NO_FK: &[(&str, &str)] = &[
    ("wic", "created_by_agent_id"),
    ("wic", "created_by_session_id"),
    ("wis", "assignee_agent_id"),
    ("wis", "claimed_by_session_id"),
    ("pu", "session_id"),
    ("shf", "work_item_id"),
];

/// 本机认识的高于等级 1 的必需能力（等级 1 没有）。
const KNOWN_CAPS: &[&str] = &[];

/// `route` 的结果。
pub(super) enum Routed {
    /// 已被覆盖或已应用（与 `receive` 跳过已覆盖事务相同）。
    Skip,
    /// 去掉本机已拥有的缺失项后的记录。
    Apply(TxRecord),
    /// 有不被本机拥有的缺失项：整条不应用。
    Waiting(Vec<Value>),
}

/// `(s, q)` 在本机已应用集合里，或曾被一份本机接受的清单覆盖（`q ≤ ever_p`）。
pub(super) fn applied_or_covered(
    conn: &Connection,
    project: &str,
    stream: &str,
    q: u64,
) -> rusqlite::Result<bool> {
    let q = i64::try_from(q).unwrap_or(i64::MAX);
    let row: Option<(i64, i64)> = conn
        .query_row(
            "SELECT applied_q, ever_p FROM sync_streams WHERE project_id = ?1 AND stream = ?2",
            [project, stream],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if row.is_some_and(|(a, e)| q <= a || q <= e) {
        return Ok(true);
    }
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sync_applied_extra WHERE project_id = ?1 AND stream = ?2 AND q = ?3)",
        params![project, stream, q],
        |r| r.get(0),
    )
}

fn external(op: &Op) -> bool {
    matches!(
        op.kind,
        OpKind::L {
            body: Body::External { .. },
            ..
        } | OpKind::A {
            row: Row::External { .. },
            ..
        }
    )
}

fn event_external(ev: &Value) -> bool {
    ev.get("po").is_some()
}

/// 事件已经在本机（三张事件表之一），或按 N4 已允许清理（`created_at` 早于 `max(T, 现在 − 180 天)`）。
fn event_owned(conn: &Connection, project: &str, ev: &Value, ctx: &Ctx) -> rusqlite::Result<bool> {
    let id = ev.get("id").and_then(Value::as_str).unwrap_or_default();
    let here: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM events WHERE project_id = ?1 AND id = ?2)
             OR EXISTS (SELECT 1 FROM sync_history_events WHERE project_id = ?1 AND event_id = ?2)
             OR EXISTS (SELECT 1 FROM sync_excluded_events WHERE project_id = ?1 AND event_id = ?2)",
        [project, id],
        |r| r.get(0),
    )?;
    if here {
        return Ok(true);
    }
    let floor_t: i64 = conn
        .query_row(
            "SELECT history_floor_ms FROM sync_projects WHERE project_id = ?1",
            [project],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let keep = i64::try_from(CONFLICT_KEEP.as_millis()).unwrap_or(i64::MAX);
    let floor = floor_t.max(ctx.now_ms.saturating_sub(keep));
    let created = ev.get("created_at").and_then(Value::as_str).unwrap_or("");
    Ok(ms_of(conn, created)?.is_some_and(|ms| ms < floor))
}

/// §6.10 `route`（接收侧）。
pub(super) fn route(
    conn: &Connection,
    project: &str,
    stream: &str,
    mut rec: TxRecord,
    ctx: &Ctx,
) -> rusqlite::Result<Routed> {
    if applied_or_covered(conn, project, stream, rec.q)? {
        return Ok(Routed::Skip);
    }
    let mut waiting = Vec::new();
    let mut drop_ops = HashSet::new();
    for (i, op) in rec.ops.iter().enumerate() {
        if !external(op) {
            continue;
        }
        let key = unit_key(&op.t, &op.id).map_err(protocol)?;
        let owned = match &op.kind {
            OpKind::L { r, .. } => read_head(conn, project, &key)?
                .is_some_and(|h| h.rev.as_str() >= r.to_string().as_str()),
            _ => conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sync_rows WHERE project_id = ?1 AND unit_key = ?2)",
                [project, &key],
                |r| r.get(0),
            )?,
        };
        if owned {
            drop_ops.insert(i);
        } else {
            waiting.push(json!({"t": op.t, "id": op.id}));
        }
    }
    let mut drop_ev = HashSet::new();
    for (i, ev) in rec.ev.iter().enumerate() {
        if !event_external(ev) {
            continue;
        }
        if event_owned(conn, project, ev, ctx)? {
            drop_ev.insert(i);
        } else {
            waiting.push(json!({"ev": ev.get("id")}));
        }
    }
    if !waiting.is_empty() {
        return Ok(Routed::Waiting(waiting));
    }
    rec.ops = std::mem::take(&mut rec.ops)
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !drop_ops.contains(i))
        .map(|(_, op)| op)
        .collect();
    rec.ev = std::mem::take(&mut rec.ev)
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !drop_ev.contains(i))
        .map(|(_, e)| e)
        .collect();
    Ok(Routed::Apply(rec))
}

/// `LEVEL`：`crit` 里有本机不认识的能力。
pub(super) fn level(rec: &TxRecord) -> Option<Vec<Value>> {
    let unknown: Vec<Value> = rec
        .crit
        .iter()
        .filter(|c| !KNOWN_CAPS.contains(&c.as_str()))
        .map(|c| json!(c))
        .collect();
    (!unknown.is_empty()).then_some(unknown)
}

/// `BASELINE`：某个 L op 的 `b` 比本机该单元的头版本新（或本机没有头而 `b` 非空），且首次接收不到
/// `BASELINE_WAIT`。满了就不再因此暂存（只影响冲突提示的准确度）。
pub(super) fn baseline(
    conn: &Connection,
    project: &str,
    stream: &str,
    rec: &TxRecord,
    first_seen_ms: i64,
    ctx: &Ctx,
) -> rusqlite::Result<Option<Vec<Value>>> {
    let wait = i64::try_from(BASELINE_WAIT.as_millis()).unwrap_or(i64::MAX);
    if ctx.now_ms.saturating_sub(first_seen_ms) >= wait {
        return Ok(None);
    }
    let mut out = Vec::new();
    for op in &rec.ops {
        let OpKind::L { b: Some(b), .. } = &op.kind else {
            continue;
        };
        let key = unit_key(&op.t, &op.id).map_err(protocol)?;
        let b_text = b.to_string();
        let ahead = match read_head(conn, project, &key)? {
            None => true,
            Some(h) => b_text > h.rev,
        };
        // 基线已经收到、只是还暂存着（例如编号相撞的原事务，改号事务的 b 就是它）：再等也等不来更多信息，
        // 冲突判定也不受影响（基线后到时按 sync_versions 认出是在它上面改的），不因此暂存。
        let received: bool = ahead
            && conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sync_inbox WHERE project_id = ?1 AND state <> 'APPLIED'
                    AND NOT (stream = ?3 AND q = ?4) AND instr(tx_json, '\"r\":\"' || ?2 || '\"') > 0)",
                params![project, b_text, stream, i64::try_from(rec.q).unwrap_or(i64::MAX)],
                |r| r.get(0),
            )?;
        if ahead && !received {
            out.push(json!({"t": op.t, "id": op.id, "b": b.to_string()}));
        }
    }
    Ok((!out.is_empty()).then_some(out))
}

/// op 镜像里有数据库外键的引用：`(目标单元, 目标身份)`。
pub(super) fn fk_refs(op: &Op) -> Vec<(&'static str, Value)> {
    let cols = match &op.kind {
        OpKind::L {
            body: Body::Mirror(m),
            ..
        } => m,
        OpKind::A {
            row: Row::Inline(a),
            ..
        } => a,
        _ => return Vec::new(),
    };
    REFS.iter()
        .filter(|(c, from, _)| {
            *c == op.t && !matches!(from, Ref::Col(col) if NO_FK.contains(&(c, col)))
        })
        .filter_map(|(_, from, target)| {
            let v = match from {
                Ref::Col(col) => cols.get(*col),
                Ref::Id(i) => op.id.get(*i),
            }?;
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(|s| (*target, Value::String(s.to_owned())))
        })
        .collect()
}

/// `FK`：任何一个 op（不论是否会胜出）的外键目标在原始状态层没有、本事务里也没有（§6.2）。
pub(super) fn fk(view: &View<'_>, rec: &TxRecord) -> rusqlite::Result<Option<Vec<Value>>> {
    let own: HashSet<String> = rec
        .ops
        .iter()
        .filter_map(|op| unit_key(&op.t, &op.id).ok())
        .collect();
    let mut missing = Vec::new();
    for op in &rec.ops {
        for (target, id) in fk_refs(op) {
            let key = unit_key(target, &id).map_err(protocol)?;
            if own.contains(&key) || view.live(target, &id)? {
                continue;
            }
            let m = json!({"t": target, "id": id, "from": {"t": op.t, "id": op.id}});
            if !missing.contains(&m) {
                missing.push(m);
            }
        }
    }
    Ok((!missing.is_empty()).then_some(missing))
}
