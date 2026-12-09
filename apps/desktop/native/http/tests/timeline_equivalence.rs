//! ATM-T-1240（ADR-018 第 4 节「界面专用元数据只在界面边界加上」）：时间线的结构化字段 `facts` 只进界面应答，
//! Agent 拿到的项目事件一个字节都不变。
//!
//! 事件正文由 `service/src/read/present.rs` 拼成中文，Agent 的 `atm_delta` 与 Agent HTTP 的
//! `GET /api/v1/projects/:code/events`（路由 79，`Disp::Au`，两边共用 `delta::events`）都走它。
//! 这里给 `present.rs` 有专门句式的每种事件各放一条（带中文与英文的用户数据），经真实监听器取回
//! Agent HTTP 应答（状态、Content-Type、完整 body）与 MCP `tools/call atm_delta` 的完整 JSON-RPC 应答，
//! 与改动前录下的向量逐字节比较。`ATM_AGENT_TIMELINE_VECTORS_BLESS=1` 重写；平时逐字节比对。
//!
//! 验红：把 `facts` 写进 `delta::events` 产出的事件（Agent 与界面共用的那一份），这里变红。

mod support;

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;
use support::*;

const VECTORS: &str = "tests/data/agent-timeline-vectors.json";

/// `present.rs` 每种专门句式各一条：`(type, aggregate_id, actor, payload)`。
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

/// 原始 HTTP：状态、Content-Type 与 body 的原样字节。
fn raw(port: u16, method: &str, path: &str, body: &str) -> (u16, String, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nConnection: close\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {TOKEN}\r\n\
         Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8(out).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    let content_type = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .starts_with("content-type:")
                .then(|| l["content-type:".len()..].trim().to_owned())
        })
        .unwrap_or_default();
    (status, content_type, body.to_owned())
}

/// 把用例事件写进项目流（固定的 id 与时间），返回写入前的项目序号。
fn seed(w: &World) -> i64 {
    let seq: i64 = w
        .svc
        .store()
        .read(|tx| {
            tx.query_row(
                "SELECT project_seq FROM projects WHERE id = ?1",
                [&w.project_id],
                |r| r.get(0),
            )
        })
        .unwrap();
    let pid = w.project_id.clone();
    w.svc
        .store()
        .write(move |tx| {
            for (i, (kind, aggregate, actor, payload)) in cases().into_iter().enumerate() {
                let n = i64::try_from(i).unwrap() + 1;
                tx.execute(
                    "INSERT INTO events (project_id, seq, id, type, actor_type, actor_id, aggregate_type, aggregate_id, payload_json, created_at)
                     VALUES (?1, ?2, ?3, ?4, 'AGENT', ?5, 'WORK_ITEM', ?6, ?7, ?8)",
                    rusqlite::params![
                        pid,
                        seq + n,
                        format!("EVTL{n:03}"),
                        kind,
                        actor,
                        aggregate,
                        payload.to_string(),
                        format!("2026-10-07T00:00:{n:02}.000Z"),
                    ],
                )?;
            }
            tx.execute(
                "UPDATE projects SET project_seq = ?2 WHERE id = ?1",
                rusqlite::params![pid, seq + i64::try_from(cases().len()).unwrap()],
            )
        })
        .unwrap();
    seq
}

#[test]
fn agent_project_events_are_byte_for_byte_unchanged() {
    let w = world("timeline-vectors");
    let since = seed(&w);
    let (status, content_type, rest) = raw(
        w.port,
        "GET",
        &format!(
            "/api/v1/projects/{}/events?since={since}&limit=100",
            w.project
        ),
        "",
    );
    assert_eq!(status, 200, "{rest}");
    let delta_request = json!({
        "jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": { "name": "atm_delta", "arguments": { "project": w.project, "since_seq": since, "limit": 100, "max_chars": 50000 } },
    })
    .to_string();
    let (mcp_status, mcp_type, mcp) = raw(w.port, "POST", "/mcp/memory", &delta_request);
    assert_eq!(mcp_status, 200, "{mcp}");

    // 显式的泄漏检查：Agent 拿到的事件里没有界面专用的 `facts`。
    let page: Value = serde_json::from_str(&rest).unwrap();
    let events = page["events"].as_array().unwrap();
    assert_eq!(events.len(), cases().len(), "{rest}");
    let reply: Value = serde_json::from_str(&mcp).unwrap();
    let structured = &reply["result"]["structuredContent"];
    assert_eq!(
        structured["events"].as_array().map(Vec::len),
        Some(cases().len()),
        "{mcp}"
    );
    for e in events
        .iter()
        .chain(structured["events"].as_array().unwrap())
    {
        assert!(e.get("facts").is_none(), "{e}");
    }
    assert!(!mcp.contains("facts"), "{mcp}");

    // 项目代码与名字来自 begin，固定；序号由夹具决定。整段 body 原样入向量。
    let samples = json!([
        { "name": "rest-events", "status": status, "contentType": content_type, "body": rest },
        { "name": "mcp-atm_delta", "status": mcp_status, "contentType": mcp_type, "body": mcp },
    ]);
    let text = serde_json::to_string_pretty(&samples).unwrap() + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("ATM_AGENT_TIMELINE_VECTORS_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
    }
    let stored = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        stored.replace("\r\n", "\n"),
        text,
        "{VECTORS} is stale; rerun with ATM_AGENT_TIMELINE_VECTORS_BLESS=1 only if the Agent output is meant to change"
    );
}
