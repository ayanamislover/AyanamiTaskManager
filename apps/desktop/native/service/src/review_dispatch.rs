//! 评审派单（ATM-T-1286）的读侧：哪些复核请求在等派出去、哪些派单在宿主上次退出时还没跑完。
//! 宿主内部用（评审派单的后台循环），不经能力检查，也不对外暴露。
//!
//! 派单的进展记在 REVIEW 任务上：评审方自己的 REVIEWER session 写的记录，`topic` 是 [`TOPIC`]、`subject_key` 是
//! 请求 key、`detail` 是 `{"state": "RUNNING" | "SUCCEEDED" | "FAILED", …}`；状态变了就写一条新的取代旧的。
//! 一个请求只要有过这种记录（不论状态）就不会再被派第二次。

use crate::project::{db, dom_read_error};
use crate::review_rounds;
use crate::work::Hashes;
use crate::work::review::parse_hashes;
use crate::write::Service;
use atm_domain::error::DomainError;
use atm_domain::keys;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

/// 派单进展记录的 topic。
pub const TOPIC: &str = "review-dispatch";

/// 一个等着派出去的复核请求，连同拼提示要用的全部事实。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingReview {
    pub project_id: String,
    pub project_code: String,
    /// 项目绑定的目录（按绑定顺序）；评审方在第一个存在的目录里看代码。
    pub paths: Vec<String>,
    pub request_key: String,
    pub requester_agent: String,
    pub review_task_key: String,
    /// REVIEW 任务的描述：发起方写的材料包。
    pub review_description: String,
    pub parent_key: String,
    pub parent_title: String,
    pub hashes: Hashes,
    pub scenario: Option<String>,
    pub risk: String,
    pub round: i64,
    /// 上一轮提交的报告（证据里第一个文件），第 2 轮起才有。
    pub previous_report: Option<String>,
}

impl PendingReview {
    pub fn hash(&self, name: &str) -> Option<&str> {
        self.hashes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// 派单记录的一行：`(项目 id, 项目代码, 记录序号, kind, subject_key, detail, REVIEW 任务序号)`。
type MarkRow = (String, String, i64, String, Option<String>, String, i64);
/// 请求的一行：`(项目 id, 项目代码, 请求序号, REVIEW 任务 id, 被审任务 id, 候选哈希, 发起方 agent)`。
type RequestRow = (String, String, i64, String, String, String, String);

/// 宿主上次退出时还在跑的一次派单：记录停在 RUNNING、请求还没提交。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interrupted {
    pub project_id: String,
    pub project_code: String,
    pub request_key: String,
    pub review_task_key: String,
    pub record_key: String,
}

fn file_evidence(evidence_json: &str) -> Option<String> {
    let v: Value = serde_json::from_str(evidence_json).ok()?;
    v.as_array()?.iter().find_map(|e| {
        let kind = e.get("kind").and_then(Value::as_str)?;
        let value = e.get("value").and_then(Value::as_str)?;
        kind.eq_ignore_ascii_case("file").then(|| value.to_owned())
    })
}

fn paths(tx: &Transaction<'_>, project: &str) -> rusqlite::Result<Vec<String>> {
    tx.prepare_cached(
        "SELECT canonical_path FROM project_paths WHERE project_id = ?1 ORDER BY rowid",
    )?
    .query_map([project], |r| r.get(0))?
    .collect()
}

fn previous_report(
    tx: &Transaction<'_>,
    project: &str,
    parent: &str,
    request_no: i64,
) -> rusqlite::Result<Option<String>> {
    let evidence: Option<String> = tx
        .prepare_cached(
            "SELECT s.evidence_json FROM review_submissions s
               JOIN review_requests r ON r.project_id = s.project_id AND r.id = s.request_id
             WHERE s.project_id = ?1 AND r.parent_work_item_id = ?2 AND r.local_no < ?3
             ORDER BY r.local_no DESC LIMIT 1",
        )?
        .query_row(params![project, parent, request_no], |r| r.get(0))
        .optional()?;
    Ok(evidence.as_deref().and_then(file_evidence))
}

/// 评审派单开着时的评审方（`codex` / `claude`）；关着、没配置是 `None`。配置的写入与校验在 `atm-dispatch`。
pub(crate) fn auto_engine(tx: &Transaction<'_>) -> rusqlite::Result<Option<String>> {
    Ok(auto(tx)?.map(|(engine, _)| engine))
}

/// 评审派单开着时：`(评审方, 打开时刻)`。
fn auto(tx: &Transaction<'_>) -> rusqlite::Result<Option<(String, String)>> {
    let value: Option<String> = tx
        .query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            [crate::settings::REVIEW_DISPATCH],
            |r| r.get(0),
        )
        .optional()?;
    let Some(v) = value.and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return Ok(None);
    };
    if v["enabled"] != true {
        return Ok(None);
    }
    Ok(Some((
        v["engine"].as_str().unwrap_or("codex").to_owned(),
        v["enabledAt"].as_str().unwrap_or_default().to_owned(),
    )))
}

/// 被审任务最近一轮还没提交的请求的派单进展（brief 的 `currentTask.review.dispatch`）：
/// 派过的给最新记录；没派过、但开着且请求在打开之后发起的是 `QUEUED`；其余 `None`。
pub(crate) fn parent_view(
    tx: &Transaction<'_>,
    project: &str,
    code: &str,
    parent: &str,
) -> rusqlite::Result<Option<Value>> {
    let open: Option<(i64, String)> = tx
        .query_row(
            "SELECT r.local_no, r.created_at FROM review_requests r
              WHERE r.project_id = ?1 AND r.parent_work_item_id = ?2
                AND NOT EXISTS (SELECT 1 FROM review_submissions s
                                 WHERE s.project_id = r.project_id AND s.request_id = r.id)
              ORDER BY r.local_no DESC LIMIT 1",
            params![project, parent],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((no, created)) = open else {
        return Ok(None);
    };
    let request = keys::review_request_key(code, no);
    let mut view = match latest_mark(tx, project, &request)? {
        Some(mark) => mark,
        None => match auto(tx)? {
            Some((engine, since)) if created >= since => {
                serde_json::json!({ "state": "QUEUED", "engine": engine })
            }
            _ => return Ok(None),
        },
    };
    view["request"] = Value::String(request);
    Ok(Some(view))
}

/// 一个请求最新的派单记录：`{state, reason?, message?, fix?, report?, verdict?}`。没派过是 `None`。
pub(crate) fn latest_mark(
    tx: &Transaction<'_>,
    project: &str,
    request_key: &str,
) -> rusqlite::Result<Option<Value>> {
    let detail: Option<String> = tx
        .query_row(
            "SELECT detail FROM records WHERE project_id = ?1 AND topic = ?2 AND subject_key = ?3
               AND status = 'ACTIVE' ORDER BY local_no DESC LIMIT 1",
            params![project, TOPIC, request_key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(detail
        .and_then(|d| serde_json::from_str::<Value>(&d).ok())
        .map(|d| {
            let m: serde_json::Map<String, Value> = [
                "state", "reason", "message", "fix", "report", "verdict", "engine",
            ]
            .into_iter()
            .filter(|k| d[*k].is_string())
            .map(|k| (k.to_owned(), d[k].clone()))
            .collect();
            Value::Object(m)
        }))
}

impl Service {
    /// `since` 及以后发起、还没提交、也没派过的复核请求，按发起时间先后，最多 `limit` 个。只看活跃项目。
    pub fn pending_review_dispatches(
        &self,
        since: &str,
        limit: usize,
    ) -> Result<Vec<PendingReview>, DomainError> {
        let since = since.to_owned();
        self.store()
            .read(move |tx| {
                let rows: Vec<RequestRow> = tx
                    .prepare_cached(
                        "SELECT p.id, p.code, r.local_no, r.review_work_item_id, r.parent_work_item_id,
                                r.expected_candidate_hashes_json, r.created_by_agent_id
                           FROM review_requests r JOIN projects p ON p.id = r.project_id
                          WHERE p.lifecycle = 'ACTIVE' AND r.created_at >= ?1
                            AND NOT EXISTS (SELECT 1 FROM review_submissions s
                                             WHERE s.project_id = r.project_id AND s.request_id = r.id)
                          ORDER BY r.created_at, r.local_no",
                    )
                    .map_err(db)?
                    .query_map([&since], |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    })
                    .map_err(db)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(db)?;
                let mut out = Vec::new();
                for (pid, code, no, review_id, parent_id, hashes, requester) in rows {
                    if out.len() >= limit {
                        break;
                    }
                    let request_key = keys::review_request_key(&code, no);
                    let dispatched: bool = tx
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM records WHERE project_id = ?1 AND topic = ?2
                                             AND subject_key = ?3)",
                            params![pid, TOPIC, request_key],
                            |r| r.get(0),
                        )
                        .map_err(db)?;
                    if dispatched {
                        continue;
                    }
                    let task = |id: &str| -> Result<(i64, String, String), DomainError> {
                        tx.query_row(
                            "SELECT local_no, title, description FROM work_items WHERE project_id = ?1 AND id = ?2",
                            params![pid, id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .map_err(db)
                    };
                    let (review_no, _, review_description) = task(&review_id)?;
                    let (parent_no, parent_title, _) = task(&parent_id)?;
                    let scope = review_rounds::scope(tx, &pid, &code, &parent_id, no).map_err(db)?;
                    let field = |k: &str| {
                        scope
                            .as_ref()
                            .and_then(|s| s.get(k))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                    };
                    out.push(PendingReview {
                        paths: paths(tx, &pid).map_err(db)?,
                        request_key,
                        requester_agent: requester,
                        review_task_key: keys::task_key(&code, review_no),
                        review_description,
                        parent_key: keys::task_key(&code, parent_no),
                        parent_title,
                        hashes: parse_hashes(&hashes)?,
                        scenario: field("scenario"),
                        risk: field("risk").unwrap_or_else(|| "NORMAL".into()),
                        round: review_rounds::request_round(tx, &pid, &parent_id, no)
                            .map_err(db)?,
                        previous_report: previous_report(tx, &pid, &parent_id, no).map_err(db)?,
                        project_id: pid,
                        project_code: code,
                    });
                }
                Ok(out)
            })
            .map_err(dom_read_error)
    }

    /// 最新一条派单记录停在 RUNNING、请求还没提交的派单（宿主上次退出时它们还在跑，结果没人收）。
    pub fn interrupted_review_dispatches(&self) -> Result<Vec<Interrupted>, DomainError> {
        self.store()
            .read(|tx| {
                let rows: Vec<MarkRow> = tx
                    .prepare_cached(
                        "SELECT p.id, p.code, rec.local_no, rec.kind, rec.subject_key, rec.detail, w.local_no
                           FROM records rec
                           JOIN projects p ON p.id = rec.project_id
                           JOIN work_items w ON w.project_id = rec.project_id AND w.id = rec.work_item_id
                          WHERE p.lifecycle = 'ACTIVE' AND rec.topic = ?1 AND rec.status = 'ACTIVE'
                          ORDER BY rec.created_at, rec.local_no",
                    )
                    .map_err(db)?
                    .query_map([TOPIC], |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    })
                    .map_err(db)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(db)?;
                let mut out = Vec::new();
                for (pid, code, record_no, kind, subject, detail, review_no) in rows {
                    let Some(request_key) = subject else {
                        continue;
                    };
                    let running = serde_json::from_str::<Value>(&detail)
                        .ok()
                        .is_some_and(|d| d["state"] == "RUNNING");
                    if !running {
                        continue;
                    }
                    let Some(request_no) = keys::parse_review_request_key(&code, &request_key)
                    else {
                        continue;
                    };
                    let submitted: bool = tx
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM review_submissions s JOIN review_requests r
                                             ON r.project_id = s.project_id AND r.id = s.request_id
                                            WHERE r.project_id = ?1 AND r.local_no = ?2)",
                            params![pid, request_no],
                            |r| r.get(0),
                        )
                        .map_err(db)?;
                    if submitted {
                        continue;
                    }
                    let letter = if kind == "DECISION" {
                        keys::RecordLetter::Decision
                    } else {
                        keys::RecordLetter::Other
                    };
                    out.push(Interrupted {
                        record_key: keys::record_key(&code, letter, record_no),
                        review_task_key: keys::task_key(&code, review_no),
                        request_key,
                        project_id: pid,
                        project_code: code,
                    });
                }
                Ok(out)
            })
            .map_err(dom_read_error)
    }
}
