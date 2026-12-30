//! 父任务收口（ATM-T-1335）：最后一个子任务结束时，父任务当场有个去向，不靠 Agent 记得回来关。
//!
//! 起因：没结束的父任务里三分之一子任务早已全部结束，绝大多数在最后一个子任务关掉之后再没人碰过。
//!
//! - 没人领、没写验收条件、完成门也过得去：同一事务里跟着完成，并逐级向上。
//! - 写了验收条件、还有检查项、留着交接、用户刚回了话还没人看，或正由本会话领着：不替它判断，
//!   回执里说「就差这个了」，没看过的回复一并交过去。
//! - 别人领着（包括用户自己开的工）、受阻、在等人、前置没好：不动。
//!
//! 只有取消或只有复核的子任务不算「做完了」：那说明不了父任务的活干没干。
//! 自动关掉的父任务又有了没结束的子任务，就自动重新打开；人或 Agent 自己关的不动。

use super::core::{Task, Work, db};
use super::patch::{commit, complete_write, gate_input, lineage_holds};
use super::reply;
use crate::session::DEFAULT_NEXT;
use crate::write::internal;
use atm_domain::error::DomainError;
use atm_domain::gate::{self, GateReason};
use atm_domain::work::{Operation, Status, WorkState, resolve};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

/// 回执里最多带几条验收条件，每条最多多少字：够判断能不能关，全文在任务里。
const ACCEPTANCE_SHOWN: usize = 5;
const ACCEPTANCE_CHARS: usize = 160;

#[derive(Default)]
pub(crate) struct Closeout {
    closed: Vec<Value>,
    ready: Vec<Value>,
    ready_ids: Vec<String>,
}

impl Closeout {
    /// 写进服务结果；没有就不出现。`written` 是本次写过的任务：它们上面用户还没人看过的回复一起带走。
    /// `takes_over`：写的人接着就要处理待核对的父任务，父任务上的也交给它；评审提交不算。在 `finish` 之后调用。
    pub fn attach(
        mut self,
        w: &Work<'_>,
        written: &[String],
        takes_over: bool,
        result: &mut Value,
    ) -> Result<(), DomainError> {
        for (view, id) in self.ready.iter_mut().zip(&self.ready_ids) {
            // 上面还挂着别人过期的领取时，完成要带版本；版本要等末尾的重算之后才准。
            let task = w.load(id)?;
            if task.claimed_by.is_some() && !lineage_holds(w, &task) {
                view["version"] = json!(task.version);
            }
        }
        let mut ids = written.to_vec();
        if takes_over {
            ids.extend(self.ready_ids);
        }
        if !self.closed.is_empty() {
            result["parentsClosed"] = Value::Array(self.closed);
        }
        if !self.ready.is_empty() {
            result["parentsReady"] = Value::Array(self.ready);
        }
        reply::attach(w, &ids, result)
    }
}

enum Standing {
    Close,
    Ready,
    Leave,
}

/// 这些父任务的子任务刚有结束的：该关的关，该提醒的记下来。在整批写完之后、`finish` 之前调用。
pub(crate) fn settle(
    w: &mut Work<'_>,
    parents: impl IntoIterator<Item = String>,
) -> Result<Closeout, DomainError> {
    let mut out = Closeout::default();
    for parent in parents {
        let mut cursor = Some(parent);
        while let Some(id) = cursor.take() {
            let mut task = w.load(&id)?;
            if task.status().is_terminal() || !children_finished(w, &id)? {
                break;
            }
            let key = w.task_key(&task);
            match standing(w, &task)? {
                Standing::Leave => {}
                Standing::Ready => {
                    if !out.ready_ids.contains(&id) {
                        out.ready.push(ready_view(w, &task, &key)?);
                        out.ready_ids.push(id);
                    }
                }
                Standing::Close => {
                    let before = task.clone();
                    let target = resolve(Operation::Complete, in_progress(), false)
                        .map_err(|_| internal("IN_PROGRESS cannot complete"))?;
                    complete_write(
                        w,
                        &mut task,
                        target,
                        &key,
                        Operation::Complete,
                        &before,
                        json!({ "autoClosed": true }),
                    )?;
                    out.closed
                        .push(json!({ "taskKey": key, "title": task.title }));
                    if let Some(up) = &task.parent_id {
                        w.recompute_from(up);
                    }
                    cursor = task.parent_id;
                }
            }
        }
    }
    Ok(out)
}

/// 任务下面有了没结束的子任务：它若是自动关掉的，重新打开，逐级向上。
pub(crate) fn reopen(w: &mut Work<'_>, parent: Option<String>) -> Result<(), DomainError> {
    let mut cursor = parent;
    while let Some(id) = cursor.take() {
        let mut task = w.load(&id)?;
        if task.status() != Status::Done || !auto_closed(w, &id)? {
            break;
        }
        let key = w.task_key(&task);
        let before = task.clone();
        task.state = resolve(Operation::Reopen, task.state, false)
            .map_err(|_| internal("DONE cannot reopen"))?;
        task.completed_at = None;
        task.reported_progress = None;
        w.recompute_from(&id);
        commit(
            w,
            &mut task,
            &key,
            "work.reopened",
            Operation::Reopen,
            &before,
            json!({ "fromStatus": Status::Done.as_str(), "autoReopened": true }),
            false,
        )?;
        cursor = task.parent_id;
    }
    Ok(())
}

/// 最近一次完成是不是上面自动关的。
pub(crate) fn auto_closed(w: &Work<'_>, id: &str) -> Result<bool, DomainError> {
    w.tx.prepare_cached(
        "SELECT COALESCE(json_extract(payload_json, '$.autoClosed'), 0) FROM events
         WHERE project_id = ?1 AND aggregate_id = ?2 AND type = 'work.completed' ORDER BY seq DESC LIMIT 1",
    )
    .map_err(db)?
    .query_row([w.project.as_str(), id], |r| r.get::<_, i64>(0))
    .optional()
    .map(|v| v == Some(1))
    .map_err(db)
}

fn in_progress() -> WorkState {
    WorkState::from_status(Status::InProgress)
}

/// 没有开着的子任务，并且至少有一个真的做完了（复核不算）。
fn children_finished(w: &Work<'_>, id: &str) -> Result<bool, DomainError> {
    w.tx.prepare_cached(
        "SELECT COALESCE(SUM(status NOT IN ('DONE','CANCELLED')), 0) = 0
            AND COALESCE(SUM(status = 'DONE' AND type <> 'REVIEW'), 0) > 0
         FROM work_items WHERE project_id = ?1 AND parent_id = ?2",
    )
    .map_err(db)?
    .query_row([w.project.as_str(), id], |r| r.get(0))
    .map_err(db)
}

fn standing(w: &Work<'_>, task: &Task) -> Result<Standing, DomainError> {
    if matches!(
        task.status(),
        Status::Blocked | Status::WaitingAgent | Status::WaitingUser
    ) {
        return Ok(Standing::Leave);
    }
    let mine = lineage_holds(w, task);
    if !mine && !unowned(w, task)? {
        return Ok(Standing::Leave);
    }
    let mut input = gate_input(w, task)?;
    // 父任务常常从没单独开过工，不拿这个拦它；`VERIFYING` 保留（已经送验的不再要求送验）。
    if input.state.status() != Status::Verifying {
        input.state = in_progress();
    }
    let gate = gate::evaluate(&input);
    if gate.reasons.iter().any(|r| {
        matches!(
            r,
            GateReason::BlockerActive { .. } | GateReason::DependencyIncomplete { .. }
        )
    }) {
        return Ok(Standing::Leave);
    }
    // 已经送验的是在等人看，不替人点头；有交接或没人看过的回复，说明它自己还有话没接上。
    let judged = !task.acceptance.is_empty()
        || task.status() == Status::Verifying
        || handed_over(w, task)?.is_some()
        || reply::pending(w, &task.id)?;
    Ok(if !mine && !judged && gate.passed() {
        Standing::Close
    } else {
        Standing::Ready
    })
}

/// 没人领，或领取已过期、领它的会话也已经不在了。用户自己开的工没有会话，看负责人。
fn unowned(w: &Work<'_>, task: &Task) -> Result<bool, DomainError> {
    if task.claimed_by.is_none() {
        return Ok(task.assignee.as_deref() != Some("USER")
            || !matches!(task.status(), Status::Claimed | Status::InProgress));
    }
    Ok(task.claim().is_stale(w.now) && !holder_online(w, task)?)
}

/// 领着它的会话还在线。别的电脑的会话在这台上只有占位的 ONLINE，看不出在不在，不算（ADR-021）。
pub(crate) fn holder_online(w: &Work<'_>, task: &Task) -> Result<bool, DomainError> {
    w.tx.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM agent_sessions WHERE project_id = ?1 AND id = ?2 AND connection_state = 'ONLINE'
           AND origin_site IS NULL)",
    )
    .map_err(db)?
    .query_row(params![w.project, task.claimed_by], |r| r.get(0))
    .map_err(db)
}

/// 上一个会话收工时写给这个任务的下一步，最近的一条。之后有人重新开过工的不算：已经接上了。
fn handed_over(w: &Work<'_>, task: &Task) -> Result<Option<String>, DomainError> {
    w.tx.prepare_cached(
        "SELECT next_action FROM handoffs WHERE project_id = ?1 AND work_item_id = ?2 AND created_at >= ?3
         ORDER BY checkpoint_sequence DESC, created_at DESC, id DESC LIMIT 1",
    )
    .map_err(db)?
    .query_row(
        params![w.project, task.id, task.last_started_at.as_deref().unwrap_or("")],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map(|v| v.filter(|s| !s.trim().is_empty() && s != DEFAULT_NEXT))
    .map_err(db)
}

fn clip(text: &str) -> String {
    if text.chars().count() > ACCEPTANCE_CHARS {
        text.chars()
            .take(ACCEPTANCE_CHARS - 1)
            .chain(['…'])
            .collect()
    } else {
        text.to_owned()
    }
}

fn ready_view(w: &Work<'_>, task: &Task, key: &str) -> Result<Value, DomainError> {
    let acceptance: Vec<String> = task
        .acceptance
        .iter()
        .take(ACCEPTANCE_SHOWN)
        .map(|a| clip(a))
        .collect();
    let mut view = json!({
        "taskKey": key,
        "title": task.title,
        "acceptance": acceptance,
        "acceptanceTotal": task.acceptance.len(),
    });
    if let Some(next) = handed_over(w, task)? {
        view["handoffNext"] = json!(clip(&next));
    }
    // 用户刚回了话：先照着做，不附「照发就能关」的下一步。
    if reply::pending(w, &task.id)? {
        view["replied"] = json!(true);
    }
    Ok(view)
}
