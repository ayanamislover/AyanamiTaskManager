//! 交给哪台电脑做（ADR-021 第 3 节）：`assign` 写 `work_items.assigned_site`，随状态组同步到另一台。
//!
//! - 没开工的只写归属；做到一半的同一个事务里放掉领取，状态与等待、阻塞的原因一字不改。
//! - `note` 连同当下的代码状态写成一条进度：进度本来就同步，对方不用另学一种交接。
//! - 没结束的子任务一起走，别的会话正领着的除外。

use super::Target;
use super::closeout::holder_online;
use super::core::{SessionEffect, Task, Work, db};
use super::patch::{check_note, claim_not_owned, lineage_holds, op_note};
use crate::fp::JsValue;
use crate::sites::{self, Sites};
use crate::write::{Family, FpInput, Service, Written};
use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::keys::KeyClass;
use atm_domain::ownership::{ClaimNotOwned, Requester};
use atm_domain::principal::Principal;
use atm_domain::text::js_trim;
use atm_domain::work::{Status, WorkState};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

pub const ASSIGN_OPERATION: &str = "work.assign";
/// 交接说明最长多少字：`note` 的 500 加上代码状态那一行。brief 在这个长度内整条给出。
pub(crate) const HANDOFF_CHARS: usize = 700;
/// 分支名写进说明时最长多少字。
const BRANCH_CHARS: usize = 100;

/// 交出那一刻现查的代码状态。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitFacts {
    pub branch: Option<String>,
    pub head: Option<String>,
    /// 没提交的改动有几处。
    pub uncommitted: usize,
    /// 有没有提交还没推到任何远端；查不到是 `None`。
    pub unpushed: Option<bool>,
}

impl GitFacts {
    fn missing(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.uncommitted > 0 {
            out.push(format!("{} 处改动没提交", self.uncommitted));
        }
        if self.unpushed == Some(true) {
            out.push("有提交没推送".to_owned());
        }
        out
    }

    /// 交接说明里的一行。
    fn line(&self) -> String {
        let at = self.head.as_deref().map_or("还没有提交".to_owned(), |h| {
            h.chars().take(8).collect()
        });
        let place = match &self.branch {
            Some(b) => format!("分支 {} @ {at}", super::reply::clip(b, BRANCH_CHARS)),
            None => at,
        };
        let missing = self.missing();
        let state = match (missing.is_empty(), self.unpushed) {
            (false, _) => format!("，{}", missing.join("，")),
            (true, Some(_)) => "，都已提交并推送".to_owned(),
            (true, None) => String::new(),
        };
        format!("代码：{place}{state}")
    }

    /// 回执里的提醒：另一台拿不到的部分。
    fn warning(&self) -> Option<String> {
        let missing = self.missing();
        (!missing.is_empty()).then(|| {
            format!(
                "{}，另一台拿不到：提交并推送后再发一次这个 assign，交接说明会跟着更新",
                missing.join("、")
            )
        })
    }
}

#[derive(Clone, Debug)]
pub struct AssignRequest {
    pub task_key: String,
    /// 电脑名、`S1`、`here`；空串是不指定。
    pub to: String,
    pub note: Option<String>,
    pub git: Option<GitFacts>,
}

/// 领着它的会话在哪台电脑上；没有领取是 `None`。
fn holder_site(w: &Work<'_>, task: &Task, me: u16) -> Result<Option<u16>, DomainError> {
    let Some(session) = &task.claimed_by else {
        return Ok(None);
    };
    let origin: Option<Option<u16>> = w
        .tx
        .prepare_cached("SELECT origin_site FROM agent_sessions WHERE project_id = ?1 AND id = ?2")
        .map_err(db)?
        .query_row([&w.project, session], |r| r.get(0))
        .optional()
        .map_err(db)?;
    Ok(Some(origin.flatten().unwrap_or(me)))
}

/// 交过去之后，领取要不要放掉：领着它的会话不在要去的那台上。
fn moves_away(holder: Option<u16>, to: Option<u16>) -> bool {
    matches!((holder, to), (Some(h), Some(t)) if h != t)
}

/// 别的会话正领着、不能从它手里拿走：租约没过期，或会话还在这台电脑上在线。
fn busy(w: &Work<'_>, task: &Task, holder: Option<u16>) -> Result<bool, DomainError> {
    Ok(holder.is_some()
        && !lineage_holds(w, task)
        && (!task.claim().is_stale(w.now) || holder_online(w, task)?))
}

/// Agent 只能交自己领着的、或没人在做的。
fn check_holder(
    w: &Work<'_>,
    sites: &Sites,
    task: &Task,
    key: &str,
    to: Option<u16>,
) -> Result<(), DomainError> {
    let holder = holder_site(w, task, sites.me)?;
    if !matches!(w.requester(&task.claim()), Requester::Agent { .. }) || !busy(w, task, holder)? {
        return Ok(());
    }
    let claim = task.claim();
    match holder {
        // 只改归属、不动那台的领取：放行。
        Some(site) if site != sites.me && !moves_away(holder, to) => Ok(()),
        Some(site) if site != sites.me => {
            let until = claim.lease_until.map(|t| t.to_string());
            let clock: Option<String> =
                w.tx.query_row("SELECT strftime('%H:%M', ?1, 'localtime')", [&until], |r| {
                    r.get(0)
                })
                .map_err(db)?;
            let name = sites.name(site);
            let wait = claim
                .lease_until
                .map_or(0, |t| (t.millis() - w.now.millis()).max(0));
            Err(DomainError::new(
                ErrorCode::TASK_ALREADY_CLAIMED,
                format!(
                    "{key} 还由 {name} 上的会话领着{}。{name} 开着就在那台交过来；已经关了就等领取过期再发一次",
                    clock.map_or_else(String::new, |c| format!("，到 {c} 过期")),
                ),
            )
            .detail("task_key", key)
            .detail("claimed_by_session_id", task.claimed_by.clone())
            .detail("claim_lease_until", until)
            .detail("site", site)
            .detail("siteName", name)
            .detail("retry_after_ms", wait)
            .reason("REMOTE_CLAIM")
            .detail("reason", "REMOTE_CLAIM"))
        }
        _ => Err(claim_not_owned(
            key,
            ClaimNotOwned {
                holder_session: task.claimed_by.clone().unwrap_or_default(),
                holder_agent: task.assignee.clone(),
                lease_until: claim.lease_until,
            },
        )),
    }
}

/// 归别的电脑的任务，Agent 不能在这台开工（自动补的 start 也算）。自己领着的除外。
pub(super) fn check_here(w: &Work<'_>, task: &Task, key: &str) -> Result<(), DomainError> {
    if !matches!(
        w.requester(&task.claim()),
        Requester::Agent {
            holder_in_lineage: false,
            ..
        }
    ) {
        return Ok(());
    }
    let Some(name) = sites::elsewhere(w.tx, &w.project, &task.id).map_err(db)? else {
        return Ok(());
    };
    Err(super::core::with_next(
        DomainError::new(
            ErrorCode::TASK_ALREADY_CLAIMED,
            format!("{key} 交给了 {name}：要在这台电脑上做，先 assign_to:\"here\" 拿过来再开工"),
        )
        .detail("task_key", key)
        .detail("siteName", name)
        .reason("ASSIGNED")
        .detail("reason", "ASSIGNED"),
        json!({ "operation": "assign", "task_key": key, "assign_to": "here" }),
    ))
}

/// 下面没结束的子任务，逐层；不穿过已经结束的。
fn open_children(w: &Work<'_>, id: &str) -> Result<Vec<String>, DomainError> {
    w.tx.prepare_cached(
        "WITH RECURSIVE line(id) AS (
           SELECT id FROM work_items WHERE project_id = ?1 AND parent_id = ?2 AND status NOT IN ('DONE', 'CANCELLED')
           UNION
           SELECT c.id FROM line JOIN work_items c ON c.project_id = ?1 AND c.parent_id = line.id
           WHERE c.status NOT IN ('DONE', 'CANCELLED')
         )
         SELECT w.id FROM line JOIN work_items w ON w.project_id = ?1 AND w.id = line.id ORDER BY w.local_no",
    )
    .map_err(db)?
    .query_map([w.project.as_str(), id], |r| r.get(0))
    .map_err(db)?
    .collect::<rusqlite::Result<_>>()
    .map_err(db)
}

fn run(w: &mut Work<'_>, req: &AssignRequest) -> Result<Value, DomainError> {
    let sites = Sites::load(w.tx).map_err(db)?.ok_or_else(sites::sync_off)?;
    let to = sites.resolve(&req.to)?;
    let task = w.load_by_key(&req.task_key)?;
    let key = w.task_key(&task);
    if task.status().is_terminal() {
        return Err(DomainError::new(
            ErrorCode::INVALID_TRANSITION,
            format!("{key} 已经结束，不用再交给哪台电脑"),
        )
        .detail("task_key", key)
        .detail("current_status", task.status().as_str()));
    }
    check_holder(w, &sites, &task, &key, to)?;

    let name = to.map(|s| sites.name(s));
    let started = !matches!(
        task.status(),
        Status::Backlog | Status::Ready | Status::Claimed
    );
    let away = to.is_some_and(|s| s != sites.me);
    let own = req
        .note
        .as_deref()
        .map(js_trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned);
    let git = req.git.as_ref().filter(|_| away && started);
    let note = if away && started {
        let head =
            own.unwrap_or_else(|| format!("交给 {} 接着做", name.as_deref().unwrap_or_default()));
        Some(match git {
            Some(g) => format!("{head}\n{}", g.line()),
            None => head,
        })
    } else {
        own
    };
    op_note(w, &task, &key, note.as_deref())?;

    let mut line = vec![task.id.clone()];
    for id in open_children(w, &task.id)? {
        let child = w.load(&id)?;
        let holder = holder_site(w, &child, sites.me)?;
        if !busy(w, &child, holder)? {
            line.push(id);
        }
    }
    for id in &line {
        let mut t = w.load(id)?;
        if moves_away(holder_site(w, &t, sites.me)?, to) {
            if t.status() == Status::Claimed {
                t.state = WorkState::from_status(Status::Ready);
                t.assignee = None;
            }
            t.drop_claim();
            w.session_effect(id, SessionEffect::Idle)?;
        }
        t.version += 1;
        w.save(&t)?;
        w.tx.execute(
            "UPDATE work_items SET assigned_site = ?3 WHERE project_id = ?1 AND id = ?2",
            params![w.project, id, to],
        )
        .map_err(db)?;
        // 只放领取不算「动了」（迁移 0009），这里明确拿回来。
        w.tx.execute(
            "DELETE FROM work_item_shelf WHERE project_id = ?1 AND work_item_id = ?2",
            [&w.project, id],
        )
        .map_err(db)?;
    }
    w.emit(
        "work.assigned",
        "WORK_ITEM",
        &task.id,
        &json!({
            "key": key,
            "title": task.title,
            "toSite": to,
            "toName": name,
            "count": line.len(),
            "note": note,
        }),
    )?;
    w.finish()?;
    atm_store::sync::settle(w.tx).map_err(db)?;
    let mut assigned = json!({
        "to": name,
        "here": to == Some(sites.me),
        "count": line.len(),
    });
    if let Some(warning) = git.and_then(GitFacts::warning) {
        assigned["warning"] = json!(warning);
    }
    Ok(json!({
        "items": [crate::ui::hydrated(w.tx, &w.project, &w.keys, &task.id)?],
        "assigned": assigned,
        "sequence": w.sequence,
    }))
}

impl Service {
    /// 交给哪台电脑。提交后立即叫醒同步，不等下一轮：交完就可能关机。
    pub fn assign_work_item(
        &self,
        principal: &Principal,
        target: &Target,
        req: AssignRequest,
    ) -> Result<Written, DomainError> {
        check_note(req.note.as_deref())?;
        // 代码状态是现场信息，不进指纹：重发同一个请求就是重放。
        let fp = json!({ "task_key": req.task_key.trim(), "assign_to": js_trim(&req.to), "note": req.note });
        let fingerprint: FpInput = Box::new(move |_, family, _| {
            matches!(family, Family::CanonV2).then(|| JsValue::from_json(&fp))
        });
        let written = self.write(
            principal,
            target.request(Capability::WorkPatch, ASSIGN_OPERATION, fingerprint),
            move |tx, ctx| run(&mut Work::open(tx, ctx)?, &req),
        )?;
        self.sync_soon();
        Ok(written)
    }

    /// 交出去之前在哪个目录查代码状态：调用方自己的会话；用户从窗口里交时，是领着它的、或最后写过进度的会话。
    /// 只认这台电脑的会话。
    pub fn assign_cwd(
        &self,
        principal: &Principal,
        project_id: &str,
        task_key: &str,
        session: Option<&str>,
    ) -> Result<Option<String>, DomainError> {
        capability::require(principal, Capability::WorkPatch)?;
        self.store()
            .read(|tx| -> Result<Option<String>, DomainError> {
                let session: Option<String> = match session {
                    Some(s) => Some(s.to_owned()),
                    None => {
                        let keys = crate::keyring::load(tx, project_id)?;
                        let Some(no) = crate::keyring::resolve(
                            tx,
                            &keys,
                            project_id,
                            KeyClass::Task,
                            task_key,
                            crate::keyring::Intent::Read,
                        )?
                        else {
                            return Ok(None);
                        };
                        tx.query_row(
                            "SELECT COALESCE(w.claimed_by_session_id,
                               (SELECT u.session_id FROM progress_updates u WHERE u.project_id = w.project_id
                                  AND u.work_item_id = w.id AND u.session_id IS NOT NULL
                                ORDER BY u.created_at DESC, u.id DESC LIMIT 1))
                             FROM work_items w WHERE w.project_id = ?1 AND w.local_no = ?2",
                            params![project_id, no],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(db)?
                        .flatten()
                    }
                };
                let Some(session) = session else {
                    return Ok(None);
                };
                tx.query_row(
                    "SELECT cwd FROM agent_sessions WHERE project_id = ?1 AND id = ?2 AND origin_site IS NULL",
                    [project_id, &session],
                    |r| r.get(0),
                )
                .optional()
                .map(Option::flatten)
                .map_err(db)
            })
            .map_err(crate::project::dom_read_error)
    }
}
