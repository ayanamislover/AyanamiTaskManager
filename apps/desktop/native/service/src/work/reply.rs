//! 用户在 ATM 里直接回复 Agent（ATM-T-1338）。
//!
//! - 回复写成任务的一条进展，任务离开「等你回复」：提问的会话还在线就接着做，否则退回 READY 等人接手。
//! - 没被看到的回复列在 brief 的 `replies` 里；Agent 第一次写这个任务时回执再带一次原话，从此算收到。

use super::Target;
use super::closeout::holder_online;
use super::core::{NewProgress, Work, db};
use super::patch::lineage_holds;
use super::shelf::SHELVED_SQL;
use crate::fp::JsValue;
use crate::read::lists::READY_SQL;
use crate::sites::ELSEWHERE_SQL;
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
/// 还没有 Agent 看过的。正文那条进展被「按项目恢复」退掉了的不算；再恢复回来又算，所以不删记录。
const UNSEEN_SQL: &str = "r.seen_at IS NULL AND EXISTS (SELECT 1 FROM progress_updates u
    WHERE u.project_id = r.project_id AND u.work_item_id = r.work_item_id AND u.created_at = r.at)";
/// 一次最多交多少条；更多的下一次写再给。
const SHOWN: i64 = 10;

#[derive(Clone, Debug)]
pub struct ReplyRequest {
    pub task_key: String,
    pub text: String,
    /// 用户写回复时屏上的问题。Agent 期间换了问题就不收：答的不是这一句。
    pub question: Option<String>,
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
    let mut question = task.waiting_for.clone().filter(|_| asked);
    if let (Some(seen), Some(now)) = (&req.question, &question)
        && js_trim(seen) != js_trim(now)
    {
        return Err(DomainError::new(
            ErrorCode::VERSION_CONFLICT,
            format!("Agent 换了问题：{now}"),
        )
        .detail("waiting_for", now.as_str())
        .detail("task_key", key));
    }
    // 问题已经不在了（Agent 自己接着做了）：话照收，注明答的是哪一句。
    question = question.or_else(|| req.question.clone());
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
            worked: false,
        },
    )?;
    if asked {
        let online = holder_online(w, &task)?;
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

/// 这个任务上有还没有 Agent 看过的回复。
pub(crate) fn pending(w: &Work<'_>, task: &str) -> Result<bool, DomainError> {
    w.tx.prepare_cached(&format!("SELECT EXISTS (SELECT 1 FROM work_item_replies r WHERE r.project_id = ?1 AND r.work_item_id = ?2 AND {UNSEEN_SQL})"))
    .map_err(db)?
    .query_row([w.project.as_str(), task], |r| r.get(0))
    .map_err(db)
}

/// Agent 刚写过的这些任务上还没看到的回复：交给它，并记为已看到。提问的会话还在线、领着任务时，
/// 别的会话顺手写一笔拿不走它的回复。
fn take(w: &Work<'_>, tasks: &[String]) -> Result<Vec<Value>, DomainError> {
    if w.actor().kind != PrincipalKind::Agent {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for id in tasks {
        if !pending(w, id)? {
            continue;
        }
        let task = w.load(id)?;
        if task.claimed_by.is_some() && !lineage_holds(w, &task) && holder_online(w, &task)? {
            continue;
        }
        out.extend(unseen(w.tx, &w.project, &w.keys, id, SHOWN)?);
        w.tx.execute(
            &format!(
                "UPDATE work_item_replies SET seen_at = ?3 WHERE project_id = ?1 AND id IN (
                   SELECT r.id FROM work_item_replies r WHERE r.project_id = ?1 AND r.work_item_id = ?2 AND {UNSEEN_SQL}
                   ORDER BY r.at DESC, r.id DESC LIMIT ?4)"
            ),
            params![w.project, id, w.now_iso, SHOWN],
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

/// 一个任务上还没有 Agent 看到的回复，最近的在前，原话。
pub(crate) fn unseen(
    tx: &rusqlite::Connection,
    project: &str,
    keys: &ProjectKeys,
    task: &str,
    limit: i64,
) -> Result<Vec<Value>, DomainError> {
    tx.prepare_cached(&format!(
        "SELECT w.local_no, w.title, r.question, r.reply, r.at
         FROM work_item_replies r JOIN work_items w ON w.project_id = r.project_id AND w.id = r.work_item_id
         WHERE r.project_id = ?1 AND r.work_item_id = ?2 AND {UNSEEN_SQL}
         ORDER BY r.at DESC, r.id DESC LIMIT ?3"
    ))
    .map_err(db)?
    .query_map(params![project, task, limit], |r| {
        Ok(json!({
            "key": keys.task(r.get(0)?),
            "title": r.get::<_, String>(1)?,
            "question": r.get::<_, Option<String>>(2)?,
            "reply": r.get::<_, String>(3)?,
            "at": r.get::<_, String>(4)?,
        }))
    })
    .map_err(db)?
    .collect::<rusqlite::Result<_>>()
    .map_err(db)
}

/// brief 里的一条：只够看出「谁回了什么」，原话在写回执和 `atm_task_get` 里。
pub(crate) struct Heard {
    pub key: String,
    pub title: String,
    /// 没人接着，现在就能开工。
    pub startable: bool,
    question: Option<String>,
    reply: String,
}

impl Heard {
    pub fn view(&self) -> Value {
        let mut v =
            json!({ "key": self.key, "title": self.title, "reply": clip(&self.reply, 100) });
        if let Some(q) = &self.question {
            v["question"] = json!(clip(q, 60));
        }
        v
    }
}

pub(crate) fn clip(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > max {
        line.chars().take(max - 1).chain(['…']).collect()
    } else {
        line
    }
}

/// 项目里等 Agent 看的回复，每个任务取最近一条。搁置着的、归别的电脑的、别的在线会话正领着的不算：不归这个会话接。
pub(crate) fn heard(
    tx: &rusqlite::Connection,
    project: &str,
    keys: &ProjectKeys,
    lineage: &[String],
) -> Result<Vec<Heard>, DomainError> {
    tx.prepare_cached(&format!(
        "SELECT w.local_no, w.title, r.question, r.reply, {READY_SQL}, MAX(r.at)
         FROM work_item_replies r JOIN work_items w ON w.project_id = r.project_id AND w.id = r.work_item_id
         WHERE r.project_id = ?1 AND {UNSEEN_SQL} AND w.status NOT IN ('DONE', 'CANCELLED') AND NOT {SHELVED_SQL}
           AND NOT {ELSEWHERE_SQL}
           AND NOT EXISTS (SELECT 1 FROM agent_sessions s WHERE s.project_id = w.project_id
                             AND s.id = w.claimed_by_session_id AND s.connection_state = 'ONLINE' AND s.origin_site IS NULL
                             AND s.id NOT IN (SELECT value FROM json_each(?2)))
         GROUP BY w.id ORDER BY MAX(r.at) DESC LIMIT 3"
    ))
    .map_err(db)?
    .query_map(params![project, json!(lineage).to_string()], |r| {
        Ok(Heard {
            key: keys.task(r.get(0)?),
            title: r.get(1)?,
            question: r.get(2)?,
            reply: r.get(3)?,
            startable: r.get(4)?,
        })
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
        let fp = json!({ "task_key": req.task_key.trim(), "reply": js_trim(&req.text), "question": req.question });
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
