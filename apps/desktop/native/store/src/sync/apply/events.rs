//! 本机事件（ADR §2.3「本机事件」）：应用的事务把它携带的原事件逐条写入本地 `events`，沿用写入方首次提交时
//! 生成的 ULID 作为 `id`，靠 `UNIQUE (project_id, id)` 去重；`seq` 取本机项目序号，载荷补 `"site"`。
//! 全局镜像照本机写入的形状写（`events::append_event_as`），本机的 `since_seq` delta、时间线照常工作。

use rusqlite::{OptionalExtension, Transaction};
use serde_json::Value;

use super::super::internal;
use crate::events::{NewEvent, append_event_as};

fn text<'a>(ev: &'a Value, k: &str) -> Option<&'a str> {
    ev.get(k).and_then(Value::as_str)
}

/// 写入一条远端事件；已有同 ID 的就跳过。知识库（项目 `""`）没有事件流，不写。
pub(super) fn insert(
    tx: &Transaction<'_>,
    project: &str,
    site: u16,
    ev: &Value,
) -> rusqlite::Result<()> {
    let Some(id) = text(ev, "id") else {
        return Err(internal("SYNC_EVENT", "事件没有 id"));
    };
    if project.is_empty() {
        return Ok(());
    }
    let here: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM events WHERE project_id = ?1 AND id = ?2",
            [project, id],
            |r| r.get(0),
        )
        .optional()?;
    if here.is_some() {
        return Ok(());
    }
    let payload = match ev.get("payload") {
        Some(Value::Object(m)) => {
            let mut m = m.clone();
            m.insert("site".into(), Value::from(site));
            Value::Object(m)
        }
        Some(other) => other.clone(),
        None => Value::Object(serde_json::Map::new()),
    };
    let payload_json = payload.to_string();
    let e = NewEvent {
        project_id: project,
        kind: text(ev, "type").unwrap_or_default(),
        actor_type: text(ev, "actor_type").unwrap_or("SYSTEM"),
        actor_id: text(ev, "actor_id").unwrap_or_default(),
        session_id: text(ev, "session_id"),
        aggregate_type: text(ev, "aggregate_type").unwrap_or_default(),
        aggregate_id: text(ev, "aggregate_id").unwrap_or_default(),
        correlation_id: text(ev, "correlation_id"),
        op_id: text(ev, "op_id"),
        payload_json: &payload_json,
        at: text(ev, "created_at").unwrap_or_default(),
    };
    append_event_as(tx, &e, Some(id)).map_err(|e| match e {
        crate::events::EventError::Sqlite(e) => e,
        other => internal("SYNC_EVENT", other.to_string()),
    })?;
    Ok(())
}
