//! 搁置单元（`shf`）的落库，与它遇到另一台的动静时怎么办。
//!
//! 「一动就回来」由迁移 0009 的触发器管，落库对方的修改时照样触发。只是对方的修改到得晚，不一定是搁置之后的动静，
//! 所以落完之后按先后补一次：动静比搁置晚的回来，和一台电脑上一样；其余的放回去。
//!
//! 「回来」要告诉另一台，版本时间是那次动静的时间，不是收到它的时间：那边在这之后又搁置过的话，后来的那次才算数。
//! 程序自己搁置的不会压过另一台的动静，见 `plan.rs` 的 `after_news`。

use atm_sync_protocol::desk::ids::{Hlc, Rev};
use atm_sync_protocol::desk::record::{Op, OpKind, Row, TxRecord};
use rusqlite::{Connection, params};
use serde_json::{Map, Value};
use std::collections::HashMap;

use super::super::protocol;
use super::rows::sql;
use super::view::{View, id_of};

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

/// 落库之后调用（还拿着 `sync_applying`）：被触发器删掉的，该留的放回去；返回真该回来的任务与那次动静的时间，由调用方
/// 标脏告诉另一台。
///
/// 和搁置在同一笔里过来的动静，对方搁置时都知道：照对方的，留着。
pub(super) fn settle(view: &View<'_>, rec: &TxRecord) -> rusqlite::Result<Vec<(String, Hlc)>> {
    let ops = &rec.ops;
    // 只给子任务记了进展：触发器带回它自己，上面各层靠任务行的修改时间，那一列不同步，这里补上。
    for task in worked(rec) {
        view.conn
            .prepare_cached(
                "WITH RECURSIVE up(id) AS (
                   SELECT parent_id FROM work_items WHERE project_id = ?1 AND id = ?2 AND status NOT IN ('DONE', 'CANCELLED')
                   UNION SELECT w.parent_id FROM up JOIN work_items w ON w.project_id = ?1 AND w.id = up.id)
                 DELETE FROM work_item_shelf WHERE project_id = ?1 AND work_item_id IN (SELECT id FROM up)",
            )?
            .execute([view.project.as_str(), task])?;
    }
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
        let shelved = Rev::parse(&rev).map_err(protocol)?;
        let told = ops
            .iter()
            .any(|o| o.t == "shf" && matches!(o.kind, OpKind::L { r, .. } if r == shelved));
        match moved.get(&task) {
            Some(at) if *at > shelved.hlc && !told => woken.push((task, *at)),
            _ => {
                let row: Map<String, Value> = serde_json::from_str(&mirror)
                    .map_err(|e| super::super::internal("SYNC_STATE", format!("{key}：{e}")))?;
                put(view.conn, &view.project, &task, Some(&row))?;
            }
        }
    }
    Ok(woken)
}

/// 这一笔里单独记过进度的任务，看写入方的事件：随别的操作带的一句说明（没有 `worked`）和收工留的话不算，在写的那台
/// 上层也没有因此回来。重新发布的历史进展不带事件，也不算。
fn worked(rec: &TxRecord) -> impl Iterator<Item = &str> {
    let leaving = rec.ev.iter().any(|e| e["type"] == "agent.left");
    rec.ev
        .iter()
        .filter(move |e| !leaving && e["payload"]["worked"] == true)
        .filter_map(|e| e["aggregate_id"].as_str())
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
