//! ADR-018 第 4 节：导入预览的界面应答多了 `warningCodes`，Agent HTTP（路由 25，CLI `import --preview` 走它）
//! 的应答一个字节都不变。
//!
//! 向量是改动前用同样的请求录下的 Agent HTTP 应答（状态、Content-Type 与完整 body）。带警告的两种
//! （首个标题前有任务、未识别到标题）与不带警告的各一份。`ATM_AGENT_IMPORT_VECTORS_BLESS=1` 重写；平时逐字节比对。

mod support;

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;
use support::*;

const VECTORS: &str = "tests/data/agent-import-preview-vectors.json";

/// 三种内容：首个一级标题前有任务；没有标题也没有 checkbox；结构完整、没有警告。
const CASES: &[(&str, &str)] = &[
    (
        "tasks-before-first-heading",
        "- [ ] 先做这个\n\n# 目标\n\n- [ ] 第二步\n",
    ),
    ("no-structure", "随便写的一段说明\n另一行\n"),
    (
        "no-warnings",
        "# 计划\n\n## 第一阶段\n\n- [ ] 第一步\n- [x] 已完成\n\n### 备注\n普通文字\n",
    ),
];

/// 原始 HTTP：状态、Content-Type 与 body 的原样字节。
fn raw_post(port: u16, path: &str, body: &str) -> (u16, String, String) {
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

#[test]
fn the_agent_import_preview_is_byte_for_byte_unchanged() {
    let w = world("import-preview-vectors");
    let mut samples = Vec::new();
    for (name, content) in CASES {
        let request =
            json!({ "project": w.project, "content": content, "sourceName": "agenttask.md" });
        let (status, content_type, body) = raw_post(
            w.port,
            "/api/v1/imports/agenttask-md/preview",
            &request.to_string(),
        );
        assert_eq!(status, 200, "{name}: {body}");
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert!(parsed.get("warningCodes").is_none(), "{name}: {body}");
        samples.push(json!({
            "name": name,
            "status": status,
            "contentType": content_type,
            "body": body,
        }));
    }
    let text = serde_json::to_string_pretty(&Value::Array(samples)).unwrap() + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(VECTORS);
    if std::env::var_os("ATM_AGENT_IMPORT_VECTORS_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
    }
    let stored = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        stored.replace("\r\n", "\n"),
        text,
        "{VECTORS} is stale; rerun with ATM_AGENT_IMPORT_VECTORS_BLESS=1 only if the Agent output is meant to change"
    );
}
