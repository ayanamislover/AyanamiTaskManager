//! 单元的当前行 → 镜像（§2.6、§4）、范围、引用闭包表（§4「引用闭包」）、事件的线上形状（§5.8）。
//!
//! 镜像只含 [`crate::sync_schema::UNITS`] 里的复制列：TEXT → 字符串，INTEGER → 整数，REAL → 数字，NULL → `null`；
//! `*_json` 列按存储的原文作为字符串，不解析。例外两处（§4）：
//! - `ses.origin_site`：本机行为 NULL（本机会话）时写本机的 site；
//! - `kb`：`{snapshot, archived}`，`snapshot` 是头修订的 snapshot 去掉 `id`、`revision`、`revisionId`，另加 `origin_id`。

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Row as SqlRow};
use serde_json::{Map, Number, Value};

use super::internal;
use crate::sync_schema::{Merge, NUMBERED, UNITS, Unit};

/// 没有业务表的 A 单元（§4 `ack`、`ali`，WI-04）：不挂触发器（不在 [`UNITS`] 里）。本机写入方
/// 先写它们的同步表（`sync_conflict_acks`、`sync_aliases`），再自己往 `sync_dirty` 插一行标脏
/// （[`super::apply::ack_conflict`]、改号），flush 照常从同步表读当前值、发出事实。
pub const VIRTUAL: &[Unit] = &[
    Unit {
        code: "ack",
        table: "sync_conflict_acks",
        merge: Merge::A,
        columns: &[],
        watch: &[],
        delete: false,
        project: "{r}.project_id",
        identity: "json_quote({r}.conflict_id)",
        scope: "'base'",
    },
    Unit {
        code: "ali",
        table: "sync_aliases",
        merge: Merge::A,
        columns: &["entity_type", "origin_site", "merged_at", "src"],
        watch: &[],
        delete: false,
        project: "{r}.project_id",
        identity: "json_array({r}.old_key, {r}.entity_id)",
        scope: "'base'",
    },
];

/// 单元代码 → 清单里的定义（`$ev` 与没有业务表的 `ack`、`ali` 也在）。
pub fn unit(code: &str) -> Option<&'static Unit> {
    UNITS.iter().chain(VIRTUAL).find(|u| u.code == code)
}

/// 行会被硬删、删除要告诉另一台的单元。
pub fn deletable(code: &str) -> bool {
    unit(code).is_some_and(|u| u.delete)
}

pub fn numbered(code: &str) -> bool {
    NUMBERED.iter().any(|(c, _)| *c == code)
}

/// 同一业务行的组合单元在一组（§5.8 拆分的单位）：`wic`/`wis`/`wia`、`rr`/`rrn`、`rs`/`rsn`。
pub fn group_key(code: &str, unit_key: &str, id: &Value) -> String {
    let table = match code {
        "wic" | "wis" | "wia" => "work_items",
        "rr" | "rrn" => "review_requests",
        "rs" | "rsn" => "review_submissions",
        _ => return unit_key.to_owned(),
    };
    format!("{table}|{id}")
}

/// 一行的镜像与它所在的范围。
#[derive(Clone, Debug, PartialEq)]
pub struct Current {
    pub mirror: Map<String, Value>,
    pub scope: String,
}

/// 引用来自镜像的哪一列，或单元身份数组的哪一位（`rel`）。
#[derive(Clone, Copy, Debug)]
pub enum Ref {
    Col(&'static str),
    Id(usize),
}

/// §4「引用闭包」表：`(单元, 引用, 目标单元)`。`wic` 被补发时同时补发 `wis`，`rr`、`rs` 带上 `rrn`、`rsn`
/// （[`companions`]）。
pub const REFS: &[(&str, Ref, &str)] = &[
    ("ms", Ref::Col("objective_id"), "obj"),
    ("wic", Ref::Col("parent_id"), "wic"),
    ("wic", Ref::Col("objective_id"), "obj"),
    ("wic", Ref::Col("milestone_id"), "ms"),
    ("wic", Ref::Col("created_by_agent_id"), "agt"),
    ("wic", Ref::Col("created_by_session_id"), "ses"),
    ("wis", Ref::Col("duplicate_of_id"), "wic"),
    ("wis", Ref::Col("superseded_by_id"), "wic"),
    ("wis", Ref::Col("assignee_agent_id"), "agt"),
    ("wis", Ref::Col("claimed_by_session_id"), "ses"),
    ("ck", Ref::Col("work_item_id"), "wic"),
    ("blk", Ref::Col("work_item_id"), "wic"),
    ("pu", Ref::Col("work_item_id"), "wic"),
    ("pu", Ref::Col("session_id"), "ses"),
    ("rel", Ref::Id(0), "wic"),
    ("rel", Ref::Id(1), "wic"),
    ("shf", Ref::Col("work_item_id"), "wic"),
    ("rr", Ref::Col("review_work_item_id"), "wic"),
    ("rr", Ref::Col("parent_work_item_id"), "wic"),
    ("rr", Ref::Col("parent_checklist_id"), "ck"),
    ("rr", Ref::Col("created_by_session_id"), "ses"),
    ("rs", Ref::Col("request_id"), "rr"),
    ("rs", Ref::Col("record_id"), "rec"),
    ("rs", Ref::Col("reviewer_session_id"), "ses"),
    ("rec", Ref::Col("supersedes_id"), "rec"),
    ("rec", Ref::Col("work_item_id"), "wic"),
    ("ses", Ref::Col("agent_id"), "agt"),
    ("sesx", Ref::Col("parent_session_id"), "ses"),
    ("sesx", Ref::Col("predecessor_session_id"), "ses"),
    ("sesx", Ref::Col("current_work_item_id"), "wic"),
    ("ho", Ref::Col("work_item_id"), "wic"),
    ("ho", Ref::Col("from_session_id"), "ses"),
    ("ho", Ref::Col("to_session_id"), "ses"),
    ("ho", Ref::Col("ack_by_session"), "ses"),
    ("ho", Ref::Col("to_agent_id"), "agt"),
    ("pup", Ref::Col("session_id"), "ses"),
];

/// 发出某个单元时，同一行里从没发过、必须一起发出的单元（§4：新建行需要两组；编号单元与事实同事务）。
/// 外部工具建的任务、会话可能先被 ATM 改状态，所以 `wis`、`wia` 也带上 `wic`，`sesx` 带上 `ses`：不然内容那一组落在
/// 另一条记录里，两条互相等，另一台永远收不齐。
pub fn companions(code: &str) -> &'static [&'static str] {
    match code {
        "wic" => &["wis"],
        "wis" | "wia" => &["wic"],
        "sesx" => &["ses"],
        "rr" => &["rrn"],
        "rs" => &["rsn"],
        _ => &[],
    }
}

/// 单元镜像里引用的目标：`(目标单元, 目标身份)`。
pub fn references(
    code: &str,
    id: &Value,
    mirror: &Map<String, Value>,
) -> Vec<(&'static str, Value)> {
    REFS.iter()
        .filter(|(c, _, _)| *c == code)
        .filter_map(|(_, from, target)| {
            let v = match from {
                Ref::Col(col) => mirror.get(*col),
                Ref::Id(i) => id.get(*i),
            }?;
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(|s| (*target, Value::String(s.to_owned())))
        })
        .collect()
}

/// `what` 说的是哪一行的哪一列，只在报错时算：外部写进来的坏值得由人去改，要找得到它。
fn sql_value(v: ValueRef<'_>, what: impl Fn() -> String) -> rusqlite::Result<Value> {
    let bad = |why: &str| internal("SYNC_MIRROR_VALUE", format!("{} {why}", what()));
    Ok(match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => Number::from_f64(f)
            .map(Value::Number)
            .ok_or_else(|| bad("不是有限数"))?,
        // 外部工具写的文本可能存成 BLOB（sqlite3 的 `readfile`）。
        ValueRef::Text(t) | ValueRef::Blob(t) => Value::String(
            std::str::from_utf8(t)
                .map_err(|_| bad("不是 UTF-8"))?
                .to_owned(),
        ),
    })
}

fn id_str<'a>(id: &'a Value, code: &str) -> rusqlite::Result<&'a str> {
    id.as_str()
        .ok_or_else(|| internal("SYNC_UNIT_ID", format!("{code} 的身份 {id}")))
}

/// 本机这个单元的当前行（事务里的当前值）；行不存在时 `None`。`site` 是本机 site（`ses.origin_site` 用）。
pub fn read_row(
    conn: &Connection,
    u: &Unit,
    project_id: &str,
    id: &Value,
    site: Option<u16>,
) -> rusqlite::Result<Option<Current>> {
    if u.code == "kb" {
        return read_kb(conn, id_str(id, u.code)?);
    }
    if u.merge == Merge::Event {
        return Err(internal("SYNC_UNIT_ID", "事件不是单元"));
    }
    if VIRTUAL.iter().any(|v| v.code == u.code) {
        return read_virtual(conn, u, project_id, id);
    }
    let scope = u.scope.replace("{r}", "t");
    let cols: Vec<String> = u.columns.iter().map(|c| format!("t.{c}")).collect();
    let select = format!("SELECT {}, {scope} FROM {} t", cols.join(", "), u.table);
    let n = u.columns.len();
    let build = |r: &SqlRow<'_>| -> rusqlite::Result<Current> {
        let mut mirror = Map::new();
        for (i, c) in u.columns.iter().enumerate() {
            let what = || format!("{} 的 {id}（项目 {project_id}）的 {c}", u.table);
            mirror.insert((*c).to_owned(), sql_value(r.get_ref(i)?, what)?);
        }
        Ok(Current {
            mirror,
            scope: r.get(n)?,
        })
    };
    let found = match u.code {
        "prj" => conn
            .query_row(
                &format!("{select} WHERE t.id = ?1"),
                [id_str(id, u.code)?],
                build,
            )
            .optional()?,
        "rel" => {
            let part = |i: usize| {
                id.get(i)
                    .and_then(Value::as_str)
                    .ok_or_else(|| internal("SYNC_UNIT_ID", format!("rel 的身份 {id}")))
            };
            conn.query_row(
                &format!(
                    "{select} WHERE t.project_id = ?1 AND t.source_id = ?2 AND t.target_id = ?3 AND t.relation_type = ?4"
                ),
                [project_id, part(0)?, part(1)?, part(2)?],
                build,
            )
            .optional()?
        }
        _ => conn
            .query_row(
                &format!(
                    "{select} WHERE t.project_id = ?1 AND t.{} = ?2",
                    if u.code == "shf" {
                        "work_item_id"
                    } else {
                        "id"
                    }
                ),
                [project_id, id_str(id, u.code)?],
                build,
            )
            .optional()?,
    };
    Ok(found.map(|mut c| {
        if u.code == "ses"
            && let Some(site) = site
            && c.mirror.get("origin_site").is_some_and(Value::is_null)
        {
            c.mirror.insert("origin_site".into(), Value::from(site));
        }
        c
    }))
}

/// `ack`（身份是冲突 ID，没有列）与 `ali`（身份 `[old_key, entity_id]`）：从同步表读。
fn read_virtual(
    conn: &Connection,
    u: &Unit,
    project_id: &str,
    id: &Value,
) -> rusqlite::Result<Option<Current>> {
    let found = if u.code == "ack" {
        conn.query_row(
            "SELECT 1 FROM sync_conflict_acks WHERE project_id = ?1 AND conflict_id = ?2",
            [project_id, id_str(id, u.code)?],
            |_| Ok(Map::new()),
        )
        .optional()?
    } else {
        let part = |i: usize| {
            id.get(i)
                .and_then(Value::as_str)
                .ok_or_else(|| internal("SYNC_UNIT_ID", format!("ali 的身份 {id}")))
        };
        conn.query_row(
            "SELECT entity_type, origin_site, merged_at, src FROM sync_aliases
              WHERE project_id = ?1 AND old_key = ?2 AND entity_id = ?3",
            [project_id, part(0)?, part(1)?],
            |r| {
                let mut m = Map::new();
                for (i, c) in u.columns.iter().enumerate() {
                    let what = || format!("{} 的 {id}（项目 {project_id}）的 {c}", u.table);
                    m.insert((*c).to_owned(), sql_value(r.get_ref(i)?, what)?);
                }
                Ok(m)
            },
        )
        .optional()?
    };
    Ok(found.map(|mirror| Current {
        mirror,
        scope: "base".into(),
    }))
}

/// 知识条目（§4「知识」）：头表 + 头修订的 snapshot。
fn read_kb(conn: &Connection, slug: &str) -> rusqlite::Result<Option<Current>> {
    let row: Option<(String, i64, Value)> = conn
        .query_row(
            "SELECT e.id, e.archived, r.snapshot FROM knowledge_entries e
               JOIN knowledge_revisions r ON r.entry_id = e.id AND r.revision = e.head_revision
             WHERE e.slug = ?1",
            [slug],
            |r| {
                let snapshot = sql_value(r.get_ref(2)?, || format!("知识 {slug} 的 snapshot"))?;
                Ok((r.get(0)?, r.get(1)?, snapshot))
            },
        )
        .optional()?;
    let Some((entry_id, archived, snapshot)) = row else {
        return Ok(None);
    };
    let Value::Object(mut snapshot) =
        serde_json::from_str::<Value>(snapshot.as_str().unwrap_or_default())
            .map_err(|e| internal("SYNC_MIRROR_VALUE", format!("知识 {slug} 的 snapshot：{e}")))?
    else {
        return Err(internal(
            "SYNC_MIRROR_VALUE",
            format!("知识 {slug} 的 snapshot 不是对象"),
        ));
    };
    for k in ["id", "revision", "revisionId"] {
        snapshot.remove(k);
    }
    snapshot.insert("origin_id".into(), Value::String(entry_id));
    let mut mirror = Map::new();
    mirror.insert("snapshot".into(), Value::Object(snapshot));
    mirror.insert("archived".into(), Value::from(archived));
    Ok(Some(Current {
        mirror,
        scope: "kb".into(),
    }))
}

/// 单元不存在时（墓碑）的范围：清单里的范围表达式是常量时就是它；`rec` 的范围取决于行，没有行时按 `records`。
pub fn static_scope(u: &Unit) -> String {
    u.scope
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .unwrap_or("records")
        .to_owned()
}

/// `(project_id, scope)` 正在捕获。
pub fn scope_open(conn: &Connection, project_id: &str, scope: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sync_scope WHERE project_id = ?1 AND scope = ?2)",
        [project_id, scope],
        |r| r.get(0),
    )
}

/// 一条事件的线上形状（§5.8 `ev`）与它的 `seq`；事件不存在时 `None`。`payload` 解析成 JSON。
pub fn read_event(
    conn: &Connection,
    project_id: &str,
    event_id: &str,
) -> rusqlite::Result<Option<(i64, Value)>> {
    let row = conn
        .query_row(
            "SELECT seq, id, type, actor_type, actor_id, session_id, aggregate_type, aggregate_id,
                    correlation_id, payload_json, created_at, op_id
               FROM events WHERE project_id = ?1 AND id = ?2",
            [project_id, event_id],
            |r| {
                let text = |i: usize| -> rusqlite::Result<Value> {
                    sql_value(r.get_ref(i)?, || format!("事件 {event_id}"))
                };
                Ok((
                    r.get::<_, i64>(0)?,
                    [
                        ("id", text(1)?),
                        ("type", text(2)?),
                        ("actor_type", text(3)?),
                        ("actor_id", text(4)?),
                        ("session_id", text(5)?),
                        ("aggregate_type", text(6)?),
                        ("aggregate_id", text(7)?),
                        ("correlation_id", text(8)?),
                    ],
                    text(9)?,
                    text(10)?,
                    text(11)?,
                ))
            },
        )
        .optional()?;
    let Some((seq, head, payload, created_at, op_id)) = row else {
        return Ok(None);
    };
    let payload: Value = serde_json::from_str(payload.as_str().unwrap_or_default())
        .map_err(|e| internal("SYNC_EVENT_PAYLOAD", format!("事件 {event_id}：{e}")))?;
    let mut ev = Map::new();
    for (k, v) in head {
        ev.insert(k.into(), v);
    }
    ev.insert("payload".into(), payload);
    ev.insert("created_at".into(), created_at);
    ev.insert("op_id".into(), op_id);
    Ok(Some((seq, Value::Object(ev))))
}
