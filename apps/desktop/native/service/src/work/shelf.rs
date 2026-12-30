//! 搁置（ATM-T-1336）：先放一边的任务不进「等你处理」、brief 的 next / stale 和各处计数，原来的状态一字不改。
//!
//! - 搁置一个任务，连同它下面没结束的一起；有在线会话正领着的子任务除外。
//! - 一动就回来：解除搁置由触发器做（迁移 0009），改状态、记进展、同步过来的改动都算，这里不用管。
//! - 可以定一个日子（ATM-T-1348）：到那天零点（本机时区）自己回来，排在 brief 的最前面，并发一条通知。
//! - 整条线 [`AUTO_SHELVE_DAYS`] 天没动过的自动搁置，还在推进的计划里没轮到的不算；用户拿回来的，再过一整个期限没动才会再次搁置。

use super::Target;
use super::core::{SessionEffect, Work, db, event_error, invalid_argument};
use super::patch::{check_date, check_note, claim_not_owned, lineage_holds, op_note};
use crate::fp::JsValue;
use crate::write::{Family, FpInput, Service, Written, read_error, write_error};
use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::ownership;
use atm_domain::principal::Principal;
use atm_domain::work::{Status, WorkState};
use atm_store::events::{self as store_events, NewEvent};
use rusqlite::{Transaction, params};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const SHELVE_OPERATION: &str = "work.shelve";
/// 整条线这么多天没动过就自动搁置。
pub const AUTO_SHELVE_DAYS: i64 = 30;
/// 到日子回来的那条事件里最多写几个任务。
const DUE_SHOWN: usize = 3;

/// 任务 `w` 正搁置着。
pub(crate) const SHELVED_SQL: &str = "EXISTS (SELECT 1 FROM work_item_shelf sh
    WHERE sh.project_id = w.project_id AND sh.work_item_id = w.id AND sh.state = 'SHELVED')";

/// 任务 `w` 到日子自己回来了，之后还没人动过。
pub(crate) const BACK_SQL: &str = "EXISTS (SELECT 1 FROM work_item_shelf sh
    WHERE sh.project_id = w.project_id AND sh.work_item_id = w.id AND sh.state = 'KEPT' AND sh.until IS NOT NULL)";

/// 到日子了的。`?1` 是现在；日子按本机时区算。最后一列：上面那层没有跟着一起回来（通知只说这样的）。
const DUE_SQL: &str = "
    WITH due(project_id, id) AS (
      SELECT sh.project_id, sh.work_item_id FROM work_item_shelf sh
      JOIN projects p ON p.id = sh.project_id AND p.lifecycle = 'ACTIVE'
      JOIN work_items t ON t.project_id = sh.project_id AND t.id = sh.work_item_id
      WHERE sh.state = 'SHELVED' AND sh.until <= date(?1, 'localtime') AND t.status NOT IN ('DONE', 'CANCELLED')
    )
    SELECT w.project_id, w.id, w.local_no, w.title,
           NOT EXISTS (SELECT 1 FROM due u WHERE u.project_id = w.project_id AND u.id = w.parent_id)
    FROM due JOIN work_items w ON w.project_id = due.project_id AND w.id = due.id
    ORDER BY w.project_id, w.local_no";

/// 该自动搁置的：活动项目里没结束、期限内没动过，它下面也没有还在动的（`alive` 沿父链向上）。
/// 「在动」：改过、记过进展、有在线会话领着，或用户刚拿回来。`?1` 是期限的起点。
/// 上面还在推进、自己没开过工的不算闲置，只是没轮到（`queued`）：收走了，这条线的下一步就没人看得到。
const IDLE_SQL: &str = "
    WITH RECURSIVE alive(project_id, id) AS (
      SELECT w.project_id, w.id FROM work_items w JOIN projects p ON p.id = w.project_id AND p.lifecycle = 'ACTIVE'
      WHERE w.status NOT IN ('DONE', 'CANCELLED')
        AND (w.updated_at >= ?1
             OR EXISTS (SELECT 1 FROM progress_updates u WHERE u.project_id = w.project_id AND u.work_item_id = w.id
                          AND u.created_at >= ?1)
             OR EXISTS (SELECT 1 FROM agent_sessions s WHERE s.project_id = w.project_id
                          AND s.id = w.claimed_by_session_id AND s.connection_state = 'ONLINE' AND s.origin_site IS NULL)
             OR EXISTS (SELECT 1 FROM work_item_shelf k WHERE k.project_id = w.project_id AND k.work_item_id = w.id
                          AND k.state = 'KEPT' AND k.at >= ?1))
      UNION
      SELECT w.project_id, w.parent_id FROM alive a
      JOIN work_items w ON w.project_id = a.project_id AND w.id = a.id WHERE w.parent_id IS NOT NULL
    ),
    queued(project_id, id) AS (
      SELECT project_id, id FROM alive
      UNION
      SELECT c.project_id, c.id FROM queued q
      JOIN work_items c ON c.project_id = q.project_id AND c.parent_id = q.id WHERE c.status IN ('BACKLOG', 'READY')
    )
    SELECT w.project_id, w.id FROM work_items w JOIN projects p ON p.id = w.project_id AND p.lifecycle = 'ACTIVE'
    WHERE w.status NOT IN ('DONE', 'CANCELLED') AND w.updated_at < ?1
      AND NOT EXISTS (SELECT 1 FROM work_item_shelf sh WHERE sh.project_id = w.project_id AND sh.work_item_id = w.id
                        AND sh.state = 'SHELVED')
      AND NOT EXISTS (SELECT 1 FROM queued a WHERE a.project_id = w.project_id AND a.id = w.id)
    ORDER BY w.project_id, w.id";

#[derive(Clone, Debug)]
pub struct ShelveRequest {
    pub task_key: String,
    /// false 是拿回来。
    pub shelve: bool,
    /// 搁到哪天（`YYYY-MM-DD`，本机时区），到日子自己回来；只用于搁置。
    pub until: Option<String>,
    pub note: Option<String>,
}

pub(super) fn run(w: &mut Work<'_>, req: &ShelveRequest) -> Result<Value, DomainError> {
    let mut task = w.load_by_key(&req.task_key)?;
    let key = w.task_key(&task);
    if task.status().is_terminal() {
        return Err(DomainError::new(
            ErrorCode::INVALID_TRANSITION,
            format!("{key} 已经结束，不用搁置"),
        )
        .detail("task_key", key)
        .detail("current_status", task.status().as_str()));
    }
    if let Some(until) = req.until.as_deref() {
        check_until(w, until)?;
    }
    let claim = task.claim();
    ownership::may_modify(claim, w.requester(&claim), w.now)
        .map_err(|e| claim_not_owned(w, &task, &key, e))?;
    op_note(w, &task, &key, req.note.as_deref())?;
    // 自己领着的先放手，不然收工时会被当成没交代的任务拦下。
    if req.shelve && lineage_holds(w, &task) {
        if task.status() == Status::Claimed {
            task.state = WorkState::from_status(Status::Ready);
        }
        task.drop_claim();
        task.version += 1;
        w.save(&task)?;
        w.session_effect(&task.id, SessionEffect::Idle)?;
    }
    let line = line(w, &task.id, req.shelve)?;
    let mut payload = json!({ "key": key, "title": task.title, "count": line.len() });
    if let Some(until) = &req.until {
        payload["until"] = json!(until);
    }
    w.emit(
        if req.shelve {
            "work.shelved"
        } else {
            "work.unshelved"
        },
        "WORK_ITEM",
        &task.id,
        &payload,
    )?;
    // 先把别的写完：记进展、改版本都会触发「一动就回来」。
    w.finish()?;
    let source = if w.actor().session.is_some() {
        "AGENT"
    } else {
        "USER"
    };
    for id in &line {
        let until = req.until.as_deref();
        put(w.tx, &w.project, id, req.shelve, source, &w.now_iso, until)?;
    }
    atm_store::sync::settle(w.tx).map_err(db)?;
    Ok(json!({
        "items": [crate::ui::hydrated(w.tx, &w.project, &w.keys, &task.id)?],
        "count": line.len(),
        "sequence": w.sequence,
    }))
}

/// 日子要写对，而且还没到：今天和过去的日子，等于没搁。
fn check_until(w: &Work<'_>, until: &str) -> Result<(), DomainError> {
    check_date("until", until)?;
    let today: String =
        w.tx.query_row("SELECT date(?1, 'localtime')", [&w.now_iso], |r| r.get(0))
            .map_err(db)?;
    if until > today.as_str() {
        return Ok(());
    }
    Err(
        invalid_argument("until", format!("until 要晚于今天（{today}）"))
            .detail("got", until)
            .detail("today", today),
    )
}

/// 任务自己，加上它下面没结束的；拿回来时只算正搁置着的。不穿过已经结束的任务：搁置页只看得到没结束的，
/// 勾选的范围要和这里一致。
fn line(w: &Work<'_>, id: &str, shelve: bool) -> Result<Vec<String>, DomainError> {
    let mut stmt =
        w.tx.prepare_cached(&format!(
            "WITH RECURSIVE line(id) AS (
               SELECT ?2 UNION
               SELECT c.id FROM line JOIN work_items c ON c.project_id = ?1 AND c.parent_id = line.id
               WHERE c.status NOT IN ('DONE', 'CANCELLED')
             )
             SELECT w.id FROM line JOIN work_items w ON w.project_id = ?1 AND w.id = line.id
             WHERE w.id = ?2 OR (w.status NOT IN ('DONE', 'CANCELLED') AND CASE WHEN ?3
               THEN NOT EXISTS (SELECT 1 FROM agent_sessions s WHERE s.project_id = w.project_id
                                  AND s.id = w.claimed_by_session_id AND s.connection_state = 'ONLINE'
                                  AND s.origin_site IS NULL)
               ELSE {SHELVED_SQL} END)
             ORDER BY w.local_no"
        ))
        .map_err(db)?;
    stmt.query_map(params![w.project, id, shelve], |r| r.get(0))
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)
}

fn put(
    tx: &Transaction<'_>,
    project: &str,
    id: &str,
    shelve: bool,
    source: &str,
    at: &str,
    until: Option<&str>,
) -> Result<(), DomainError> {
    tx.prepare_cached(
        "INSERT INTO work_item_shelf (project_id, work_item_id, state, source, at, until) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (project_id, work_item_id) DO UPDATE SET state = excluded.state, source = excluded.source, at = excluded.at,
           until = excluded.until",
    )
    .map_err(db)?
    .execute(params![project, id, if shelve { "SHELVED" } else { "KEPT" }, source, at, until])
    .map(|_| ())
    .map_err(db)
}

/// 这个任务上面正搁置着的、与到日子刚回来的各层：编号、状态、来源、时间、搁到哪天。
pub(super) type Held = Vec<(String, String, String, String, Option<String>)>;

/// 完成或取消一个没开过工的子任务，会先替它开工；那一步按「动了」算，会把上面各层带回来。
/// 写之前记下来，写完由 [`put_back`] 放回去：子任务结束不是父任务的动静。
pub(super) fn held_above(w: &Work<'_>, id: &str) -> Result<Held, DomainError> {
    w.tx.prepare_cached(
        "WITH RECURSIVE up(id) AS (
           SELECT parent_id FROM work_items WHERE project_id = ?1 AND id = ?2
           UNION SELECT t.parent_id FROM up JOIN work_items t ON t.project_id = ?1 AND t.id = up.id
         )
         SELECT sh.work_item_id, sh.state, sh.source, sh.at, sh.until FROM up JOIN work_item_shelf sh
           ON sh.project_id = ?1 AND sh.work_item_id = up.id AND (sh.state = 'SHELVED' OR sh.until IS NOT NULL)",
    )
    .map_err(db)?
    .query_map([w.project.as_str(), id], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    })
    .map_err(db)?
    .collect::<rusqlite::Result<_>>()
    .map_err(db)
}

pub(super) fn put_back(w: &Work<'_>, held: Held) -> Result<(), DomainError> {
    for (id, state, source, at, until) in held {
        w.tx.prepare_cached(
            "INSERT OR IGNORE INTO work_item_shelf (project_id, work_item_id, state, source, at, until)
             SELECT ?1, id, ?3, ?4, ?5, ?6 FROM work_items
             WHERE project_id = ?1 AND id = ?2 AND status NOT IN ('DONE', 'CANCELLED')",
        )
        .map_err(db)?
        .execute(params![w.project, id, state, source, at, until])
        .map_err(db)?;
    }
    Ok(())
}

fn idle(tx: &Transaction<'_>, since: &str) -> rusqlite::Result<Vec<(String, String)>> {
    tx.prepare_cached(IDLE_SQL)?
        .query_map([since], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
}

/// 到日子回来的一个任务。
struct Due {
    id: String,
    local_no: i64,
    title: String,
    /// 上面那层没有跟着一起回来。
    top: bool,
}

fn due(tx: &Transaction<'_>, now: &str) -> rusqlite::Result<BTreeMap<String, Vec<Due>>> {
    let mut found: BTreeMap<String, Vec<Due>> = BTreeMap::new();
    let mut stmt = tx.prepare_cached(DUE_SQL)?;
    let mut rows = stmt.query([now])?;
    while let Some(r) = rows.next()? {
        found.entry(r.get(0)?).or_default().push(Due {
            id: r.get(1)?,
            local_no: r.get(2)?,
            title: r.get(3)?,
            top: r.get(4)?,
        });
    }
    Ok(found)
}

impl Service {
    /// 搁置，或拿回来。
    pub fn shelve_work_item(
        &self,
        principal: &Principal,
        target: &Target,
        req: ShelveRequest,
    ) -> Result<Written, DomainError> {
        check_note(req.note.as_deref())?;
        if req.until.is_some() && !req.shelve {
            return Err(invalid_argument("until", "until 只用于 shelve"));
        }
        let mut fp =
            json!({ "task_key": req.task_key.trim(), "shelve": req.shelve, "note": req.note });
        // 没写日子的指纹与旧版本一样：升级前写的 op_id 照样能重放。
        if let Some(until) = &req.until {
            fp["until"] = json!(until);
        }
        let fingerprint: FpInput = Box::new(move |_, family, _| {
            matches!(family, Family::CanonV2).then(|| JsValue::from_json(&fp))
        });
        self.write(
            principal,
            target.request(Capability::WorkPatch, SHELVE_OPERATION, fingerprint),
            move |tx, ctx| run(&mut Work::open(tx, ctx)?, &req),
        )
    }

    /// 到日子的拿回来（后台每分钟一次）。每个项目记一条事件，通知照它发；返回 `项目 id → 条数`。
    pub fn wake_due(&self, principal: &Principal) -> Result<BTreeMap<String, usize>, DomainError> {
        capability::require(principal, Capability::WorkShelveIdle)?;
        let at = crate::read::now().to_string();
        let probe = at.clone();
        // 平时没有到日子的，不占写锁。
        if self
            .store()
            .read(move |tx| due(tx, &probe))
            .map_err(read_error)?
            .is_empty()
        {
            return Ok(BTreeMap::new());
        }
        self.store()
            .write(move |tx| {
                let mut done = BTreeMap::new();
                for (project, tasks) in due(tx, &at).map_err(db)? {
                    for t in &tasks {
                        tx.prepare_cached(
                            "UPDATE work_item_shelf SET state = 'KEPT', source = 'AUTO', at = ?3
                             WHERE project_id = ?1 AND work_item_id = ?2",
                        )
                        .map_err(db)?
                        .execute(params![project, t.id, at])
                        .map_err(db)?;
                    }
                    let keys = crate::keyring::load(tx, &project)?;
                    let tops: Vec<&Due> = tasks.iter().filter(|t| t.top).collect();
                    let mut payload = json!({
                        "count": tops.len(),
                        "items": tops.iter().take(DUE_SHOWN)
                            .map(|t| json!({ "key": keys.task(t.local_no), "title": t.title }))
                            .collect::<Vec<_>>(),
                    });
                    // 只有一个时事件记在它身上：时间线、通知都能点开。
                    let (aggregate_type, aggregate_id) = match tops.as_slice() {
                        [one] => {
                            payload["key"] = json!(keys.task(one.local_no));
                            payload["title"] = json!(one.title);
                            ("WORK_ITEM", one.id.as_str())
                        }
                        _ => ("PROJECT", project.as_str()),
                    };
                    store_events::append_event(
                        tx,
                        &NewEvent {
                            project_id: &project,
                            kind: "work.due",
                            actor_type: "SYSTEM",
                            actor_id: "SYSTEM",
                            session_id: None,
                            aggregate_type,
                            aggregate_id,
                            correlation_id: None,
                            op_id: None,
                            payload_json: &payload.to_string(),
                            at: &at,
                        },
                    )
                    .map_err(event_error)?;
                    done.insert(project, tasks.len());
                }
                Ok(done)
            })
            .map_err(write_error)
    }

    /// 自动搁置长期没动的（后台每小时一次）。每个项目记一条事件，返回 `项目 id → 条数`。
    pub fn shelve_idle(
        &self,
        principal: &Principal,
    ) -> Result<BTreeMap<String, usize>, DomainError> {
        capability::require(principal, Capability::WorkShelveIdle)?;
        let at = crate::read::now();
        let since = at.plus_minutes(-AUTO_SHELVE_DAYS * 24 * 60).to_string();
        let probe = since.clone();
        // 平时没有要搁置的，不占写锁。
        if self
            .store()
            .read(move |tx| idle(tx, &probe))
            .map_err(read_error)?
            .is_empty()
        {
            return Ok(BTreeMap::new());
        }
        let at = at.to_string();
        self.store()
            .write(move |tx| {
                let mut done = BTreeMap::new();
                for (project, id) in idle(tx, &since).map_err(db)? {
                    put(tx, &project, &id, true, "AUTO", &at, None)?;
                    *done.entry(project).or_insert(0) += 1;
                }
                for (project, count) in &done {
                    store_events::append_event(
                        tx,
                        &NewEvent {
                            project_id: project,
                            kind: "work.shelved",
                            actor_type: "SYSTEM",
                            actor_id: "SYSTEM",
                            session_id: None,
                            aggregate_type: "PROJECT",
                            aggregate_id: project,
                            correlation_id: None,
                            op_id: None,
                            payload_json:
                                &json!({ "auto": true, "count": count, "days": AUTO_SHELVE_DAYS })
                                    .to_string(),
                            at: &at,
                        },
                    )
                    .map_err(event_error)?;
                }
                Ok(done)
            })
            .map_err(write_error)
    }
}
