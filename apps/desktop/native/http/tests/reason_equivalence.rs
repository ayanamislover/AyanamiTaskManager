//! ADR-018 第 3 节第 6 条：只给界面的子码 `DomainError::reason` 不改变 Agent 拿到的任何字节。
//!
//! 一组有代表性的错误（带与不带逐项问题、已提交、带可执行的 fix、带 details）分别经 Agent HTTP 的应答体
//! （[`atm_http::reply`] 用的序列化）与 MCP `tools/call` 的结果（`content[].text` 与 `structuredContent`）输出，
//! 带 `reason` 与不带 `reason` 的两份必须逐字节相等。

use atm_domain::error::{
    Committed, DomainError, Envelope, ErrorCode, Fix, Problem, ProblemKind, ToolCall,
};
use atm_http::mcp::tool_result;
use serde_json::json;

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

/// Agent 看到的三份输出：REST 应答体、MCP 的 `content[].text` 与 `structuredContent`（整份 tools/call 结果）。
fn agent_bytes(e: DomainError, committed: Committed, fix: Fix) -> (Vec<u8>, Vec<u8>) {
    let envelope = Envelope::new(e, committed, None, fix);
    let rest = serde_json::to_vec(&envelope).unwrap();
    let mcp = serde_json::to_vec(&tool_result(Err(envelope))).unwrap();
    (rest, mcp)
}

#[test]
fn the_ui_only_reason_never_changes_what_agents_receive() {
    for (error, committed, fix) in representative() {
        let plain = agent_bytes(error.clone(), committed, fix.clone());
        let with_reason = agent_bytes(error.clone().reason("TITLE_REQUIRED"), committed, fix);
        assert_eq!(
            String::from_utf8_lossy(&plain.0),
            String::from_utf8_lossy(&with_reason.0),
            "REST body for {}",
            error.code
        );
        assert_eq!(
            String::from_utf8_lossy(&plain.1),
            String::from_utf8_lossy(&with_reason.1),
            "MCP result for {}",
            error.code
        );
        assert!(
            !String::from_utf8_lossy(&with_reason.1).contains("TITLE_REQUIRED"),
            "{}",
            error.code
        );
    }
}

/// 信封仍然带着它（`ui-bridge` 从这里读）：只是不序列化。
#[test]
fn the_envelope_keeps_the_reason_for_the_ui_bridge() {
    let e = DomainError::new(ErrorCode::VALIDATION_ERROR, "x").reason("TITLE_REQUIRED");
    let envelope = Envelope::new(e, Committed::No, None, Fix::None);
    assert_eq!(envelope.reason, Some("TITLE_REQUIRED"));
}
