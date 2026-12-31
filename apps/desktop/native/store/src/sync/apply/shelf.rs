//! 搁置单元（`shf`）的落库，与它遇到另一台的动静时怎么办。
//!
//! 「一动就回来」由迁移 0009 的触发器管，落库对方的修改时照样触发，但在这里只是初筛：对方的修改到得晚，不一定是搁置
//! 之后的动静；落库改到的列也和写的那台不同，会多删（会话关闭的时间），也会漏删（只改了任务行修改时间的）。所以落完
//! 之后以 [`moved`] 为准：动静比搁置晚的回来，和一台电脑上一样；其余的放回去。两边是不是真的一样，由
//! `service/tests/assign.rs` 的 `shelving_on_two_computers_behaves_like_on_one` 逐步对照。
//!
//! 「回来」要告诉另一台，版本时间是那次动静的时间，不是收到它的时间：那边在这之后又搁置过的话，后来的那次才算数。
//! 程序自己搁置的不会压过另一台的动静，见 `plan.rs` 的 `after_news`。
//!
//! 搁置一个任务时，下面有在线会话正领着的不跟着。会话在不在线只有它那台知道，所以由那台在收到搁置时留下来（[`busy`]）。

use atm_sync_protocol::desk::ids::{Hlc, Rev};
use atm_sync_protocol::desk::record::{Body, OpKind, Row, TxRecord};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};
use std::collections::HashMap;

use super::super::protocol;
use super::rows::sql;
use super::view::{View, id_of};

/// 写（`row` 是镜像）或删一行搁置。
pub(super) fn put(
    conn: &Connection,
    project: &str,
    task: &str,
    row: Option<&Map<String, Value>>,
) -> rusqlite::Result<()> {
    let Some(row) = row else {
        conn.prepare_cached(
            "DELETE FROM work_item_shelf WHERE project_id = ?1 AND work_item_id = ?2",
        )?
        .execute([project, task])?;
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
/// 标脏告诉另一台。这台正在做的（[`busy`]）照收到之前的样子（`before`）放回去，同样告诉另一台。
///
/// 和搁置在同一笔里过来的动静，对方搁置时都知道：照对方的，留着。
pub(super) fn settle(
    view: &View<'_>,
    rec: &TxRecord,
    before: &Before,
) -> rusqlite::Result<Vec<(String, Hlc)>> {
    let moved = moved(view, rec)?;
    for task in &moved.unseen {
        put(view.conn, &view.project, task, None)?;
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
    let mut woken = Vec::new();
    for (key, rev, mirror) in gone {
        let task = id_of(&key);
        let shelved = Rev::parse(&rev).map_err(protocol)?;
        let told = rec
            .ops
            .iter()
            .any(|o| o.t == "shf" && matches!(o.kind, OpKind::L { r, .. } if r == shelved));
        match moved.at.get(&task) {
            Some(at) if *at > shelved.hlc && !told => woken.push((task, *at)),
            _ => {
                let row: Map<String, Value> = serde_json::from_str(&mirror)
                    .map_err(|e| super::super::internal("SYNC_STATE", format!("{key}：{e}")))?;
                put(view.conn, &view.project, &task, Some(&row))?;
            }
        }
    }
    for (task, shelved) in busy(view, rec)? {
        let row = before.get(&task).and_then(Option::as_ref);
        put(view.conn, &view.project, &task, row)?;
        woken.push((task, Hlc(shelved.0 + 1)));
    }
    Ok(woken)
}

/// 收到之前这台上的搁置行。
type Before = HashMap<String, Option<Map<String, Value>>>;

/// 这一笔搁置的各个任务，与写的那台搁置的时刻（行上的 `at`）、版本时间。
fn shelved(rec: &TxRecord) -> HashMap<&str, (&Value, Hlc)> {
    let mut all = HashMap::new();
    for op in &rec.ops {
        if let (
            OpKind::L {
                r,
                body: Body::Mirror(m),
                ..
            },
            "shf",
            Some(task),
        ) = (&op.kind, op.t.as_str(), op.id.as_str())
            && m.get("state").is_some_and(|s| s == "SHELVED")
        {
            all.insert(task, (m.get("at").unwrap_or(&Value::Null), r.hlc));
        }
    }
    all
}

/// 落库之前调用：这一笔要搁置的，记下它们现在的样子，给 [`busy`] 放回去用。
pub(super) fn before(view: &View<'_>, rec: &TxRecord) -> rusqlite::Result<Before> {
    let mut rows = view.conn.prepare_cached(
        "SELECT json_object('state', state, 'source', source, 'at', at, 'until', until)
           FROM work_item_shelf WHERE project_id = ?1 AND work_item_id = ?2",
    )?;
    let mut all = Before::new();
    for task in shelved(rec).into_keys() {
        let row: Option<String> = rows
            .query_row([view.project.as_str(), task], |r| r.get(0))
            .optional()?;
        let row = row
            .map(|row| serde_json::from_str(&row))
            .transpose()
            .map_err(|e| super::super::internal("SYNC_STATE", format!("shf|{task}：{e}")))?;
        all.insert(task.to_owned(), row);
    }
    Ok(all)
}

/// 跟着上层一起搁置（上层也在这一笔里，时刻相同）、领着它的会话却在这台上在线的，与搁置的版本时间。直接搁置它自己的不算。
/// 落库之后看：领取可能也在这一笔里放掉了。
fn busy(view: &View<'_>, rec: &TxRecord) -> rusqlite::Result<Vec<(String, Hlc)>> {
    let all = shelved(rec);
    let mut held = view.conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM work_items w
           JOIN agent_sessions s ON s.project_id = w.project_id AND s.id = w.claimed_by_session_id
          WHERE w.project_id = ?1 AND w.id = ?2 AND s.connection_state = 'ONLINE' AND s.origin_site IS NULL)",
    )?;
    let mut busy = Vec::new();
    for (task, (at, hlc)) in &all {
        let along = |up: &String| all.get(up.as_str()).is_some_and(|(a, _)| a == at);
        if held.query_row([view.project.as_str(), task], |r| r.get(0))?
            && above(view, task)?.iter().any(along)
        {
            busy.push(((*task).to_owned(), *hlc));
        }
    }
    Ok(busy)
}

/// 它上面各层。已经结束的任务不往上算。
fn above(view: &View<'_>, task: &str) -> rusqlite::Result<Vec<String>> {
    view.conn
        .prepare_cached(
            "WITH RECURSIVE up(id) AS (
               SELECT parent_id FROM work_items WHERE project_id = ?1 AND id = ?2 AND status NOT IN ('DONE', 'CANCELLED')
               UNION SELECT w.parent_id FROM up JOIN work_items w ON w.project_id = ?1 AND w.id = up.id)
             SELECT id FROM up WHERE id IS NOT NULL",
        )?
        .query_map([view.project.as_str(), task], |r| r.get(0))?
        .collect()
}

/// 一笔里的动静。
struct Moved {
    /// 每个任务最近一次动静的时间。
    at: HashMap<String, Hlc>,
    /// 其中在写的那台只改到任务行修改时间的：那一列不同步，触发器在这里看不见。
    unseen: Vec<String>,
}

/// 与写的那台同一套规则：任务改了、开了工、勾了检查项、单独记了进度、用户回复了，它自己和上面各层都算动了；随别的操作带的
/// 一句说明只算它自己。已经结束的任务不往上算：做完、取消一个子任务，上层不因此回来。
fn moved(view: &View<'_>, rec: &TxRecord) -> rusqlite::Result<Moved> {
    let project = view.project.as_str();
    let mut ticked = view.conn.prepare_cached(
        "SELECT work_item_id FROM checklist_items WHERE project_id = ?1 AND id = ?2",
    )?;
    let mut seen: Vec<(String, Hlc)> = Vec::new();
    let mut unseen: Vec<(String, Hlc)> = Vec::new();
    for op in &rec.ops {
        let id = op.id.as_str().unwrap_or_default();
        match (&op.kind, op.t.as_str()) {
            (OpKind::L { r, .. }, "wic" | "wis") => {
                seen.push((id.to_owned(), r.hlc));
                seen.extend(above(view, id)?.into_iter().map(|t| (t, r.hlc)));
            }
            (OpKind::L { r, .. }, "ck") if view.has_changed("ck", &op.id)? => {
                let task: Option<String> =
                    ticked.query_row([project, id], |r| r.get(0)).optional()?;
                if let Some(task) = task {
                    unseen.extend(above(view, &task)?.into_iter().map(|t| (t, r.hlc)));
                    unseen.push((task, r.hlc));
                }
            }
            (
                OpKind::A {
                    r,
                    row: Row::Inline(row),
                },
                "pu",
            ) => {
                let task = row.get("work_item_id").and_then(Value::as_str);
                seen.extend(task.map(|t| (t.to_owned(), r.hlc)));
            }
            _ => {}
        }
    }
    for task in worked(rec) {
        unseen.extend(above(view, task)?.into_iter().map(|t| (t, rec.hlc)));
        unseen.push((task.to_owned(), rec.hlc));
    }
    let mut at: HashMap<String, Hlc> = HashMap::new();
    for (task, when) in seen.into_iter().chain(unseen.iter().cloned()) {
        let slot = at.entry(task).or_insert(when);
        *slot = (*slot).max(when);
    }
    Ok(Moved {
        at,
        unseen: unseen.into_iter().map(|(task, _)| task).collect(),
    })
}

/// 开了工、受阻、等待、送验、单独记过进度（事件带 `worked`）、收到用户回复的任务，看写入方的事件：状态本来就是那样、
/// 又报了一次的，任务上没有变化可看。收工留的话也带 `worked`，但在写的那台
/// 上层没有因此回来。重新发布的历史进展不带事件，不算。
fn worked(rec: &TxRecord) -> impl Iterator<Item = &str> {
    let leaving = rec.ev.iter().any(|e| e["type"] == "agent.left");
    rec.ev
        .iter()
        .filter(move |e| match e["type"].as_str() {
            Some(
                "work.started"
                | "work.blocked"
                | "work.waiting"
                | "work.verification_requested"
                | "work.replied",
            ) => true,
            _ => !leaving && e["payload"]["worked"] == true,
        })
        .filter_map(|e| e["aggregate_id"].as_str())
}
