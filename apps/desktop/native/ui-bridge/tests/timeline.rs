//! ATM-T-1240：时间线的界面应答带结构化字段 `facts`，英文界面按它与事件类型从目录拼正文，任务标题、
//! Agent 写的说明、进度、关系变化与恢复撤销标记原样带出。
//!
//! 正向：项目事件路由（79）与总览（2）的每条事件都有 `facts`，里面是 payload 里的用户数据（中文原样）；
//! 中文正文 `detail` 照旧。Agent 一侧的字节不变见 `http/tests/timeline_equivalence.rs`。
//!
//! 端到端：`present.rs` 每种专门句式各一条事件经界面路由取回，把 `type`、`key`、`actor`、`title`、`detail`
//! 与 `facts` 写成向量（`tests/data/ui-timeline-vectors.json`），`packages/ui/test/timeline-english.test.ts`
//! 读它在中英两种语言下渲染。`ATM_UI_TIMELINE_VECTORS_BLESS=1` 重写；平时逐字比对。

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

/// `present.rs` 每种专门句式各一条：`(type, aggregate_id, actor, payload)`（与 http 的等价测试同一组）。
fn cases() -> Vec<(&'static str, &'static str, &'static str, Value)> {
    vec![
        (
            "work.created",
            "W1",
            "claude",
            json!({ "key": "K-T-0001", "title": "拆分列表", "status": "READY" }),
        ),
        (
            "work.progressed",
            "W1",
            "claude",
            json!({ "key": "K-T-0001", "title": "Split the list", "from": 40.0, "to": 50, "summary": "做了一半 half done" }),
        ),
        (
            "work.blocked",
            "W1",
            "claude",
            json!({ "key": "K-T-0001", "taskTitle": "拆分列表", "summary": "等接口" }),
        ),
        (
            "work.waiting",
            "W1",
            "codex",
            json!({ "key": "K-T-0001", "title": "拆分列表", "summary": "等用户确认" }),
        ),
        (
            "work.completed",
            "W1",
            "claude",
            json!({ "key": "K-T-0001", "title": "拆分列表" }),
        ),
        ("work.started", "W1", "claude", json!({ "key": "K-T-0001" })),
        (
            "work.claimed",
            "W1",
            "claude",
            json!({ "key": "K-T-0001", "title": "拆分列表" }),
        ),
        (
            "work.released",
            "W1",
            "claude",
            json!({ "key": "K-T-0001", "title": "拆分列表" }),
        ),
        (
            "work.verification_requested",
            "W1",
            "claude",
            json!({ "key": "K-T-0001", "title": "拆分列表" }),
        ),
        (
            "work.cancelled",
            "W1",
            "USER",
            json!({ "key": "K-T-0001", "title": "拆分列表" }),
        ),
        (
            "work.reopened",
            "W1",
            "USER",
            json!({ "key": "K-T-0001", "title": "拆分列表" }),
        ),
        (
            "work.moved",
            "W1",
            "USER",
            json!({ "key": "K-T-0001", "title": "拆分列表" }),
        ),
        (
            "work.readied",
            "W1",
            "SYSTEM",
            json!({ "key": "K-T-0001", "title": "拆分列表" }),
        ),
        (
            "work.assigned",
            "W1",
            "claude",
            json!({ "key": "K-T-0001", "title": "拆分列表", "toSite": 2, "toName": "办公室", "count": 1, "note": "剩测试" }),
        ),
        (
            "work.assigned",
            "W1",
            "USER",
            json!({ "key": "K-T-0001", "title": "拆分列表", "toSite": null, "toName": null, "count": 1, "note": null }),
        ),
        (
            "work.relations_changed",
            "W1",
            "claude",
            json!({ "key": "K-T-0001", "title": "拆分列表", "relations": { "dependsOn": ["K-T-0002", "K-T-0003"], "discoveredFrom": "K-T-0009" } }),
        ),
        (
            "work.relations_changed",
            "W1",
            "claude",
            json!({ "key": "K-T-0001", "relations": { "dependsOn": [], "discoveredFrom": null } }),
        ),
        (
            "work.updated",
            "W1",
            "USER",
            json!({ "key": "K-T-0001", "title": "拆分列表", "operation": "edit", "status": "IN_PROGRESS", "summary": "改了标题", "changes": { "title": { "from": "旧", "to": "拆分列表" } } }),
        ),
        (
            "record.created",
            "R1",
            "claude",
            json!({ "key": "K-D-001", "kind": "DECISION", "title": "选 SQLite", "summary": "单库更简单" }),
        ),
        (
            "record.created",
            "R2",
            "claude",
            json!({ "key": "K-F-002", "kind": "FACT", "title": "Port 9999" }),
        ),
        (
            "project.update.published",
            "U1",
            "USER",
            json!({ "summary": "本周完成拆分" }),
        ),
        ("project.update.drafted", "U2", "USER", json!({})),
        (
            "checklist.updated",
            "C1",
            "claude",
            json!({ "taskKey": "K-T-0001", "status": "DONE" }),
        ),
        (
            "checklist.batch_updated",
            "C2",
            "claude",
            json!({ "taskKey": "K-T-0001", "items": [1, 2, 3] }),
        ),
        (
            "agent.joined",
            "S1",
            "claude",
            json!({ "agentId": "codex", "role": "REVIEWER" }),
        ),
        (
            "agent.left",
            "S1",
            "codex",
            json!({ "agentId": "codex", "summary": "复核完成" }),
        ),
        ("agent.force_closed", "S2", "USER", json!({})),
        (
            "agent.git_context.updated",
            "S1",
            "claude",
            json!({ "branch": "功能/时间线", "head": "0123456789abcdef", "dirty": true }),
        ),
        (
            "backup.created",
            "B1",
            "SYSTEM",
            json!({ "scope": "PROJECT", "reason": "scheduled" }),
        ),
        (
            "backup.failed",
            "B2",
            "SYSTEM",
            json!({ "code": "IO_ERROR" }),
        ),
        (
            "objective.created",
            "O1",
            "USER",
            json!({ "title": "交付桌面体验" }),
        ),
        (
            "milestone.created",
            "M1",
            "USER",
            json!({ "title": "Beta" }),
        ),
        (
            "quick.created",
            "Q1",
            "USER",
            json!({ "title": "买咖啡豆" }),
        ),
        ("custom.thing_done", "X1", "claude", json!({})),
    ]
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

const VECTORS: &str = "tests/data/ui-timeline-vectors.json";

#[test]
fn the_ui_timeline_vectors_feed_the_english_renderer() {
    let w = world("timeline-vectors");
    let code = w.project("时间线", "TML");
    let pid = w.svc.project_id(&user(), &code).unwrap();
    let before = w.get(&format!("/api/v1/projects/{code}/events?limit=1"))["currentSequence"]
        .as_i64()
        .unwrap();
    for (kind, _, actor, payload) in cases() {
        append(&w, &pid, kind, actor, payload);
    }
    let page = w.get(&format!(
        "/api/v1/projects/{code}/events?since={before}&limit=100"
    ));
    let events = page["events"].as_array().unwrap();
    assert_eq!(events.len(), cases().len(), "{page}");
    let picked: Vec<Value> = events
        .iter()
        .map(|e| {
            json!({
                "type": e["type"], "key": e["key"], "actor": e["actor"],
                "title": e["title"], "detail": e["detail"], "facts": e["facts"],
            })
        })
        .collect();
    let text = serde_json::to_string_pretty(&picked).unwrap() + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("ATM_UI_TIMELINE_VECTORS_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
    }
    let stored = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        stored.replace("\r\n", "\n"),
        text,
        "{VECTORS} is stale; rerun with ATM_UI_TIMELINE_VECTORS_BLESS=1"
    );
}
