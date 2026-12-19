//! 复核的出口标准（ATM-T-1278）：轮次、使用场景与重新评估。写入侧（review_request）与读侧（brief、
//! task_get）共用这里的查询。
//!
//! 不加列：场景与重新评估都是挂在被审任务上的 REVIEW_AUDIT 记录，`source_ref` 是发起时的请求 key，
//! 按请求序号定位它们属于哪一轮。

use atm_domain::keys::KeyClass;
use atm_domain::project_keys::ProjectKeys;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

/// 场景记录的 topic：detail 是 `{scenario, risk}`。
pub(crate) const SCOPE_TOPIC: &str = "review-scope";
/// 重新评估记录的 topic：review_request 带 `note` 时写一条。
pub(crate) const REEVALUATION_TOPIC: &str = "review-reevaluation";
/// 连续这么多轮 CHANGES_REQUESTED 之后，重提要先重新评估。
pub(crate) const BUDGET: usize = 2;
pub(crate) const RISKS: [&str; 3] = ["LOW", "NORMAL", "HIGH"];

const REVIEWER_RULE: &str = "只对声明场景下可达、会导致错误结果、数据丢失、无法回退或功能不可用的问题判阻塞；其余写进 followups，用 APPROVED_WITH_FOLLOWUPS";
const INCREMENTAL_RULE: &str =
    "第 2 轮起只审增量与上一轮的阻塞项，未改动部分的新发现除 P1 外进 followups";
const REEVALUATE: &str = "已连续两轮 CHANGES_REQUESTED：重提前在 review_request 的 note 写重新评估（缩范围、接受风险、换方案或请用户决定）";

/// 一个被审任务已经提交过的各轮：`(请求序号, 提交列里的结论)`，按请求序号从新到旧。
pub(crate) fn history(
    tx: &Transaction<'_>,
    project: &str,
    parent: &str,
) -> rusqlite::Result<Vec<(i64, String)>> {
    tx.prepare_cached(
        "SELECT r.local_no, s.verdict FROM review_submissions s
           JOIN review_requests r ON r.project_id = s.project_id AND r.id = s.request_id
         WHERE s.project_id = ?1 AND r.parent_work_item_id = ?2 ORDER BY r.local_no DESC",
    )?
    .query_map(params![project, parent], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

/// 挂在被审任务上、某个 topic 的审计记录：`(请求序号, detail)`，按请求序号从新到旧。
fn audit(
    tx: &Transaction<'_>,
    project: &str,
    keys: &ProjectKeys,
    parent: &str,
    topic: &str,
) -> rusqlite::Result<Vec<(i64, String)>> {
    let rows: Vec<(Option<String>, String)> = tx
        .prepare_cached(
            "SELECT source_ref, detail FROM records WHERE project_id = ?1 AND work_item_id = ?2
               AND topic = ?3 AND scope = 'REVIEW_AUDIT' AND status = 'ACTIVE'",
        )?
        .query_map(params![project, parent, topic], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    // 不解析编号（编号解析只有 keyring 一个入口）：把这个被审任务的各个请求按本项目的写法格式化，
    // 与记录里存下的 key 比对。同步过的项目里写法可能带 `~` 后缀，规范写法也认。
    let nos: Vec<i64> = tx
        .prepare_cached("SELECT local_no FROM review_requests WHERE project_id = ?1 AND parent_work_item_id = ?2")?
        .query_map(params![project, parent], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let no_of = |r: &str| {
        nos.iter().copied().find(|&n| {
            keys.review_request(n) == r
                || keys.canon(KeyClass::ReviewRequest, n).as_deref() == Some(r)
        })
    };
    let mut out: Vec<(i64, String)> = rows
        .into_iter()
        .filter_map(|(r, d)| Some((no_of(r.as_deref()?)?, d)))
        .collect();
    out.sort_by_key(|(no, _)| std::cmp::Reverse(*no));
    Ok(out)
}

/// 从最新一轮往回数连续的 CHANGES_REQUESTED；最近一次重新评估所在那一轮之前的不算。
pub(crate) fn changes_requested(
    tx: &Transaction<'_>,
    project: &str,
    keys: &ProjectKeys,
    parent: &str,
    history: &[(i64, String)],
) -> rusqlite::Result<usize> {
    let floor = audit(tx, project, keys, parent, REEVALUATION_TOPIC)?
        .first()
        .map_or(0, |(no, _)| *no);
    Ok(history
        .iter()
        .take_while(|(no, verdict)| *no >= floor && verdict == "CHANGES_REQUESTED")
        .count())
}

/// 第 `request_no` 号请求生效的场景：它自己或更早一轮声明的、最新的那条。
pub(crate) fn scope(
    tx: &Transaction<'_>,
    project: &str,
    keys: &ProjectKeys,
    parent: &str,
    request_no: i64,
) -> rusqlite::Result<Option<Value>> {
    Ok(audit(tx, project, keys, parent, SCOPE_TOPIC)?
        .into_iter()
        .find(|(no, _)| *no <= request_no)
        .and_then(|(_, d)| serde_json::from_str::<Value>(&d).ok())
        .map(|d| {
            let m: serde_json::Map<String, Value> = ["scenario", "risk"]
                .into_iter()
                .filter(|k| d[*k].is_string())
                .map(|k| (k.to_owned(), d[k].clone()))
                .collect();
            Value::Object(m)
        }))
}

/// brief 的 `currentTask.review`：只在有内容时给（老数据、单轮复核的 brief 不变）。
/// REVIEW 任务给复核方看场景与判阻塞的规则；被审任务给发起方看轮次、要不要重新评估，以及最近一轮
/// 留下、仍在 BACKLOG 的跟进。
pub(crate) fn brief_view(
    tx: &Transaction<'_>,
    project: &str,
    keys: &ProjectKeys,
    task: &str,
) -> rusqlite::Result<Option<Value>> {
    let request: Option<(i64, String)> = tx
        .prepare_cached(
            "SELECT local_no, parent_work_item_id FROM review_requests
             WHERE project_id = ?1 AND review_work_item_id = ?2",
        )?
        .query_row(params![project, task], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    if let Some((no, parent)) = request {
        let round = request_round(tx, project, &parent, no)?;
        let scope = scope(tx, project, keys, &parent, no)?;
        if round < 2 && scope.is_none() {
            return Ok(None);
        }
        let mut v = json!({ "request": keys.review_request(no), "round": round });
        if let (Some(Value::Object(s)), Some(m)) = (scope, v.as_object_mut()) {
            m.extend(s);
        }
        let rule = if round >= 2 {
            format!("{REVIEWER_RULE}；{INCREMENTAL_RULE}")
        } else {
            REVIEWER_RULE.to_owned()
        };
        v["rule"] = json!(rule);
        return Ok(Some(v));
    }
    let history = history(tx, project, task)?;
    let cr = changes_requested(tx, project, keys, task, &history)?;
    let followups = pending_followups(tx, project, keys, task)?;
    // ATM-T-1286：这一轮派给了评审方时，进展（排队、进行中、失败原因与怎么办）也在这里。
    let dispatch = crate::review_dispatch::parent_view(tx, project, keys, task)?;
    if history.len() < 2 && cr < BUDGET && followups.is_empty() && dispatch.is_none() {
        return Ok(None);
    }
    let mut v = json!({ "rounds": history.len(), "changesRequested": cr });
    if let Some(d) = dispatch {
        v["dispatch"] = d;
    }
    if cr >= BUDGET {
        v["reevaluationRequired"] = json!(true);
        v["next"] = json!(REEVALUATE);
    }
    if !followups.is_empty() {
        v["followups"] = json!(followups);
    }
    Ok(Some(v))
}

/// 最近一轮已提交的复核留下、仍在 BACKLOG 的跟进任务 key（最多 20 个）：被审任务没完成前，
/// 发起方每次 brief 都看得到，不会被忘掉。
fn pending_followups(
    tx: &Transaction<'_>,
    project: &str,
    keys: &ProjectKeys,
    parent: &str,
) -> rusqlite::Result<Vec<String>> {
    tx.prepare_cached(
        "SELECT w.local_no FROM work_item_relations rel
           JOIN work_items w ON w.project_id = rel.project_id AND w.id = rel.source_id
         WHERE rel.project_id = ?1 AND rel.relation_type = 'DISCOVERED_FROM' AND w.status = 'BACKLOG'
           AND rel.target_id = (
             SELECT r.review_work_item_id FROM review_requests r
               JOIN review_submissions s ON s.project_id = r.project_id AND s.request_id = r.id
             WHERE r.project_id = ?1 AND r.parent_work_item_id = ?2 ORDER BY r.local_no DESC LIMIT 1)
         ORDER BY w.local_no LIMIT 20",
    )?
    .query_map(params![project, parent], |r| {
        Ok(keys.task(r.get(0)?))
    })?
    .collect()
}

/// 第 `request_no` 号请求是这个被审任务的第几轮：更早的请求里已经提交过的轮数 + 1。
pub(crate) fn request_round(
    tx: &Transaction<'_>,
    project: &str,
    parent: &str,
    request_no: i64,
) -> rusqlite::Result<i64> {
    let done: i64 = tx
        .prepare_cached(
            "SELECT COUNT(*) FROM review_submissions s
               JOIN review_requests r ON r.project_id = s.project_id AND r.id = s.request_id
             WHERE s.project_id = ?1 AND r.parent_work_item_id = ?2 AND r.local_no < ?3",
        )?
        .query_row(params![project, parent, request_no], |r| r.get(0))?;
    Ok(done + 1)
}
