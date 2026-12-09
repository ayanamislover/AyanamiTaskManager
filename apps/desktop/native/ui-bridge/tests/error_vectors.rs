//! ADR-018 第 3 节第 7 条：界面错误信封的真实样本，交给 TS 侧核对「桥应答 → 客户端 → 中英文渲染」。
//!
//! 覆盖两条 reply 路径：工具处理器的信封（`envelope_reply`，逐项问题在 `details.issues`）与服务错误
//! （`domain_reply`，字段在 `details.field`），以及 ui-bridge 自己的界面专有码。`request_id` 带进程号，
//! 写进向量前换成固定值。`ATM_UI_ERROR_VECTORS_BLESS=1` 重写向量文件；平时逐字比对。

mod support;

use serde_json::{Value, json};
use support::*;

const VECTORS: &str = "tests/data/ui-error-vectors.json";

fn sample(name: &str, reply: atm_ui_bridge::Reply) -> Value {
    let mut body = reply.body;
    assert!(body.get("error").is_some(), "{name}: not an error: {body}");
    body["request_id"] = json!("ui-test");
    json!({ "name": name, "status": reply.status, "body": body })
}

#[test]
fn ui_error_envelopes_match_the_vectors() {
    let w = world("error-vectors");
    let code = w.project("错误样本", "ERRV");
    let samples = vec![
        // 工具处理器的路径：缺标题的建任务请求。
        sample(
            "tool-envelope-issues",
            w.call(
                "POST",
                &format!("/api/v1/projects/{code}/ui/work-items"),
                Some(json!({ "opId": "bad-1", "items": [{ "clientRef": "a", "type": "TASK" }] })),
            ),
        ),
        // 服务错误的路径：设置值越界（VALIDATION_ERROR + details.field）。
        sample(
            "domain-field",
            w.call(
                "PUT",
                "/api/v1/settings/recovery.sessionTimeoutMinutes",
                Some(json!({ "value": 0 })),
            ),
        ),
        // 服务错误的路径：找不到项目。
        sample(
            "domain-not-found",
            w.call("GET", "/api/v1/projects/NOPE/ui/work-items", None),
        ),
        // ui-bridge 自己的界面专有码：这个宿主没有启用派单（子码 NOT_ENABLED）。
        sample(
            "ui-only-code",
            w.call("GET", "/api/v1/dispatch/status", None),
        ),
        // 服务错误的路径：找不到知识条目（NOT_FOUND + details.entity，界面按对象类别说）。
        sample(
            "domain-entity-not-found",
            w.call("GET", "/api/v1/knowledge/NOPE", None),
        ),
        // 服务错误的路径：通用码带子码（只有垃圾箱里的项目能永久删除）。
        sample(
            "domain-lifecycle-reason",
            w.call(
                "POST",
                &format!("/api/v1/projects/{code}/purge"),
                Some(json!({ "confirmCode": code, "expectedVersion": 0 })),
            ),
        ),
        // 服务错误的路径：版本冲突（一码一义的领域码，英文只按码取）。
        sample(
            "domain-version-conflict",
            w.call(
                "PUT",
                "/api/v1/settings/recovery.sessionTimeoutMinutes",
                Some(json!({ "value": 30, "expectedVersion": 99 })),
            ),
        ),
    ];
    let text = serde_json::to_string_pretty(&Value::Array(samples)).unwrap() + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("ATM_UI_ERROR_VECTORS_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
    }
    let stored = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        stored.replace("\r\n", "\n"),
        text,
        "{VECTORS} is stale; rerun with ATM_UI_ERROR_VECTORS_BLESS=1"
    );
}
