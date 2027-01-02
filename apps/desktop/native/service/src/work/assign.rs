//! 交给哪台电脑做（ADR-021 第 3 节）：`assign` 写 `work_items.assigned_site`，随状态组同步到另一台。
//!
//! - 没开工的只写归属；做到一半的同一个事务里放掉领取，状态与等待、阻塞的原因一字不改。
//! - `note`（没写就沿用最近一条进度）连同当下的代码状态写成一条进度：进度本来就同步，对方不用另学一种交接。
//! - 那台拿不到的代码做成快照随任务过去（[`crate::carry`]）：事件的 `snapshot` 点它的名，说明里写清带了什么、没带什么。
//! - 没结束的子任务一起走，别的会话正领着的除外。

use super::Target;
use super::core::{SessionEffect, Task, Work, db};
use super::patch::{check_note, claim_not_owned, op_note};
use crate::carry::Carried;
use crate::sites::{self, Sites};
use crate::task_sql::taken;
use crate::write::{FpInput, Service, Written};
use atm_domain::capability::Capability;
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::ownership::{ClaimNotOwned, Requester};
use atm_domain::principal::{Principal, PrincipalKind};
use atm_domain::text::js_trim;
use atm_domain::work::{Status, WorkState};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub const ASSIGN_OPERATION: &str = "work.assign";
/// 交接说明最长多少字：`note` 的 500 加上代码状态那一行。brief 在这个长度内整条给出。
pub(crate) const HANDOFF_CHARS: usize = 800;
/// 其中代码状态以外的部分。
pub(crate) const NOTE_CHARS: usize = 500;
/// 分支名、没带上的文件写进说明时最长多少字。
const BRANCH_CHARS: usize = 100;
const LEFT_OUT_CHARS: usize = 100;

/// 交出那一刻现查的代码状态。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitFacts {
    pub branch: Option<String>,
    pub head: Option<String>,
    /// 没提交的改动有几处。
    pub uncommitted: usize,
    /// 有没有提交还没推到任何远端；查不到是 `None`。
    pub unpushed: Option<bool>,
    /// 那台拿不到的部分带过去了没有；没有这样的部分是 `None`。
    pub code: Option<Carried>,
    /// 看的是哪个目录。
    pub dir: Option<String>,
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

    /// 交接说明里的一行；再交一次时由 [`without_code`] 认出来换掉。
    fn line(&self) -> String {
        let mut said = Vec::new();
        // 两样都没有是没查成：说不了什么。
        if self.branch.is_some() || self.head.is_some() {
            let at = self.head.as_deref().map_or("还没有提交".to_owned(), |h| {
                h.chars().take(8).collect()
            });
            let mut place = match &self.branch {
                Some(b) => format!("分支 {} @ {at}", super::reply::clip(b, BRANCH_CHARS)),
                None => format!("@ {at}"),
            };
            let missing = self.missing();
            if !missing.is_empty() {
                place += &format!("，{}", missing.join("，"));
            } else if self.code.is_none() && self.unpushed.is_some() {
                place += "，都已提交并推送";
            }
            said.push(place);
        }
        if let Some(code) = &self.code {
            if let Some(tip) = &code.tip {
                let tip: String = tip.chars().take(8).collect();
                said.push(format!("随任务带过去了（快照 {tip}）"));
            }
            if let Some((why, _)) = &code.failed {
                said.push(format!(
                    "没能带过去（{}）",
                    super::reply::clip(why, LEFT_OUT_CHARS)
                ));
            }
            if !code.left_out.is_empty() {
                let names = super::reply::clip(&code.left_out.join("、"), LEFT_OUT_CHARS);
                said.push(format!("没带：{names}"));
            }
        }
        format!("代码：{}", said.join("；"))
    }

    /// 有没提交、没推送的，而且没有随任务带走：说明里的那一行。
    pub(crate) fn only_here(&self) -> Option<String> {
        (!self.missing().is_empty()).then(|| self.line())
    }

    /// 回执里的提醒：另一台拿不到的部分。
    fn warning(&self) -> Option<String> {
        let code = self.code.clone().unwrap_or_default();
        if let Some((why, how)) = &code.failed {
            let what = match &self.missing()[..] {
                [] => "代码".to_owned(),
                missing => format!("{}，", missing.join("、")),
            };
            return Some(format!("{what}没能随任务带过去（{why}）：{how}"));
        }
        (!code.left_out.is_empty()).then(|| {
            format!(
                "没带过去：{}。那台要用就另外带过去",
                super::reply::clip(&code.left_out.join("、"), 1000)
            )
        })
    }

    /// 看的那个目录里都已提交并推送，没有要带的。
    fn clean_dir(&self) -> Option<&str> {
        let clean = self.missing().is_empty() && self.code.is_none() && self.unpushed.is_some();
        self.dir.as_deref().filter(|_| clean)
    }

    /// 回执里说代码带上了，看的是哪个目录：中途换过工作区的，看它就知道带的是不是手上这一份。上传完之前关机，那台就拿不到。
    fn carried(&self) -> Option<String> {
        if let Some(dir) = self.clean_dir() {
            return Some(format!("没有要带的：{dir} 里都已提交并推送"));
        }
        let dir = self.dir.as_deref()?;
        let missing = self.missing();
        let code = self.code.as_ref().filter(|c| c.tip.is_some())?;
        let what = match &missing[..] {
            [] => "代码".to_owned(),
            missing => missing.join("、"),
        };
        let stay = match self.uncommitted {
            0 => "",
            _ => "。原件还留在这个工作树里，不在这里接着做就 stash 起来",
        };
        Some(format!(
            "{what}随任务带过去（{} KB，来自 {dir}）：那台收到之前别关机{stay}",
            code.size.div_ceil(1024)
        ))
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

/// 去掉末尾那行旧的代码状态。
fn without_code(note: &str) -> &str {
    let (head, tail) = note.rsplit_once('\n').unwrap_or(("", note));
    if tail.starts_with("代码：没能带过去（") || (tail.starts_with("代码：") && tail.contains("@ "))
    {
        head
    } else {
        note
    }
}

/// 超长才截；没超长的原样，换行也留着。
pub(crate) fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        super::reply::clip(text, max)
    } else {
        text.to_owned()
    }
}

/// 这个任务最近说到哪了。用户刚回的话接在后面：回复另列在这台的 `replies` 里，那台看不到。
fn last_word(w: &Work<'_>, task: &Task) -> Result<Option<String>, DomainError> {
    let rows: Vec<(String, bool)> = w
        .tx
        .prepare_cached(
            "SELECT u.summary, EXISTS (SELECT 1 FROM work_item_replies r WHERE r.project_id = u.project_id
                                         AND r.work_item_id = u.work_item_id AND r.at = u.created_at)
             FROM progress_updates u WHERE u.project_id = ?1 AND u.work_item_id = ?2
             ORDER BY u.created_at DESC, u.id DESC LIMIT 2",
        )
        .map_err(db)?
        .query_map([&w.project, &task.id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    Ok(match rows.as_slice() {
        [(reply, true), (said, _)] => Some(format!(
            "{}\n用户回复：{}",
            shorten(without_code(said), NOTE_CHARS / 2 - 10),
            shorten(reply, NOTE_CHARS / 2),
        )),
        [(said, _), ..] => Some(shorten(said, HANDOFF_CHARS)),
        [] => None,
    })
}

/// 交接说明：这次写的；没写就沿用最近那句，一句套话只会盖住真正的进度。代码状态换成现查的。
fn compose(said: Option<&str>, git: Option<&GitFacts>) -> Option<String> {
    let Some(git) = git else {
        return said.map(str::to_owned);
    };
    Some(match said.map(without_code).filter(|t| !t.is_empty()) {
        Some(head) => format!("{}\n{}", shorten(head, NOTE_CHARS), git.line()),
        None => git.line(),
    })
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

/// 任务自己，和它下面别的会话没在做的子任务，任务自己在前，取消了的连同下面的不算；`.1`：这次跟着一起交出去的（没结束，也不在结束了的下面）。交出去（[`run`]）与
/// 看谁的目录（`carry::errand`）都问这里。`line` 是来交的会话的接续线，用户来交是空的。
pub(crate) fn family(
    c: &Connection,
    project: &str,
    task: &str,
    line: &[String],
    now: &str,
) -> rusqlite::Result<Vec<(String, bool)>> {
    c.prepare_cached(&format!(
        "WITH RECURSIVE down(id, goes) AS (
           VALUES (?2, 1)
           UNION
           SELECT w.id, down.goes AND w.status <> 'DONE'
             FROM down JOIN work_items w ON w.project_id = ?1 AND w.parent_id = down.id AND w.status <> 'CANCELLED'
         )
         SELECT w.id, down.goes FROM down JOIN work_items w ON w.project_id = ?1 AND w.id = down.id
          WHERE w.id = ?2 OR NOT {}
          ORDER BY w.id <> ?2, w.local_no",
        taken("?3", "?4")
    ))?
    .query_map(params![project, task, json!(line).to_string(), now], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?
    .collect()
}

/// 来交的 Agent 会话的接续线；用户不受领取约束，是空的。
fn own_line<'a>(w: &'a Work<'_>) -> &'a [String] {
    match w.actor().kind {
        PrincipalKind::Agent => &w.actor().lineage,
        _ => &[],
    }
}

/// 别的会话正领着，不能从它手里拿走。
pub(super) fn busy(w: &Work<'_>, task: &Task) -> Result<bool, DomainError> {
    let line = json!(own_line(w)).to_string();
    w.tx.prepare_cached(&format!(
        "SELECT {} FROM work_items w WHERE w.project_id = ?1 AND w.id = ?2",
        taken("?3", "?4")
    ))
    .map_err(db)?
    .query_row(params![w.project, task.id, line, w.now_iso], |r| r.get(0))
    .map_err(db)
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
    if !matches!(w.requester(&task.claim()), Requester::Agent { .. }) || !busy(w, task)? {
        return Ok(());
    }
    // 只改归属、不动那台的领取：放行。
    if holder != Some(sites.me) && !moves_away(holder, to) {
        return Ok(());
    }
    let held = ClaimNotOwned {
        holder_session: task.claimed_by.clone().unwrap_or_default(),
        holder_agent: task.assignee.clone(),
        lease_until: task.claim().lease_until,
    };
    Err(claim_not_owned(w, task, key, held))
}

/// 要交走的任务里，有没有派给 Claude、这台电脑上的会话正在做的：交走只放掉领取，不会停掉它，那台再派一次就是两个会话
/// 一起改。它正在做的不只是派单点名的那个，还有它自己拆出来领着的子任务：领着的会话就是派单起的那个进程（会话与派单都记着
/// 进程号和出生时刻）；中间隔着 cmd.exe 时对不上进程，看是不是和点名的那个由同一个会话领着。来交的会话自己领着的不算，
/// 它说完就收工。
fn check_dispatched(w: &Work<'_>, going: &[String], name: &str) -> Result<(), DomainError> {
    let busy: Option<String> =
        w.tx.query_row(
            "SELECT w.id FROM work_items w
               JOIN dispatch_runs d ON d.state = 'running'
               LEFT JOIN work_items t ON t.project_id = w.project_id AND t.id = d.task_id
               LEFT JOIN agent_sessions s ON s.project_id = w.project_id AND s.id = w.claimed_by_session_id
              WHERE w.project_id = ?1 AND w.id IN (SELECT value FROM json_each(?2))
                AND COALESCE(w.claimed_by_session_id, '') NOT IN (SELECT value FROM json_each(?3))
                AND (w.id = d.task_id
                  OR w.claimed_by_session_id = t.claimed_by_session_id
                  OR s.client_identity || '@' LIKE
                     d.pid || substr(d.process_identity, instr(d.process_identity, ':')) || '@%')
              LIMIT 1",
            params![
                w.project,
                json!(going).to_string(),
                json!(own_line(w)).to_string()
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)?;
    let Some(id) = busy else {
        return Ok(());
    };
    let key = w.task_key(&w.load(&id)?);
    Err(DomainError::new(
        ErrorCode::TASK_ALREADY_CLAIMED,
        format!("Claude 正在这台电脑上做 {key}：先点「结束」停掉它，再交给 {name}"),
    )
    .detail("task_key", key)
    .reason("DISPATCH_RUNNING")
    .detail("reason", "DISPATCH_RUNNING"))
}

/// 下一步：拿到这台来。
fn take_it(key: &str) -> Value {
    json!({ "operation": "assign", "task_key": key, "assign_to": "here" })
}

/// 领着它的会话在别的电脑上时的报错：说清是哪台、到几点。不在、或没开同步是 `None`。
pub(super) fn held_remotely(
    w: &Work<'_>,
    task: &Task,
    key: &str,
) -> Result<Option<DomainError>, DomainError> {
    let Some(sites) = Sites::load(w.tx).map_err(db)? else {
        return Ok(None);
    };
    let Some(site) = holder_site(w, task, sites.me)?.filter(|s| *s != sites.me) else {
        return Ok(None);
    };
    let claim = task.claim();
    let until = claim.lease_until.map(|t| t.to_string());
    let name = sites.name(site);
    let live = !claim.is_stale(w.now);
    let message = if live {
        let clock: Option<String> =
            w.tx.query_row("SELECT strftime('%H:%M', ?1, 'localtime')", [&until], |r| {
                r.get(0)
            })
            .map_err(db)?;
        format!(
            "{key} 还由 {name} 上的会话领着{}。{name} 开着就在那台交过来；已经关了就等领取过期，再 assign_to:\"here\" 拿过来",
            clock.map_or_else(String::new, |c| format!("，到 {c} 过期")),
        )
    } else {
        format!("{key} 还挂着 {name} 上的会话的领取，已经过期：先 assign_to:\"here\" 拿过来再开工")
    };
    let mut e = DomainError::new(ErrorCode::TASK_ALREADY_CLAIMED, message)
        .detail("task_key", key)
        .detail("claimed_by_session_id", task.claimed_by.clone())
        .detail("claim_lease_until", until)
        .detail("site", site)
        .detail("siteName", name)
        .reason("REMOTE_CLAIM")
        .detail("reason", "REMOTE_CLAIM");
    if live {
        let wait = claim.lease_until.map_or(0, |t| t.millis() - w.now.millis());
        e = e.detail("retry_after_ms", wait);
    }
    Ok(Some(super::core::with_next(e, take_it(key))))
}

/// 归别的电脑的、那边的会话还领着的，Agent 不能在这台开工（自动补的 start 也算）。自己领着的除外；
/// 领取过期、又说明了要接管（`takeover`）的照旧放行。
pub(super) fn check_here(
    w: &Work<'_>,
    task: &Task,
    key: &str,
    takeover: bool,
) -> Result<(), DomainError> {
    if task.status().is_terminal()
        || !matches!(
            w.requester(&task.claim()),
            Requester::Agent {
                holder_in_lineage: false,
                ..
            }
        )
    {
        return Ok(());
    }
    if !(takeover && task.claim().is_stale(w.now))
        && let Some(e) = held_remotely(w, task, key)?
    {
        return Err(e);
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
        take_it(key),
    ))
}

fn run(w: &mut Work<'_>, req: &AssignRequest) -> Result<Value, DomainError> {
    let sites = Sites::load(w.tx).map_err(db)?.ok_or_else(sites::sync_off)?;
    let to = sites.resolve(&req.to)?;
    let away = to.is_some_and(|s| s != sites.me);
    if away && sites::local_only(w.tx, &w.project).map_err(db)? {
        return Err(DomainError::new(
            ErrorCode::INVALID_ARGUMENT,
            "这个项目只留在这台电脑上、没有参加同步，另一台看不到它，交不过去",
        )
        .detail("field", "assign_to")
        .reason("PROJECT_LOCAL_ONLY")
        .detail("reason", "PROJECT_LOCAL_ONLY"));
    }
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
    let family = family(w.tx, &w.project, &task.id, own_line(w), &w.now_iso).map_err(db)?;
    let line: Vec<String> = (family.into_iter().filter(|(_, goes)| *goes))
        .map(|(id, _)| id)
        .collect();
    if away {
        check_dispatched(w, &line, name.as_deref().unwrap_or_default())?;
    }
    let started = !matches!(
        task.status(),
        Status::Backlog | Status::Ready | Status::Claimed
    );
    let own = req.note.as_deref().map(js_trim).filter(|n| !n.is_empty());
    // 没开工的只在有代码要说时才写：那台可能连仓库都还没有。
    let git = req
        .git
        .as_ref()
        .filter(|g| away && (started || g.code.is_some()));
    let last = if away { last_word(w, &task)? } else { None };
    let note = compose(own.or(last.as_deref()), git);
    // 沿用的那句本来就在进度里：没有新的话、代码也没变，就不再写一条。
    if (own.is_some() || git.is_some()) && note != last {
        op_note(w, &task, &key, note.as_deref())?;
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
        atm_store::sync::touch(w.tx, &w.project, "shf", &json!(id)).map_err(db)?;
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
            "snapshot": git.and_then(|g| g.code.as_ref()?.tip.as_ref()),
        }),
    )?;
    w.finish()?;
    atm_store::sync::settle(w.tx).map_err(db)?;
    let mut assigned = json!({
        "to": name,
        "here": to == Some(sites.me),
        "count": line.len(),
    });
    if let Some(code) = git.and_then(GitFacts::carried) {
        assigned["code"] = json!(code);
    }
    // 界面不念上面那句，只要知道是哪一种。
    if let Some(dir) = git.and_then(GitFacts::clean_dir) {
        assigned["clean_dir"] = json!(dir);
    }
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
        let fingerprint: FpInput = Box::new(move |_| fp);
        let written = self.write(
            principal,
            target.request(Capability::WorkPatch, ASSIGN_OPERATION, fingerprint),
            move |tx, ctx| run(&mut Work::open(tx, ctx)?, &req),
        )?;
        self.sync_soon();
        Ok(written)
    }
}
