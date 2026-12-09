//! ADR-018 第 3 节第 6 条：只给界面的子码 `DomainError::reason` 不改变 Agent 拿到的任何字节。
//!
//! - 一组有代表性的错误（带与不带逐项问题、已提交、带可执行的 fix、带 details）分别经 Agent HTTP 的实际
//!   应答（[`atm_http::reply`] 产出的响应：状态、头与 body）与 MCP `tools/call` 的结果（`content[].text` 与
//!   `structuredContent`）输出，带 `reason` 与不带 `reason` 的两份必须逐字节相等（T-1233 评审的后续项：
//!   Agent HTTP 一侧经实际 `reply()`，不再只比 serde 序列化）。
//! - 真实请求：服务确实带了子码的错误，经监听器回到 Agent 的字节里没有子码。
//!
//! 验红（T-1236）：在 `reply()` 里把 `reason` 写进 body 或响应头，这里的两条用例都会变红。

mod support;

use atm_domain::error::{
    Committed, DomainError, Envelope, ErrorCode, Fix, Problem, ProblemKind, ToolCall,
};
use atm_domain::principal::Principal;
use atm_http::mcp::tool_result;
use atm_http::reply;
use atm_service::quick::QuickCreateRequest;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;
use support::*;

fn representative() -> Vec<(DomainError, Committed, Fix)> {
    vec![
        (
            DomainError::invalid_argument(vec![
                Problem::new("items[0].title", ProblemKind::Missing),
                Problem::new("priority", ProblemKind::Enum).allowed(json!(["LOW", "HIGH"])),
            ]),
            Committed::No,
            Fix::Call {
                call: ToolCall {
                    name: "atm_task_create".into(),
                    arguments: json!({ "items": [{ "title": "补上标题" }] }),
                },
                why: "补上缺的参数".into(),
            },
        ),
        (
            DomainError::new(ErrorCode::VALIDATION_ERROR, "标题不能为空").detail("field", "title"),
            Committed::No,
            Fix::None,
        ),
        (
            DomainError::new(ErrorCode::VERSION_CONFLICT, "版本已变化：重新读取后再改")
                .detail("entity", "WORK_ITEM")
                .detail("expected", 3)
                .detail("actual", 4),
            Committed::No,
            Fix::Reread {
                call: ToolCall {
                    name: "atm_task_get".into(),
                    arguments: json!({ "task_key": "ATM-T-0001" }),
                },
                why: "先读最新版本".into(),
            },
        ),
        (
            DomainError::new(ErrorCode::PROJECT_DB_UNAVAILABLE, "项目在垃圾箱里")
                .detail("retryable", false)
                .committed(Committed::Yes),
            Committed::No,
            Fix::AskUser {
                message: "请用户在桌面端恢复项目".into(),
            },
        ),
        (
            DomainError::new(ErrorCode::STORE_BUSY, "库忙，稍后重试"),
            Committed::Unknown,
            Fix::Wait {
                retry_after_ms: 500,
                call: None,
            },
        ),
    ]
}

/// Agent HTTP 的实际应答：状态、全部响应头（按名字排好）与 body 的原样字节。
fn rest_reply(envelope: Envelope) -> String {
    let response = reply(envelope);
    let status = response.status().as_u16();
    let mut headers: Vec<String> = response
        .headers()
        .iter()
        .map(|(k, v)| format!("{k}: {}", String::from_utf8_lossy(v.as_bytes())))
        .collect();
    headers.sort();
    let body = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(axum::body::to_bytes(response.into_body(), usize::MAX))
        .unwrap();
    format!(
        "{status}\n{}\n\n{}",
        headers.join("\n"),
        String::from_utf8(body.to_vec()).unwrap()
    )
}

/// Agent 看到的两份输出：REST 的实际应答（状态、头、body），MCP 的整份 tools/call 结果
/// （`content[].text` 与 `structuredContent`）。
fn agent_bytes(e: DomainError, committed: Committed, fix: Fix) -> (String, String) {
    let envelope = Envelope::new(e, committed, None, fix);
    let rest = rest_reply(envelope.clone());
    let mcp = String::from_utf8(serde_json::to_vec(&tool_result(Err(envelope))).unwrap()).unwrap();
    (rest, mcp)
}

#[test]
fn the_ui_only_reason_never_changes_what_agents_receive() {
    for (error, committed, fix) in representative() {
        let plain = agent_bytes(error.clone(), committed, fix.clone());
        let with_reason = agent_bytes(error.clone().reason("TITLE_REQUIRED"), committed, fix);
        assert_eq!(plain.0, with_reason.0, "REST reply for {}", error.code);
        assert_eq!(plain.1, with_reason.1, "MCP result for {}", error.code);
        for bytes in [&with_reason.0, &with_reason.1] {
            assert!(!bytes.contains("TITLE_REQUIRED"), "{}: {bytes}", error.code);
        }
        // 比的是真东西：状态按码、带 Content-Type 与 body。
        let status = format!("{}\n", error.code.http_status());
        assert!(plain.0.starts_with(&status), "{}", plain.0);
        assert!(
            plain.0.contains("content-type: application/json"),
            "{}",
            plain.0
        );
        assert!(plain.0.contains(error.code.as_str()), "{}", plain.0);
    }
}

/// 整份原始应答（状态行、全部头、body）。
fn raw_post(port: u16, path: &str, body: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let req = format!(
        "POST {path} HTTP/1.1\r\nConnection: close\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {TOKEN}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    String::from_utf8(out).unwrap()
}

/// 真实请求走一遍：服务给这个错误写了子码（界面会拿到），经 Agent HTTP 监听器回来的字节里没有它。
#[test]
fn a_real_reasoned_error_reaches_agents_without_its_reason() {
    let w = world("reason-real-path");
    let bad = QuickCreateRequest {
        title: "顺手记一下".into(),
        note: None,
        due_date: Some("2026/01/01".into()),
        source_cwd: None,
        actor: Some("codex".into()),
    };
    let direct = w
        .svc
        .quick_create(&Principal::authenticated_agent(None), bad, "reason-direct")
        .unwrap_err();
    let reason = direct
        .reason
        .expect("the service tags this error for the UI");
    let body = json!({
        "title": "顺手记一下", "actor": "codex", "op_id": "reason-http", "due_date": "2026/01/01"
    });
    let raw = raw_post(w.port, "/api/v1/quick-tasks", &body.to_string());
    assert!(raw.starts_with("HTTP/1.1 422 "), "{raw}");
    let text = raw.split_once("\r\n\r\n").unwrap().1;
    let v: Value = serde_json::from_str(text).unwrap();
    assert_eq!(v["code"], direct.code.as_str(), "{raw}");
    assert_eq!(v["message"], direct.message.as_str(), "{raw}");
    assert!(!raw.contains(reason), "{raw}");
}

/// 信封仍然带着它（`ui-bridge` 从这里读）：只是不序列化。
#[test]
fn the_envelope_keeps_the_reason_for_the_ui_bridge() {
    let e = DomainError::new(ErrorCode::VALIDATION_ERROR, "x").reason("TITLE_REQUIRED");
    let envelope = Envelope::new(e, Committed::No, None, Fix::None);
    assert_eq!(envelope.reason, Some("TITLE_REQUIRED"));
}
