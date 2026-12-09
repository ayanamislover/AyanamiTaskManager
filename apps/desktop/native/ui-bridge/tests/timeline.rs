//! ATM-T-1240：时间线的界面应答带结构化字段 `facts`，英文界面按它与事件类型从目录拼正文，任务标题、
//! Agent 写的说明、进度、关系变化与恢复撤销标记原样带出。
//!
//! 正向：项目事件路由（79）与总览（2）的每条事件都有 `facts`，里面是 payload 里的用户数据（中文原样）；
//! 中文正文 `detail` 照旧。Agent 一侧的字节不变见 `http/tests/timeline_equivalence.rs`。

mod support;

use atm_store::events::{NewEvent, append_event};
use serde_json::{Value, json};
use support::*;

fn append(w: &World, project_id: &str, kind: &'static str, actor: &'static str, payload: Value) {
    let pid = project_id.to_owned();
    w.svc
        .store()
        .write(move |tx| {
            append_event(
                tx,
                &NewEvent {
                    project_id: &pid,
                    kind,
                    actor_type: "AGENT",
                    actor_id: actor,
                    session_id: None,
                    aggregate_type: "WORK_ITEM",
                    aggregate_id: "AGG",
                    correlation_id: None,
                    op_id: None,
                    payload_json: &payload.to_string(),
                    at: T0,
                },
            )
        })
        .unwrap();
}

fn find<'a>(events: &'a [Value], kind: &str) -> &'a Value {
    events
        .iter()
        .rev()
        .find(|e| e["type"] == kind)
        .unwrap_or_else(|| panic!("{kind}: {events:?}"))
}

#[test]
fn the_ui_timeline_carries_the_user_data_behind_each_sentence() {
    let w = world("timeline-facts");
    let code = w.project("时间线", "TML");
    let pid = w.svc.project_id(&user(), &code).unwrap();
    append(
        &w,
        &pid,
        "work.progressed",
        "claude",
        json!({ "key": "TML-T-0001", "title": "拆分列表", "from": 40.0, "to": 50, "summary": "做了一半 half done" }),
    );
    append(
        &w,
        &pid,
        "record.created",
        "claude",
        json!({ "key": "TML-D-001", "kind": "DECISION", "title": "选 SQLite", "summary": "单库更简单" }),
    );
    append(
        &w,
        &pid,
        "work.relations_changed",
        "claude",
        json!({ "key": "TML-T-0001", "relations": { "dependsOn": ["TML-T-0002", 7], "discoveredFrom": "  " } }),
    );
    append(
        &w,
        &pid,
        "agent.git_context.updated",
        "claude",
        json!({ "branch": "功能/时间线", "head": "0123456789abcdef", "dirty": false }),
    );
    append(
        &w,
        &pid,
        "agent.joined",
        "claude",
        json!({ "role": "REVIEWER" }),
    );

    let page = w.get(&format!("/api/v1/projects/{code}/events?limit=50"));
    let events = page["events"].as_array().unwrap();
    assert!(
        events.iter().all(|e| e["facts"].is_object()),
        "every UI event carries facts: {page}"
    );
    let progressed = find(events, "work.progressed");
    assert_eq!(
        progressed["facts"],
        json!({ "title": "拆分列表", "from": 40, "to": 50, "summary": "做了一半 half done" })
    );
    // 中文正文照旧（与 Agent 拿到的同一句）。
    assert_eq!(
        progressed["detail"],
        "TML-T-0001「拆分列表」 更新进度（40% → 50%）：做了一半 half done"
    );
    assert_eq!(
        find(events, "record.created")["facts"],
        json!({ "title": "选 SQLite", "kind": "DECISION", "summary": "单库更简单" })
    );
    assert_eq!(
        find(events, "work.relations_changed")["facts"],
        json!({ "relations": { "dependsOn": ["TML-T-0002", "7"], "discoveredFrom": null } })
    );
    assert_eq!(
        find(events, "agent.git_context.updated")["facts"],
        json!({ "branch": "功能/时间线", "head": "01234567", "dirty": false, "agent": "claude" })
    );
    assert_eq!(
        find(events, "agent.joined")["facts"],
        json!({ "role": "REVIEWER", "agent": "claude" })
    );

    let overview = w.get("/api/v1/overview");
    let recent = overview["recentEvents"].as_array().unwrap();
    assert!(
        recent.iter().all(|e| e["facts"].is_object()),
        "every overview event carries facts: {overview}"
    );
    let progressed = find(recent, "work.progressed");
    assert_eq!(progressed["facts"]["summary"], "做了一半 half done");
    assert_eq!(progressed["facts"]["title"], "拆分列表");
    assert!(progressed["facts"].get("undone").is_none(), "{progressed}");
}
