//! 复核出口标准（ATM-T-1278）走 MCP 的整条路径：不用新参数的老调用方照 fix 补上重新评估就能继续；
//! 带跟进的通过把跟进任务列进 ACK 实体与按 op_id 的回查（peer r1 P1-1、P1-2）。

mod support;

use atm_domain::principal::{Principal, UiSurface};
use serde_json::{Value, json};
use support::*;

fn user() -> Principal {
    Principal::trusted_ui(UiSurface::Tray)
}

fn ok(r: &Value) -> &Value {
    assert_ne!(r["isError"], json!(true), "{r}");
    &r["structuredContent"]
}

fn err(r: &Value) -> &Value {
    assert_eq!(r["isError"], json!(true), "{r}");
    &r["structuredContent"]
}

fn patch(w: &World, args: Value) -> Value {
    call(w, "core", "atm_task_patch", args)
}

struct Rig {
    parent: String,
    checklist: String,
    reviewer: String,
}

fn rig(w: &World) -> Rig {
    let created = ok(&call(
        w,
        "core",
        "atm_task_create",
        json!({"session": w.session, "items": [{"title": "被审任务", "checklist": [{"title": "独立评审"}]}]}),
    ))
    .clone();
    let parent = created["refs"]["1"].as_str().unwrap().to_owned();
    let checklist = created["checklist"][&parent][0]
        .as_str()
        .unwrap()
        .to_owned();
    let reviewer = ok(&call(
        w,
        "core",
        "atm_begin",
        json!({"agent_id": "codex", "project": w.project, "role": "reviewer", "resume": false, "brief": "none"}),
    ))["session"]
        .as_str()
        .unwrap()
        .to_owned();
    Rig {
        parent,
        checklist,
        reviewer,
    }
}

fn review_task(w: &World, r: &Rig) -> String {
    let created = ok(&call(
        w,
        "core",
        "atm_task_create",
        json!({"session": w.session, "items": [{"title": "评审", "type": "review", "parent": r.parent}]}),
    ))
    .clone();
    created["refs"]["1"].as_str().unwrap().to_owned()
}

/// 老调用方的 review_request：只有原来的参数。
fn old_request(w: &World, r: &Rig, review: &str) -> Value {
    json!({"session": w.session, "task_key": review, "operation": "review_request", "expected_version": 1,
           "parent_checklist_id": r.checklist, "expected_parent_checklist_version": 0,
           "candidate_hashes": {"git.head": "abcdef1"}})
}

fn request_key(ack: &Value) -> String {
    ack["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entity_type"] == "REVIEW_REQUEST")
        .and_then(|e| e["key"].as_str())
        .unwrap()
        .to_owned()
}

fn submit(w: &World, r: &Rig, review: &str, request: &str, extra: Value) -> Value {
    ok(&patch(
        w,
        json!({"session": r.reviewer, "task_key": review, "operation": "start", "expected_version": 1}),
    ));
    let mut args = json!({"session": r.reviewer, "task_key": review, "operation": "review_submit",
                          "expected_version": 2, "request_key": request, "verdict": "CHANGES_REQUESTED",
                          "candidate_hashes": {"git.head": "abcdef1"},
                          "evidence": [{"kind": "file", "value": "output/review.md"}]});
    if let (Value::Object(a), Value::Object(e)) = (&mut args, extra) {
        a.extend(e);
    }
    patch(w, args)
}

/// 两轮 CHANGES_REQUESTED 之后，老调用方的第三次 review_request 被拒；照 fix.call 补上 note（把占位换成
/// 真实评估）再调一次就成功。这是验收 3 有意的行为变化。
#[test]
fn an_old_caller_recovers_from_the_round_budget_by_following_the_fix() {
    let w = world("rx-mcp-budget");
    let r = rig(&w);
    for _ in 0..2 {
        let review = review_task(&w, &r);
        let asked = ok(&patch(&w, old_request(&w, &r, &review))).clone();
        ok(&submit(&w, &r, &review, &request_key(&asked), json!({})));
    }
    let third = review_task(&w, &r);
    let refused = err(&patch(&w, old_request(&w, &r, &third))).clone();
    assert_eq!(
        refused["code"],
        json!("REVIEW_REEVALUATION_REQUIRED"),
        "{refused}"
    );
    assert_eq!(refused["fix"]["kind"], json!("call"));
    let call_ = &refused["fix"]["call"];
    assert_eq!(call_["name"], json!("atm_task_patch"));
    let mut args = call_["arguments"].clone();
    assert_eq!(args["note"], json!(atm_http::fix::REEVALUATION_NOTE));
    // Agent 把占位换成真实的评估。
    args["note"] = json!("缩范围：剩下的边界情形转跟进，这一轮只修阻塞项");
    let asked = ok(&patch(&w, args)).clone();
    let records: Vec<&Value> = asked["entities"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["entity_type"] == "RECORD")
        .collect();
    assert_eq!(records.len(), 1, "reevaluation record in the ACK: {asked}");
}

/// APPROVED_WITH_FOLLOWUPS：跟进任务进 ACK 的 entities（带状态与版本），顶层给出新结论与跟进 key；
/// 按 op_id 回查的实体列表同样带着它们。
#[test]
fn followups_are_listed_in_the_ack_and_the_lookup() {
    let w = world("rx-mcp-followups");
    let r = rig(&w);
    let review = review_task(&w, &r);
    let asked = ok(&patch(&w, old_request(&w, &r, &review))).clone();
    let done = ok(&submit(
        &w,
        &r,
        &review,
        &request_key(&asked),
        json!({"verdict": "APPROVED_WITH_FOLLOWUPS", "followups": ["错误文案可以更具体"], "op_id": "rx-submit"}),
    ))
    .clone();
    assert_eq!(done["verdict"], json!("APPROVED_WITH_FOLLOWUPS"), "{done}");
    let followup = done["followups"][0].as_str().unwrap().to_owned();
    assert_eq!(done["entity_count"], json!(7), "{done}");
    let listed = done["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == json!(followup))
        .cloned()
        .unwrap_or_else(|| panic!("follow-up missing from entities: {done}"));
    assert_eq!(listed["entity_type"], json!("WORK_ITEM"));
    assert_eq!(listed["status"], json!("BACKLOG"));
    assert_eq!(listed["version"], json!(1));

    let found = ok(&call(
        &w,
        "memory",
        "atm_search",
        json!({"project": w.project, "op_id": "rx-submit", "field_mask": ["entities"]}),
    ))
    .clone();
    let text = found.to_string();
    assert!(text.contains(&followup), "{found}");
}

/// ATM-T-1286：自动评审开着时，review_request 的 ACK 顶层带 dispatch（engine、QUEUED、下一步）；
/// 关着时没有这个字段，老回执不变。发起方经 MCP 只看得到 ACK，服务回执里的字段要带上来。
#[test]
fn the_review_request_ack_says_the_round_is_dispatched_only_while_it_is_on() {
    let w = world("rx-mcp-dispatch");
    let r = rig(&w);
    let off = ok(&patch(&w, old_request(&w, &r, &review_task(&w, &r)))).clone();
    assert!(off.get("dispatch").is_none(), "{off}");

    w.svc
        .set_review_dispatch(
            &user(),
            json!({"enabled": true, "engine": "codex", "enabledAt": "2000-01-01T00:00:00Z"}),
            "rx-dispatch-on",
        )
        .unwrap();
    let on = ok(&patch(&w, old_request(&w, &r, &review_task(&w, &r)))).clone();
    assert_eq!(
        (
            on["dispatch"]["engine"].as_str(),
            on["dispatch"]["state"].as_str()
        ),
        (Some("codex"), Some("QUEUED")),
        "{on}"
    );
    assert!(on["dispatch"]["next"].is_string(), "{on}");

    // 不是 READY 的 REVIEW 任务不会被派：回执不承诺排队（peer R2-3）。
    let blocked = review_task(&w, &r);
    ok(&patch(
        &w,
        json!({"session": w.session, "task_key": blocked, "operation": "block", "blocked_reason": "材料没齐"}),
    ));
    let mut ask = old_request(&w, &r, &blocked);
    ask["expected_version"] = json!(3);
    let not = ok(&patch(&w, ask)).clone();
    assert_eq!(
        (
            not["dispatch"]["state"].as_str(),
            not["dispatch"]["reason"].as_str()
        ),
        (Some("NOT_QUEUED"), Some("REVIEW_TASK_NOT_READY")),
        "{not}"
    );
}
