//! Review 请求与提交（01 W-057～W-061；00 C-20、C-21、C-26；10 R1 的例外、R2 对 D14 的改写）。
//!
//! - 请求：绑定父任务的一条检查项与它此刻的版本、规范化的候选哈希。不改检查项；Review 任务只按 R2 转移领取、
//!   续租（同 lineage 的后继发起时领取转给它），不加 version。
//! - 提交：只有 Review 任务领取者所在 lineage 里、ONLINE 的同 agent REVIEWER session 能提交，且不能是请求
//!   发起者的 agent（C-26：只防同名自审，**不**证明审查独立，W-061）。哈希逐字节等于绑定值、父检查项版本
//!   仍是绑定版本、Review 任务过完成门，才写 VERIFICATION 记录、（APPROVED 时）父检查项 DONE、Review 任务 DONE、
//!   提交行。reviewer 写父任务的检查项是绑定授权的受托写入，不检查父任务的领取归属（R1 唯一例外）。
//!
//! 任何一步失败都整事务回滚（W-062），计数器也不前进。

use super::checklist::{self, checklist_conflict, status_str};
use super::core::{Task, Work, db, invalid_argument, with_next};
use super::create::{self, CreateItem, Internal};
use super::patch::{
    check_gate, check_note, checked_evidence, claim_not_owned, complete_write, invalid_transition,
    op_note, start_first, version_required,
};
use crate::review_rounds;
use crate::write::internal;
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::evidence::{self, Evidence, EvidenceSite, diff_hashes};
use atm_domain::gate::ChecklistStatus;
use atm_domain::keys::{KeyClass, RecordLetter};
use atm_domain::ownership;
use atm_domain::text::{js_trim, utf16_len};
use atm_domain::work::{AutoStart, Operation, StateWrite, Status, auto_start, resolve};
use atm_store::search::{self, Doc};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

/// 规范化后的候选哈希：`(name, value)`，都已小写，按 name 排序（W-010）。
pub type Hashes = Vec<(String, String)>;

/// review_request 的入参。
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewRequest {
    pub review_task_key: String,
    /// Review 任务版本（W-051）。review 的绑定版本本身就是语义，不能省（R11）；省略时报 EXPECTED_VERSION_REQUIRED。
    pub expected_review_task_version: Option<i64>,
    pub parent_checklist_id: String,
    pub expected_parent_checklist_version: i64,
    pub candidate_hashes: Hashes,
    /// ATM-T-1278：使用场景（一句话），复核方只对这个场景下可达的问题判阻塞。省略时沿用更早一轮声明的。
    pub scenario: Option<String>,
    /// `LOW` / `NORMAL` / `HIGH`。
    pub risk: Option<String>,
    /// 重新评估：连续两轮 CHANGES_REQUESTED 之后重提必须带（缩范围、接受风险、换方案或请用户决定）。
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Approved,
    ChangesRequested,
    /// ATM-T-1278：通过，非阻塞的发现转成跟进任务。提交列里记 `APPROVED`（列有 CHECK，不迁移），
    /// 真实结论在 VERIFICATION 记录与回执里。
    ApprovedWithFollowups,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Approved => "APPROVED",
            Verdict::ChangesRequested => "CHANGES_REQUESTED",
            Verdict::ApprovedWithFollowups => "APPROVED_WITH_FOLLOWUPS",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Verdict::Approved,
            Verdict::ChangesRequested,
            Verdict::ApprovedWithFollowups,
        ]
        .into_iter()
        .find(|v| v.as_str() == text)
    }

    /// `review_submissions.verdict` 列里的值。
    fn column(self) -> &'static str {
        match self {
            Verdict::ChangesRequested => "CHANGES_REQUESTED",
            Verdict::Approved | Verdict::ApprovedWithFollowups => "APPROVED",
        }
    }

    fn approves(self) -> bool {
        self != Verdict::ChangesRequested
    }
}

/// review_submit 的入参。
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewSubmit {
    pub request_key: String,
    /// 给了就必须是请求绑定的 Review 任务（REST 可以只给 request_key）。
    pub review_task_key: Option<String>,
    pub expected_review_task_version: Option<i64>,
    pub verdict: Verdict,
    pub reviewed_hashes: Hashes,
    /// 只能是对象，1–100 条（W-011）。
    pub evidence: Vec<Evidence>,
    /// ATM-T-1278：非阻塞的发现，每条建一个跟进任务。APPROVED_WITH_FOLLOWUPS 必带，CHANGES_REQUESTED 可带，
    /// APPROVED 不收。
    pub followups: Vec<String>,
    /// 记成 Review 任务的一条进度。
    pub note: Option<String>,
}

pub const MAX_FOLLOWUPS: usize = 20;

fn hashes(path: &str, h: &Hashes) -> Result<Hashes, DomainError> {
    evidence::normalize_hashes(path, h.clone()).map_err(DomainError::invalid_argument)
}

/// 可省略的短文本：去首尾空白后 1–`max` 个字符。
fn short_text(field: &str, v: &Option<String>, max: usize) -> Result<Option<String>, DomainError> {
    let Some(v) = v else { return Ok(None) };
    let t = js_trim(v);
    if t.is_empty() || utf16_len(t) > max {
        return Err(invalid_argument(
            field,
            format!("{field} 去掉首尾空白后必须是 1 至 {max} 个字符"),
        ));
    }
    Ok(Some(t.to_owned()))
}

/// 不碰存储的入参校验；返回哈希已规范化的请求（存储、比较与指纹都用它）。
pub(crate) fn validate_request(req: &ReviewRequest) -> Result<ReviewRequest, DomainError> {
    let risk = match &req.risk {
        None => None,
        Some(r) => {
            let upper = js_trim(r).to_uppercase();
            if !review_rounds::RISKS.contains(&upper.as_str()) {
                return Err(invalid_argument(
                    "risk",
                    format!("risk 只能是 {}", review_rounds::RISKS.join(" / ")),
                )
                .detail("got", r.as_str()));
            }
            Some(upper)
        }
    };
    Ok(ReviewRequest {
        candidate_hashes: hashes("expected_candidate_hashes", &req.candidate_hashes)?,
        scenario: short_text("scenario", &req.scenario, 200)?,
        risk,
        note: short_text("note", &req.note, 500)?,
        ..req.clone()
    })
}

pub(crate) fn validate_submit(req: &ReviewSubmit) -> Result<ReviewSubmit, DomainError> {
    let reviewed_hashes = hashes("reviewed_hashes", &req.reviewed_hashes)?;
    let evidence = checked_evidence("evidence", EvidenceSite::ReviewSubmit, &req.evidence)?;
    check_note(req.note.as_deref())?;
    let followups = req
        .followups
        .iter()
        .map(|f| short_text("followups", &Some(f.clone()), 400).map(Option::unwrap_or_default))
        .collect::<Result<Vec<_>, _>>()?;
    if followups.len() > MAX_FOLLOWUPS {
        return Err(invalid_argument(
            "followups",
            format!("followups 最多 {MAX_FOLLOWUPS} 条"),
        ));
    }
    match (req.verdict, followups.is_empty()) {
        (Verdict::ApprovedWithFollowups, true) => {
            return Err(invalid_argument(
                "followups",
                "APPROVED_WITH_FOLLOWUPS 要带 followups：每条非阻塞的发现一句话；没有就用 APPROVED",
            ));
        }
        (Verdict::Approved, false) => {
            return Err(invalid_argument(
                "followups",
                "APPROVED 不带 followups：有非阻塞的发现就用 APPROVED_WITH_FOLLOWUPS",
            )
            .detail("use_verdict", "APPROVED_WITH_FOLLOWUPS"));
        }
        _ => {}
    }
    Ok(ReviewSubmit {
        reviewed_hashes,
        evidence,
        followups,
        ..req.clone()
    })
}

/// REVIEW_AUDIT 记录（VERIFICATION、场景、重新评估）：审计记录不能被替代（memory 的 supersedes 拒绝）。
struct Audit<'a> {
    kind: &'a str,
    importance: &'a str,
    title: String,
    summary: String,
    detail: String,
    work_item_id: &'a str,
    topic: &'a str,
    subject_key: &'a str,
    source_ref: &'a str,
}

/// 写一条审计记录、发 record.created、进搜索。返回 `(id, key)`。
fn audit_record(
    w: &mut Work<'_>,
    session: &str,
    r: &Audit<'_>,
) -> Result<(String, String), DomainError> {
    let no = w.next_number("record")?;
    let letter = if r.kind == "DECISION" {
        RecordLetter::Decision
    } else {
        RecordLetter::Other
    };
    let key = w.keys.record(letter, no);
    let id = w.ulid()?;
    let agent = w.actor().id.clone();
    w.tx.execute(
        "INSERT INTO records (project_id, id, local_no, kind, title, summary, detail, importance, status, scope,
           work_item_id, actor, version, created_at, updated_at, source_type, source_actor_id, source_session_id,
           source_ref, topic, subject_key, op_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'ACTIVE', 'REVIEW_AUDIT', ?9, ?10, 0, ?11, ?11,
                 'AGENT', ?10, ?12, ?13, ?14, ?15, ?16)",
        params![
            w.project,
            id,
            no,
            r.kind,
            r.title,
            r.summary,
            r.detail,
            r.importance,
            r.work_item_id,
            agent,
            w.now_iso,
            session,
            r.source_ref,
            r.topic,
            r.subject_key,
            w.ctx.op_id
        ],
    )
    .map_err(db)?;
    w.emit(
        "record.created",
        "RECORD",
        &id,
        &json!({
            "key": key,
            "kind": r.kind,
            "title": r.title,
            "summary": r.summary,
            "topic": r.topic,
            "subjectKey": r.subject_key,
        }),
    )?;
    search::upsert_doc(
        w.tx,
        &Doc {
            project_id: &w.project,
            entity_type: "RECORD",
            entity_id: &id,
            entity_key: &key,
            title: &r.title,
            body: &format!("{}\n{}", r.summary, r.detail),
            updated_at: &w.now_iso,
        },
    )
    .map_err(db)?;
    Ok((id, key))
}

pub(crate) fn hashes_json(h: &Hashes) -> Value {
    Value::Array(
        h.iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect(),
    )
}

pub(crate) fn parse_hashes(text: &str) -> Result<Hashes, DomainError> {
    let v: Value = serde_json::from_str(text).map_err(internal)?;
    v.as_array()
        .ok_or_else(|| internal("expected_candidate_hashes_json"))?
        .iter()
        .map(|h| {
            match (
                h.get("name").and_then(Value::as_str),
                h.get("value").and_then(Value::as_str),
            ) {
                (Some(n), Some(v)) => Ok((n.to_owned(), v.to_owned())),
                _ => Err(internal("expected_candidate_hashes_json item")),
            }
        })
        .collect()
}

/// review_requests 的一行。
struct RequestRow {
    id: String,
    local_no: i64,
    review_work_item_id: String,
    parent_work_item_id: String,
    parent_checklist_id: String,
    parent_checklist_version: i64,
    hashes: Hashes,
    created_by_agent_id: String,
    created_by_session_id: String,
    created_at: String,
}

fn load_request(
    w: &Work<'_>,
    clause: &str,
    value: &str,
) -> Result<Option<RequestRow>, DomainError> {
    let sql = format!(
        "SELECT id, local_no, review_work_item_id, parent_work_item_id, parent_checklist_id, parent_checklist_version,
                expected_candidate_hashes_json, created_by_agent_id, created_by_session_id, created_at
         FROM review_requests WHERE project_id = ?1 AND {clause}"
    );
    let row =
        w.tx.query_row(&sql, params![w.project, value], |r| {
            Ok((
                (
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ),
                (
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                ),
            ))
        })
        .optional()
        .map_err(db)?;
    let Some(((id, local_no, review, parent, checklist_id), (version, hashes, agent, session, at))) =
        row
    else {
        return Ok(None);
    };
    Ok(Some(RequestRow {
        id,
        local_no,
        review_work_item_id: review,
        parent_work_item_id: parent,
        parent_checklist_id: checklist_id,
        parent_checklist_version: version,
        hashes: parse_hashes(&hashes)?,
        created_by_agent_id: agent,
        created_by_session_id: session,
        created_at: at,
    }))
}

fn request_view(w: &Work<'_>, r: &RequestRow, submission: Value) -> Result<Value, DomainError> {
    Ok(json!({
        "id": r.id,
        "key": w.keys.review_request(r.local_no),
        "reviewTaskKey": w.task_key(&w.load(&r.review_work_item_id)?),
        "parentTaskKey": w.task_key(&w.load(&r.parent_work_item_id)?),
        "parentChecklistId": r.parent_checklist_id,
        "parentChecklistVersion": r.parent_checklist_version,
        "expectedCandidateHashes": hashes_json(&r.hashes),
        "createdByAgentId": r.created_by_agent_id,
        "createdBySessionId": r.created_by_session_id,
        "createdAt": r.created_at,
        "submission": submission,
    }))
}

fn task_version_check(
    w: &Work<'_>,
    task: &Task,
    key: &str,
    expected: Option<i64>,
    operation: &str,
) -> Result<(), DomainError> {
    match expected {
        None => Err(version_required(key, operation, task.version)),
        Some(e) if e != task.version => Err(w.version_conflict(task, e)?),
        Some(_) => Ok(()),
    }
}

// ---------- review_request（W-057）----------

pub(crate) fn request(w: &mut Work<'_>, req: &ReviewRequest) -> Result<Value, DomainError> {
    // 1. 需要 session。
    let Some(session) = w.actor().session.clone() else {
        return Err(DomainError::new(
            ErrorCode::REVIEW_REQUEST_REQUIRES_SESSION,
            "发起 Review 需要 session：先调用 atm_begin",
        ));
    };
    // 2. Review 任务。
    let review = w.load_by_key(&req.review_task_key)?;
    let review_key = w.task_key(&review);
    if review.kind != "REVIEW" {
        return Err(DomainError::new(
            ErrorCode::REVIEW_TASK_INVALID,
            format!(
                "任务 {review_key} 的类型是 {}，不是 REVIEW：先建一个 type=REVIEW 的子任务",
                review.kind
            ),
        )
        .detail("task_key", review_key.as_str())
        .detail("type", review.kind.as_str()));
    }
    // R1：review_request 也在领取归属的覆盖范围里。
    let claim = review.claim();
    ownership::may_modify(claim, w.requester(&claim), w.now)
        .map_err(|e| claim_not_owned(w, &review, &review_key, e))?;
    // 3. 版本。
    task_version_check(
        w,
        &review,
        &review_key,
        req.expected_review_task_version,
        "review_request",
    )?;
    // 4. Review 任务不能已关闭。
    if matches!(review.status(), Status::Done | Status::Cancelled) {
        return Err(DomainError::new(
            ErrorCode::REVIEW_TASK_CLOSED,
            format!(
                "Review 任务 {review_key} 已是 {}：再审需要新建 REVIEW 任务",
                review.status().as_str()
            ),
        )
        .detail("task_key", review_key.as_str())
        .detail("status", review.status().as_str()));
    }
    // 5. 父检查项与它的版本。
    let item = checklist::load(w, &req.parent_checklist_id)?.ok_or_else(|| {
        DomainError::new(
            ErrorCode::CHECKLIST_NOT_FOUND,
            format!("检查项 {} 不存在", req.parent_checklist_id),
        )
        .detail("entity", "CHECKLIST")
        .detail("reference", req.parent_checklist_id.as_str())
    })?;
    let parent = w.load(&item.work_item_id)?;
    let parent_key = w.task_key(&parent);
    if item.version != req.expected_parent_checklist_version {
        return Err(checklist_conflict(
            w,
            &item,
            req.expected_parent_checklist_version,
            &parent,
            true,
        )?);
    }
    // 6. Review 任务必须挂在检查项所属任务下面。
    if review.parent_id.as_deref() != Some(item.work_item_id.as_str()) {
        let actual = match &review.parent_id {
            Some(p) => Some(w.task_key(&w.load(p)?)),
            None => None,
        };
        return Err(DomainError::new(
            ErrorCode::REVIEW_BINDING_MISMATCH,
            format!("Review 任务 {review_key} 的父任务不是检查项所属的 {parent_key}"),
        )
        .detail("review_task_key", review_key.as_str())
        .detail("expected_parent_task_key", parent_key.as_str())
        .detail("actual_parent_task_key", actual));
    }
    // 7. 检查项不能已关闭。
    if matches!(
        item.status,
        ChecklistStatus::Done | ChecklistStatus::Skipped
    ) {
        return Err(DomainError::new(
            ErrorCode::REVIEW_CHECKLIST_CLOSED,
            format!(
                "检查项 {} 已是 {}，不需要再审",
                item.id,
                status_str(item.status)
            ),
        )
        .detail("checklist_id", item.id.as_str())
        .detail("status", status_str(item.status)));
    }
    // 8. 一个 Review 任务只绑定一个请求。
    if let Some(existing) = load_request(w, "review_work_item_id = ?2", &review.id)? {
        let existing_key = w.keys.review_request(existing.local_no);
        return Err(DomainError::new(
            ErrorCode::REVIEW_REQUEST_CONFLICT,
            format!("Review 任务 {review_key} 已经有请求 {existing_key}：再审需要新建 REVIEW 任务"),
        )
        .detail("review_task_key", review_key.as_str())
        .detail("request_key", existing_key));
    }
    // 8½. 轮次预算（ATM-T-1278）：连续两轮 CHANGES_REQUESTED 之后，重提要带重新评估（note）。
    let history = review_rounds::history(w.tx, &w.project, &item.work_item_id).map_err(db)?;
    let streak =
        review_rounds::changes_requested(w.tx, &w.project, &w.keys, &item.work_item_id, &history)
            .map_err(db)?;
    if streak >= review_rounds::BUDGET && req.note.is_none() {
        return Err(DomainError::new(
            ErrorCode::REVIEW_REEVALUATION_REQUIRED,
            format!(
                "{parent_key} 已连续 {streak} 轮 CHANGES_REQUESTED：重提前先重新评估（缩范围、接受风险、换方案或请用户决定），写进 note 再发起"
            ),
        )
        .detail("task_key", parent_key.as_str())
        .detail("review_task_key", review_key.as_str())
        .detail("rounds", history.len())
        .detail("changes_requested", streak));
    }

    // 9. 写请求。
    let no = w.next_number("review_request")?;
    let id = w.ulid()?;
    let agent = w.actor().id.clone();
    w.tx.execute(
        "INSERT INTO review_requests (project_id, id, local_no, review_work_item_id, parent_work_item_id,
           parent_checklist_id, parent_checklist_version, expected_candidate_hashes_json, created_by_agent_id,
           created_by_session_id, created_at, op_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            w.project,
            id,
            no,
            review.id,
            item.work_item_id,
            item.id,
            item.version,
            hashes_json(&req.candidate_hashes).to_string(),
            agent,
            session,
            w.now_iso,
            w.ctx.op_id
        ],
    )
    .map_err(db)?;
    // R2（10 优先于 01 W-057 的「不改 Review 任务」）：同 lineage 成员这次成功、非重放的写入把领取转给自己
    // 并续租。和心跳续租一样只动领取两列，不加 version、不发任务事件：回执不带 Review 任务的新版本，
    // 加了版本，发起者紧接着拿手里的版本写这个任务就会无谓冲突。失败与重放走不到这里。
    let mut review = review;
    let held = (review.claimed_by.clone(), review.lease.clone());
    w.transfer_claim(&mut review);
    if (&review.claimed_by, &review.lease) != (&held.0, &held.1) {
        w.tx.execute(
            "UPDATE work_items SET claimed_by_session_id = ?3, claim_lease_until = ?4
             WHERE project_id = ?1 AND id = ?2",
            params![w.project, review.id, review.claimed_by, review.lease],
        )
        .map_err(db)?;
    }
    let key = w.keys.review_request(no);
    w.emit(
        "review.requested",
        "REVIEW_REQUEST",
        &id,
        &json!({
            "key": key,
            "reviewTaskKey": review_key,
            "parentTaskKey": parent_key,
            "parentChecklistId": item.id,
            "expectedCandidateHashes": hashes_json(&req.candidate_hashes),
        }),
    )?;
    // ATM-T-1278：场景与重新评估各记一条审计记录，挂在被审任务上，按请求 key 定位轮次。
    let mut extra = serde_json::Map::new();
    if req.scenario.is_some() || req.risk.is_some() {
        let risk = req.risk.as_deref().unwrap_or("NORMAL");
        let scenario = req.scenario.as_deref().unwrap_or("");
        let (_, record) = audit_record(
            w,
            &session,
            &Audit {
                kind: "FACT",
                importance: "NORMAL",
                title: format!("复核场景：{parent_key}（{key}）"),
                summary: format!("风险 {risk}；{scenario}"),
                detail: json!({ "requestKey": key, "scenario": req.scenario, "risk": risk })
                    .to_string(),
                work_item_id: &item.work_item_id,
                topic: review_rounds::SCOPE_TOPIC,
                subject_key: &parent_key,
                source_ref: &key,
            },
        )?;
        extra.insert("scopeRecordKey".into(), json!(record));
    }
    if let Some(note) = &req.note {
        let (_, record) = audit_record(
            w,
            &session,
            &Audit {
                kind: "DECISION",
                importance: "NORMAL",
                title: format!("复核重新评估：{parent_key}（{key}）"),
                summary: note.clone(),
                detail: json!({ "requestKey": key, "rounds": history.len(), "changesRequested": streak })
                    .to_string(),
                work_item_id: &item.work_item_id,
                topic: review_rounds::REEVALUATION_TOPIC,
                subject_key: &parent_key,
                source_ref: &key,
            },
        )?;
        extra.insert("reevaluationRecordKey".into(), json!(record));
    }
    // ATM-T-1286：用户打开了评审派单时，这一轮由 ATM 派给评审方，发起方不用再找人审。
    // 只有 READY 的 REVIEW 任务会被派出去（与后台的挑选同一个条件，peer R2-3）。
    if let Some(engine) = crate::review_dispatch::auto_engine(w.tx).map_err(db)? {
        let status = w.load(&review.id)?.status().as_str().to_owned();
        let dispatch = if crate::review_dispatch::dispatchable(&status) {
            json!({
                "engine": engine,
                "state": "QUEUED",
                "next": "ATM 会把这一轮派给评审方并代为提交结论；进展与失败原因在被审任务的 brief（currentTask.review.dispatch）里",
            })
        } else {
            json!({
                "engine": engine,
                "state": "NOT_QUEUED",
                "reason": "REVIEW_TASK_NOT_READY",
                "next": format!(
                    "REVIEW 任务现在是 {status}，ATM 只派 READY 的：它回到 READY 后会自动派；要人工评审，就让另一个 Agent 以 REVIEWER 身份 atm_begin(role:\"reviewer\") 后领取它并 review_submit"
                ),
            })
        };
        extra.insert("dispatch".into(), dispatch);
    }
    w.finish()?;
    let row =
        load_request(w, "id = ?2", &id)?.ok_or_else(|| internal("review request vanished"))?;
    let mut out = json!({ "request": request_view(w, &row, Value::Null)?, "sequence": w.sequence });
    if let Some(m) = out.as_object_mut() {
        m.extend(extra);
    }
    super::reply::attach(w, &[review.id, parent.id], &mut out)?;
    Ok(out)
}

// ---------- review_submit（W-058～W-060）----------

fn begin_reviewer() -> Value {
    json!({
        "action": "begin_reviewer_session",
        "steps": [
            "用 atm_begin(role:\"REVIEWER\") 开一个 REVIEWER session",
            "用这个 session 领取并 start Review 任务",
            "用同一个 session 提交",
        ],
        "begin_arguments": { "role": "REVIEWER" },
    })
}

pub(crate) fn submit(w: &mut Work<'_>, req: &ReviewSubmit) -> Result<Value, DomainError> {
    let evidence =
        crate::evidence::normalize(w.tx, &w.project, &w.keys, "evidence", req.evidence.clone())?;

    // 1–2. 提交者：ONLINE 的同 agent REVIEWER session。
    let Some(session) = w.actor().session.clone() else {
        return Err(with_next(
            DomainError::new(
                ErrorCode::REVIEWER_SESSION_REQUIRED,
                "提交 Review 需要 REVIEWER session",
            )
            .detail("recovery", begin_reviewer()),
            json!({ "operation": "begin", "role": "REVIEWER" }),
        ));
    };
    let agent = w.actor().id.clone();
    let (role, session_agent, connection): (String, String, String) = w
        .tx
        .query_row(
            "SELECT role, agent_id, connection_state FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
            [&w.project, &session],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(db)?;
    let reason = if role != "REVIEWER" {
        Some("ROLE_NOT_REVIEWER")
    } else if session_agent != agent || connection != "ONLINE" {
        Some("SESSION_IDENTITY_INVALID")
    } else {
        None
    };
    if let Some(reason) = reason {
        return Err(with_next(
            DomainError::new(
                ErrorCode::REVIEWER_REQUIRED,
                "提交 Review 需要一个 ONLINE 的 REVIEWER session",
            )
            .detail("reason", reason)
            .detail("session_id", session.as_str())
            .detail("role", role)
            .detail("connection_state", connection)
            .detail("recovery", begin_reviewer()),
            json!({ "operation": "begin", "role": "REVIEWER" }),
        ));
    }

    // 3. 请求。
    let not_found = || {
        DomainError::new(
            ErrorCode::REVIEW_REQUEST_NOT_FOUND,
            format!("项目 {} 里没有 Review 请求 {}", w.code, req.request_key),
        )
        .detail("entity", "REVIEW_REQUEST")
        .detail("reference", req.request_key.as_str())
    };
    let no = w
        .resolve(KeyClass::ReviewRequest, &req.request_key)?
        .ok_or_else(not_found)?;
    let request = load_request(w, "local_no = ?2", &no.to_string())?.ok_or_else(not_found)?;
    let request_key = w.keys.review_request(request.local_no);
    let submitted: Option<i64> =
        w.tx.query_row(
            "SELECT local_no FROM review_submissions WHERE project_id = ?1 AND request_id = ?2",
            [&w.project, &request.id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)?;
    if let Some(sub) = submitted {
        return Err(DomainError::new(
            ErrorCode::REVIEW_ALREADY_SUBMITTED,
            format!("Review 请求 {request_key} 已经提交过：再审需要新建 REVIEW 任务并发起新请求"),
        )
        .detail("request_key", request_key.as_str())
        .detail("submission_key", w.keys.review_submission(sub)));
    }

    // 4. 请求绑定的 Review 任务。
    let mut review = w.load(&request.review_work_item_id)?;
    if review.kind != "REVIEW" {
        return Err(internal(format!(
            "review request {request_key} points at a {} task",
            review.kind
        )));
    }
    let review_key = w.task_key(&review);
    if let Some(given) = &req.review_task_key {
        let given_task = w.load_by_key(given)?;
        if given_task.id != review.id {
            return Err(DomainError::new(
                ErrorCode::REVIEW_BINDING_MISMATCH,
                format!("Review 请求 {request_key} 绑定的是 {review_key}，不是 {given}"),
            )
            .detail("request_key", request_key.as_str())
            .detail("expected_review_task_key", review_key.as_str())
            .detail("actual_review_task_key", w.task_key(&given_task)));
        }
    }
    // C-26：不能审自己发起的请求。
    if request.created_by_agent_id == agent {
        return Err(DomainError::new(
            ErrorCode::REVIEW_SELF_NOT_ALLOWED,
            format!("Review 请求 {request_key} 是 agent {agent} 自己发起的，不能由同一个 agent 提交：请另一个 agent 来审"),
        )
        .detail("request_key", request_key.as_str())
        .detail("agent_id", agent.as_str()));
    }

    // 5. Review 任务版本。
    task_version_check(
        w,
        &review,
        &review_key,
        req.expected_review_task_version,
        "review_submit",
    )?;

    // 6. 领取身份（R2 改写的 D14）：领取者在提交者的 lineage 里、assignee 是提交者的 agent。不看租约。
    let claim = review.claim();
    let identity = match claim.session {
        None => Some(("REVIEW_TASK_UNCLAIMED", "claim_review_task")),
        Some(holder) if !w.actor().in_lineage(holder) || claim.assignee != Some(agent.as_str()) => {
            let stale = ownership::is_stale(claim.lease_until, w.now);
            Some((
                "REVIEW_TASK_CLAIMED_BY_OTHER_SESSION",
                if stale {
                    "take_over_stale_claim"
                } else {
                    "transfer_review_claim"
                },
            ))
        }
        Some(_) => None,
    };
    if let Some((reason, action)) = identity {
        return Err(with_next(
            DomainError::new(
                ErrorCode::REVIEW_IDENTITY_MISMATCH,
                format!("Review 任务 {review_key} 不是由这个 session（或它的 lineage）领取的：先领取再提交"),
            )
            .detail("reason", reason)
            .detail("review_task_key", review_key.as_str())
            .detail("assignee_agent_id", claim.assignee)
            .detail("claimed_by_session_id", claim.session)
            .detail("claim_lease_until", review.lease.as_deref())
            .detail("session_id", session.as_str())
            .detail("recovery", json!({ "action": action, "task_key": review_key })),
            json!({ "operation": "start", "task_key": review_key, "takeover_stale": action == "take_over_stale_claim" }),
        ));
    }

    // 7. 候选哈希逐字节比较。
    if let Some(diff) = diff_hashes(&request.hashes, &req.reviewed_hashes) {
        let bound = hashes_json(&request.hashes);
        let submitted = hashes_json(&req.reviewed_hashes);
        // 字段顺序有意义：MCP 错误正文截断时先保留可操作的差异（RV:567–570）。
        return Err(DomainError::new(
            ErrorCode::CANDIDATE_HASH_MISMATCH,
            format!("提交的候选哈希与请求 {request_key} 绑定的不一致：审的不是请求时的那一版"),
        )
        .detail("request_key", request_key.as_str())
        .detail("missing", diff.missing)
        .detail("extra", diff.extra)
        .detail(
            "mismatch",
            serde_json::to_value(diff.mismatch).map_err(internal)?,
        )
        .detail(
            "request",
            json!({
                "key": request_key,
                "review_task_key": review_key,
                "expected_review_task_version": review.version,
                "parent_checklist_id": request.parent_checklist_id,
                "parent_checklist_version": request.parent_checklist_version,
            }),
        )
        .detail(
            "request_lookup",
            json!({
                "project": w.code,
                "request_key": request_key,
                "transport": "REST",
                "method": "GET",
                "path": format!("/api/v1/projects/{}/reviews/requests/{request_key}", w.code),
                "authentication": "daemon_bearer",
            }),
        )
        .detail("bound", bound.clone())
        .detail("submitted", submitted.clone())
        .detail("expected", bound)
        .detail("actual", submitted));
    }

    // 8. 绑定关系仍成立（不成立是数据损坏）。
    let item = checklist::load(w, &request.parent_checklist_id)?.ok_or_else(|| {
        internal(format!(
            "review request {request_key}: parent checklist missing"
        ))
    })?;
    if item.work_item_id != request.parent_work_item_id
        || review.parent_id.as_deref() != Some(request.parent_work_item_id.as_str())
    {
        return Err(internal(format!(
            "review request {request_key}: binding no longer holds"
        )));
    }
    let mut parent = w.load(&request.parent_work_item_id)?;
    let parent_key = w.task_key(&parent);
    // 9. 父检查项从请求之后没被改过（D16：不继承旧绑定）。
    if item.version != request.parent_checklist_version {
        return Err(checklist_conflict(
            w,
            &item,
            request.parent_checklist_version,
            &parent,
            false,
        )?
        .detail("request_key", request_key.as_str()));
    }
    // 10. Review 任务自己要能 complete，并过完成门。领了没 start 的，与 complete 一样在这里补上（领取身份已在
    //     第 6 步核对过，只会是本会话自己领的）。
    let auto_started =
        auto_start(StateWrite::Basic(Operation::Complete), review.status()) == AutoStart::Apply;
    if auto_started {
        start_first(w, &mut review, &review_key, false)?;
    }
    let target = resolve(Operation::Complete, review.state, false)
        .map_err(|e| invalid_transition(&review_key, e, false))?;
    check_gate(w, &review, &review_key, false)?;

    // ---------- 写入（W-060）----------
    let submission_no = w.next_number("review_submission")?;
    let submission_key = w.keys.review_submission(submission_no);
    let verdict = req.verdict.as_str();
    let evidence_json = crate::evidence::to_json(&evidence);

    // 0. ATM-T-1278：非阻塞的发现各建一个跟进任务。不挂在被审任务下面（子任务会挡它的完成门），
    //    与它同 objective / milestone，discovered_from 指向这个 REVIEW 任务。建成 BACKLOG：非阻塞的发现
    //    不和主线抢 next；key 列在回执的 followups 里。
    let followups = if req.followups.is_empty() {
        Vec::new()
    } else {
        let items: Vec<CreateItem> = req
            .followups
            .iter()
            .map(|f| CreateItem {
                title: f.clone(),
                description: Some(format!(
                    "复核 {request_key}（{review_key}）对 {parent_key} 的非阻塞发现，不挡 {parent_key} 的完成。"
                )),
                kind: Some("TASK".into()),
                priority: Some("LOW".into()),
                status: Some(Status::Backlog),
                objective_id: Some(parent.objective_id.clone()),
                milestone_id: Some(parent.milestone_id.clone()),
                discovered_from: Some(review_key.clone()),
                ..CreateItem::default()
            })
            .collect();
        create::validate(&items, true)?;
        let created = create::run(
            w,
            &items,
            Some(&Internal {
                source: "review-followup",
                source_quick_id: None,
            }),
        )?;
        // 回执里每条带 key、状态与版本，MCP ACK 按它把跟进任务列进实体（peer r1 P1-2）。
        created["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| json!({ "key": t["key"], "status": t["status"], "version": t["version"] }))
            .collect::<Vec<_>>()
    };
    let followup_keys: Vec<&Value> = followups.iter().map(|f| &f["key"]).collect();

    // 1. VERIFICATION 记录。
    let title = format!("Review {verdict}: {review_key}");
    let summary = format!("{verdict} review for {review_key}");
    let mut detail = json!({
        "requestKey": request_key,
        "submissionKey": submission_key,
        "verdict": verdict,
        "expectedCandidateHashes": hashes_json(&request.hashes),
        "reviewedHashes": hashes_json(&req.reviewed_hashes),
        "evidence": evidence_json,
        "reviewerAgentId": agent,
        "reviewerSessionId": session,
    });
    if !followups.is_empty() {
        detail["followups"] = json!(followup_keys);
    }
    let detail = serde_json::to_string_pretty(&detail).map_err(internal)?;
    let (record_id, record_key) = audit_record(
        w,
        &session,
        &Audit {
            kind: "VERIFICATION",
            importance: "HIGH",
            title,
            summary,
            detail,
            work_item_id: &review.id,
            topic: "review-verdict",
            subject_key: &review_key,
            source_ref: &submission_key,
        },
    )?;

    // 2. 只有 APPROVED：父检查项 DONE，证据换成提交的证据。父任务的领取不检查（R1 的唯一例外）。
    let mut item_after = item.clone();
    if req.verdict.approves() {
        item_after = checklist::write_row(w, &item, ChecklistStatus::Done, Some(&evidence))?;
        checklist::bump_task(w, &mut parent, true);
        w.save(&parent)?;
        w.emit(
            "checklist.updated",
            "CHECKLIST",
            &item.id,
            &json!({
                "workItemId": parent.id,
                "taskKey": parent_key,
                "status": "DONE",
                "reviewRequestKey": request_key,
                "reviewSubmissionKey": submission_key,
            }),
        )?;
    } else {
        // 证据非空时仍推进父任务的 last_evidence_at（W-060 第 5 步），不算对父任务的修改，不推版本。
        w.tx.execute(
            "UPDATE work_items SET last_evidence_at = ?3 WHERE project_id = ?1 AND id = ?2",
            params![w.project, parent.id, w.now_iso],
        )
        .map_err(db)?;
    }

    // 3. Review 任务 DONE（C-03 清领取），会话 IDLE。
    op_note(w, &review, &review_key, req.note.as_deref())?;
    let before = review.clone();
    review.last_evidence_at = Some(w.now_iso.clone());
    complete_write(
        w,
        &mut review,
        target,
        &review_key,
        Operation::Complete,
        &before,
        // 事件里的 verdict 与提交列同为两值（事件消费方不认识第三个）；真实结论在 VERIFICATION 记录与回执里。
        json!({ "operation": "review_submit", "reviewRequestKey": request_key, "verdict": req.verdict.column() }),
    )?;
    // 4. 父任务链统一重算一次（C-21）。
    w.recompute_from(&parent.id);
    // 要求修改的，父任务的活还没完。
    let closeout = super::closeout::settle(w, req.verdict.approves().then(|| parent.id.clone()))?;
    w.finish()?;

    // 5. 提交行：版本取事务里的最终值。
    let review_view = w.view(&review.id)?;
    let parent_view = w.view(&parent.id)?;
    let item_final = checklist::load(w, &item.id)?.unwrap_or(item_after);
    let submission_id = w.ulid()?;
    w.tx.execute(
        "INSERT INTO review_submissions (project_id, id, local_no, request_id, verdict, reviewed_hashes_json,
           evidence_json, record_id, reviewer_agent_id, reviewer_session_id, review_task_version,
           parent_checklist_version, created_at, op_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            w.project,
            submission_id,
            submission_no,
            request.id,
            req.verdict.column(),
            hashes_json(&req.reviewed_hashes).to_string(),
            evidence_json.to_string(),
            record_id,
            agent,
            session,
            review_view["version"].as_i64(),
            item_final.version,
            w.now_iso,
            w.ctx.op_id
        ],
    )
    .map_err(db)?;

    // 6. review.submitted。
    w.emit(
        "review.submitted",
        "REVIEW_SUBMISSION",
        &submission_id,
        &json!({
            "key": submission_key,
            "requestKey": request_key,
            "reviewTaskKey": review_key,
            "parentTaskKey": parent_key,
            "parentChecklistId": item.id,
            "recordKey": record_key,
            "verdict": req.verdict.column(),
            "reviewedHashes": hashes_json(&req.reviewed_hashes),
        }),
    )?;
    let mut out = json!({
        "requestKey": request_key,
        "submissionKey": submission_key,
        "recordKey": record_key,
        "verdict": verdict,
        "reviewTask": { "key": review_key, "status": review_view["status"], "version": review_view["version"] },
        "parentChecklist": { "id": item.id, "status": status_str(item_final.status), "version": item_final.version },
        "parentTask": { "key": parent_key, "status": parent_view["status"], "version": parent_view["version"] },
        "sequence": w.sequence,
    });
    if !followups.is_empty() {
        out["followups"] = json!(followups);
    }
    if auto_started {
        out["autoApplied"] = json!([{ "taskKey": review_key, "operations": ["start"] }]);
    }
    closeout.attach(w, std::slice::from_ref(&review.id), false, &mut out)?;
    Ok(out)
}
