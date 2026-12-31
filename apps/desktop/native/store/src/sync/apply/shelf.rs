//! 搁置单元（`shf`）的落库，与它遇到另一台的动静时怎么办。
//!
//! 「一动就回来」由迁移 0009 的触发器管，落库对方的修改时照样触发。只是对方的修改到得晚，不一定是搁置之后的动静，
//! 所以落完之后按先后补一次：
//! - 动静比搁置晚：回来，和一台电脑上一样；
//! - 动静比搁置早：主动搁置的放回去；自动搁置的，动静要是就在它「这么多天没动」的那段里，说明判断时还不知道，也回来；
//! - 同一次发布里一起过来的：放回去。

use atm_sync_protocol::desk::ids::{Hlc, Rev};
use atm_sync_protocol::desk::record::{Op, OpKind, Row};
use rusqlite::{Connection, params};
use serde_json::{Map, Value};
use std::collections::HashMap;

use super::super::protocol;
use super::rows::sql;
use super::view::{View, id_of};
use crate::AUTO_SHELVE_DAYS;

pub(super) fn put(
    conn: &Connection,
    project: &str,
    task: &str,
    row: Option<&Map<String, Value>>,
) -> rusqlite::Result<()> {
    let Some(row) = row else {
        conn.execute(
            "DELETE FROM work_item_shelf WHERE project_id = ?1 AND work_item_id = ?2",
            [project, task],
        )?;
        return Ok(());
    };
    let col = |c: &str| sql(row.get(c).unwrap_or(&Value::Null));
    conn.execute(
        "INSERT OR REPLACE INTO work_item_shelf (project_id, work_item_id, state, source, at, until)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![project, task, col("state"), col("source"), col("at"), col("until")],
    )?;
    Ok(())
}

/// 落库之后调用（还拿着 `sync_applying`）：被触发器删掉的，该留的放回去；返回真该回来的任务，由调用方标脏告诉另一台。
pub(super) fn settle(view: &View<'_>, ops: &[Op]) -> rusqlite::Result<Vec<String>> {
    let gone: Vec<(String, String, String)> = view
        .conn
        .prepare_cached(
            "SELECT h.unit_key, h.rev, h.mirror_json FROM sync_heads h
              WHERE h.project_id = ?1 AND h.unit_key >= 'shf|' AND h.unit_key < 'shf}' AND h.deleted = 0
                AND NOT EXISTS (SELECT 1 FROM work_item_shelf s WHERE s.project_id = h.project_id
                                  AND s.work_item_id = json_extract(h.mirror_json, '$.work_item_id'))",
        )?
        .query_map([&view.project], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if gone.is_empty() {
        return Ok(Vec::new());
    }
    let moved = moved(view, ops)?;
    let mut woken = Vec::new();
    for (key, rev, mirror) in gone {
        let task = id_of(&key);
        let row: Map<String, Value> = serde_json::from_str(&mirror)
            .map_err(|e| super::super::internal("SYNC_STATE", format!("{key}：{e}")))?;
        let shelved = Rev::parse(&rev).map_err(protocol)?.hlc;
        let auto = row.get("source").and_then(Value::as_str) == Some("AUTO");
        let back = moved.get(&task).is_some_and(|at| {
            let before = shelved.physical_ms().saturating_sub(at.physical_ms());
            *at > shelved
                || (auto && *at < shelved && before < AUTO_SHELVE_DAYS as u64 * 86_400_000)
        });
        if back {
            woken.push(task);
        } else {
            put(view.conn, &view.project, &task, Some(&row))?;
        }
    }
    Ok(woken)
}

/// 本事务里每个任务最近一次动静的时间；子任务的算到上面各层。
fn moved(view: &View<'_>, ops: &[Op]) -> rusqlite::Result<HashMap<String, Hlc>> {
    let mut up = view.conn.prepare_cached(
        "WITH RECURSIVE up(id) AS (
           SELECT ?2 UNION SELECT w.parent_id FROM up
             JOIN work_items w ON w.project_id = ?1 AND w.id = up.id WHERE w.parent_id IS NOT NULL)
         SELECT id FROM up",
    )?;
    let mut out: HashMap<String, Hlc> = HashMap::new();
    for op in ops {
        let (task, at) = match (&op.kind, op.t.as_str()) {
            (OpKind::L { r, .. }, "wic" | "wis") => (op.id.as_str(), r.hlc),
            (
                OpKind::A {
                    r,
                    row: Row::Inline(row),
                },
                "pu",
            ) => (row.get("work_item_id").and_then(Value::as_str), r.hlc),
            _ => continue,
        };
        let Some(task) = task else { continue };
        for id in up.query_map([view.project.as_str(), task], |r| r.get::<_, String>(0))? {
            let slot = out.entry(id?).or_insert(at);
            *slot = (*slot).max(at);
        }
    }
    Ok(out)
}
