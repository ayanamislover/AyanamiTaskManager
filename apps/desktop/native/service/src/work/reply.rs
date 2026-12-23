//! 用户在 ATM 里直接回复 Agent（ATM-T-1338）。
//!
//! - 回复写成任务的一条进展，任务离开「等你回复」：提问的会话还在线就接着做，否则退回 READY 等人接手。
//! - 没被看到的回复列在 brief 的 `replies` 里；Agent 第一次写这个任务时回执再带一次原话，从此算收到。

use super::Target;
use super::core::{NewProgress, Work, db};
use crate::fp::JsValue;
use crate::write::{Family, FpInput, Service, Written};
use atm_domain::capability::Capability;
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::{Principal, PrincipalKind};
use atm_domain::project_keys::ProjectKeys;
use atm_domain::text::js_trim;
use atm_domain::work::{Status, WorkState};
use rusqlite::params;
use serde_json::{Value, json};

pub const REPLY_OPERATION: &str = "work.reply";
pub const REPLY_MAX: usize = 4000;

#[derive(Clone, Debug)]
pub struct ReplyRequest {
    pub task_key: String,
    pub text: String,
}

pub(super) fn run(w: &mut Work<'_>, req: &ReplyRequest) -> Result<Value, DomainError> {
    let mut task = w.load_by_key(&req.task_key)?;
    let key = w.task_key(&task);
    if task.status().is_terminal() {
        return Err(DomainError::new(
            ErrorCode::INVALID_TRANSITION,
            format!("{key} 已经结束，回复没有人接"),
        )
        .detail("task_key", key)
        .detail("current_status", task.status().as_str()));
    }
    let text = js_trim(&req.text);
    let asked = task.status() == Status::WaitingUser;
    let question = task.waiting_for.clone().filter(|_| asked);
    w.add_progress(
        &task,
        &key,
        &NewProgress {
            summary: text,
            percent: None,
            bucket: None,
            completed: json!([]),
            next: json!([]),
            blocker: None,
            evidence: json!([]),
        },
    )?;
    if asked {
        let online: bool = w
            .tx
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM agent_sessions WHERE project_id = ?1 AND id = ?2 AND connection_state = 'ONLINE')",
                params![w.project, task.claimed_by],
                |r| r.get(0),
            )
            .map_err(db)?;
        task.clear_waiting();
        if online {
            task.state = WorkState::from_status(Status::InProgress);
        } else {
            task.state = WorkState::from_status(Status::Ready);
            task.drop_claim();
        }
    }
    task.version += 1;
    w.save(&task)?;
    w.emit(
        "work.replied",
        "WORK_ITEM",
        &task.id,
        &json!({ "key": key, "title": task.title, "status": task.status().as_str(), "summary": text }),
    )?;
    let id = w.ulid()?;
    w.tx.execute(
        "INSERT INTO work_item_replies (project_id, id, work_item_id, question, reply, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![w.project, id, task.id, question, text, w.now_iso],
    )
    .map_err(db)?;
    w.finish()?;
    atm_store::sync::settle(w.tx).map_err(db)?;
    Ok(json!({
        "items": [crate::ui::hydrated(w.tx, &w.project, &w.keys, &task.id)?],
        "sequence": w.sequence,
    }))
}

/// Agent 刚写过的这些任务上还没看到的回复：交给它，并记为已看到。
pub(crate) fn take(w: &Work<'_>, tasks: &[String]) -> Result<Vec<Value>, DomainError> {
    if w.actor().kind != PrincipalKind::Agent {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for id in tasks {
        let found = unseen(w.tx, &w.project, &w.keys, Some(id), 10)?;
        if found.is_empty() {
            continue;
        }
        out.extend(found);
        w.tx.execute(
            "UPDATE work_item_replies SET seen_at = ?3 WHERE project_id = ?1 AND work_item_id = ?2 AND seen_at IS NULL",
            params![w.project, id, w.now_iso],
        )
        .map_err(db)?;
    }
    Ok(out)
}

/// 写进服务结果；没有就不出现。
pub(crate) fn attach(
    w: &Work<'_>,
    tasks: &[String],
    result: &mut Value,
) -> Result<(), DomainError> {
    let replies = take(w, tasks)?;
    if !replies.is_empty() {
        result["replies"] = Value::Array(replies);
    }
    Ok(())
}

/// 还没有 Agent 看到的回复，最近的在前；只算没结束的任务。
pub(crate) fn unseen(
    tx: &rusqlite::Connection,
    project: &str,
    keys: &ProjectKeys,
    task: Option<&str>,
    limit: i64,
) -> Result<Vec<Value>, DomainError> {
    tx.prepare_cached(
        "SELECT w.local_no, w.title, w.status, r.question, r.reply, r.at
         FROM work_item_replies r JOIN work_items w ON w.project_id = r.project_id AND w.id = r.work_item_id
         WHERE r.project_id = ?1 AND r.seen_at IS NULL AND (?2 IS NULL OR r.work_item_id = ?2)
           AND (?2 IS NOT NULL OR w.status NOT IN ('DONE', 'CANCELLED'))
         ORDER BY r.at DESC, r.id DESC LIMIT ?3",
    )
    .map_err(db)?
    .query_map(params![project, task, limit], |r| {
        Ok(json!({
            "key": keys.task(r.get(0)?),
            "title": r.get::<_, String>(1)?,
            "status": r.get::<_, String>(2)?,
            "question": r.get::<_, Option<String>>(3)?,
            "reply": r.get::<_, String>(4)?,
            "at": r.get::<_, String>(5)?,
        }))
    })
    .map_err(db)?
    .collect::<rusqlite::Result<_>>()
    .map_err(db)
}

impl Service {
    /// 用户的回复。Agent 不能替用户回答。
    pub fn reply_work_item(
        &self,
        principal: &Principal,
        target: &Target,
        req: ReplyRequest,
    ) -> Result<Written, DomainError> {
        if principal.kind() != PrincipalKind::User {
            return Err(super::core::invalid_argument(
                "operation",
                "reply 只由用户在 ATM 窗口里发出",
            ));
        }
        if js_trim(&req.text).is_empty() {
            return Err(super::core::validation("reply", "回复不能为空"));
        }
        let fp = json!({ "task_key": req.task_key.trim(), "reply": js_trim(&req.text) });
        let fingerprint: FpInput = Box::new(move |_, family, _| {
            matches!(family, Family::CanonV2).then(|| JsValue::from_json(&fp))
        });
        self.write(
            principal,
            target.request(Capability::WorkPatch, REPLY_OPERATION, fingerprint),
            move |tx, ctx| run(&mut Work::open(tx, ctx)?, &req),
        )
    }
}
