//! 读工具的 `outputSchema`（ATM-T-1205）。
//!
//! Code Mode 一类的客户端把工具当成带类型的函数：知道返回结构，脚本就不用先调一次看形状。
//! MCP 客户端会拿它严格校验 `structuredContent`，写错一个类型这个工具就用不了，所以这里**只声明、不要求**：
//! - 只写类型，不写 `required`：`field_mask`、`view`、预算截断都会让字段缺席；
//! - 不关 `additionalProperties`：没列出的字段照样合法；
//! - 可能为 null 的写成 `["string", "null"]`；
//! - 不和错误信封（`ok`、`code`、`committed`、`fix`、`details`、`state`）的顶层字段同名，出错时的
//!   `structuredContent` 也照样通过。
//!
//! 不用 `$ref`：有的客户端不解析引用。字节数另有预算（[`OUTPUT_BUDGET`]），不占入参的 U-7 预算。

use serde_json::{Value, json};

/// 一个 profile 里全部 `outputSchema` 的字节上限（与入参预算分开计，用户 2026-12-01 定）。
pub const OUTPUT_BUDGET: usize = 3_072;

fn t(kind: &str) -> Value {
    json!({ "type": kind })
}

fn nullable(kind: &str) -> Value {
    json!({ "type": [kind, "null"] })
}

fn strings() -> Value {
    json!({ "type": "array", "items": { "type": "string" } })
}

fn object(props: Value) -> Value {
    json!({ "type": "object", "properties": props })
}

/// 任务的一项：core / context / full 视图、跨项目列表（带 project）、对账视图（task_key 等）共用。
fn task() -> Value {
    object(json!({
        "key": t("string"),
        "task_key": t("string"),
        "project": t("string"),
        "title": t("string"),
        "status": t("string"),
        "phase": t("string"),
        "waiting_on": nullable("string"),
        "progress": t("number"),
        "version": t("integer"),
        "updated_at": t("string"),
        "acceptance": strings(),
        "assignee_agent_id": nullable("string"),
        "claimed_by_session_id": nullable("string"),
        "claim_lease_until": nullable("string"),
        "waiting_for": nullable("string"),
        "blocked_reason": nullable("string"),
        "description": t("string"),
        "classification": t("string"),
    }))
}

/// 工具名 → 它的 `outputSchema`；没有的工具不发布。
pub fn schema(tool: &str) -> Option<Value> {
    Some(match tool {
        "atm_task_list" => object(json!({
            "project": t("string"),
            "view": t("string"),
            "returned_count": t("integer"),
            "items": { "type": "array", "items": task() },
            "next_cursor": nullable("string"),
            "has_more": t("boolean"),
            "truncated": t("boolean"),
        })),
        "atm_task_get" => {
            let mut s = task();
            s["properties"]["recent_progress"] = json!({
                "type": "array",
                "items": object(json!({ "summary": t("string"), "created_at": t("string") })),
            });
            s
        }
        "atm_brief" => object(json!({
            "session_id": nullable("string"),
            "project": nullable("string"),
            "seq": t("integer"),
            "own": strings(),
            "next": strings(),
            "nextTitles": t("object"),
            "stale": t("array"),
            "currentTask": nullable("object"),
            "truncated": t("boolean"),
        })),
        _ => return None,
    })
}
