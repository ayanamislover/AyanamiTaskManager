//! ADR-018 第 3、4 节：只给界面的翻译元数据经 ui-bridge 到界面，界面目录逐一有文字。
//!
//! - 导入预览：界面应答的 `warningCodes` 与 `warnings` 一一对应（Agent HTTP 的字节不变见 `http/tests/import_preview.rs`）；
//! - 通用码的子码：真实的服务错误经界面信封带出 `error.reason`；功能没启用、正在启动等界面专有码也带；
//! - 目录守卫：Rust 里写下的每个子码、派单的每个错误码与结束原因码、每种导入警告，都在界面的英文目录
//!   （`packages/ui/src/i18n/en/errors.ts`）或显示码清单（`error-codes.ts`）里。漏了界面只能显示兜底文字。

mod support;

use serde_json::json;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use support::*;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..")
}

fn native() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn en_errors() -> String {
    read(&repo().join("packages/ui/src/i18n/en/errors.ts"))
}

/// `name: {` 开始、到同一缩进的 `}` 结束的那一块里的键（目录对象的一层）。
fn block_keys(text: &str, opener: &str) -> BTreeSet<String> {
    let start = text
        .find(opener)
        .unwrap_or_else(|| panic!("{opener} not found"));
    let indent = text[..start].rsplit('\n').next().unwrap_or("").len();
    let close = format!("\n{}}}", " ".repeat(indent));
    let body = &text[start + opener.len()..];
    let body = &body[..body.find(&close).expect("block end")];
    body.lines()
        .filter_map(|l| {
            let l = l.trim();
            let key = l.split(':').next()?;
            (key.len() > 1
                && key
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
            .then(|| key.to_owned())
        })
        .collect()
}

#[test]
fn the_ui_preview_names_each_warning_by_code() {
    let w = world("i18n-preview");
    let code = w.project("预览", "PRV");
    let cases = [
        (
            "- [ ] 先做这个\n\n# 目标\n\n- [ ] 第二步\n",
            vec!["TASKS_BEFORE_FIRST_HEADING"],
        ),
        ("随便写的一段说明\n", vec!["NO_STRUCTURE"]),
        ("# 计划\n\n- [ ] 第一步\n", vec![]),
    ];
    for (content, expected) in cases {
        let v = w.ok(
            "POST",
            "/api/v1/imports/agenttask-md/preview",
            Some(json!({ "project": code, "content": content })),
            200,
        );
        let codes: Vec<&str> = v["warningCodes"]
            .as_array()
            .unwrap_or_else(|| panic!("no warningCodes: {v}"))
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        assert_eq!(codes, expected, "{v}");
        let warnings = v["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), codes.len(), "{v}");
        for (text, code) in warnings.iter().zip(&codes) {
            let parsed = match *code {
                "TASKS_BEFORE_FIRST_HEADING" => {
                    atm_service::work::ImportWarning::TasksBeforeFirstHeading
                }
                _ => atm_service::work::ImportWarning::NoStructure,
            };
            assert_eq!(text, parsed.text(), "{v}");
        }
    }
}

#[test]
fn real_service_errors_carry_their_reason_to_the_ui() {
    let w = world("i18n-reasons");
    let r = w.call(
        "PUT",
        "/api/v1/settings/recovery.sessionTimeoutMinutes",
        Some(json!({ "value": 0 })),
    );
    error(&r, 422, "VALIDATION_ERROR");
    assert_eq!(r.body["error"]["reason"], "SESSION_TIMEOUT_RANGE");
    let r = w.call(
        "POST",
        "/api/v1/projects",
        Some(json!({ "name": "", "code": "EMPTY" })),
    );
    error(&r, 422, "VALIDATION_ERROR");
    assert_eq!(r.body["error"]["reason"], "PROJECT_NAME_LENGTH");
    // 功能没启用（界面专有码）。
    let r = w.call("GET", "/api/v1/sync/status", None);
    error(&r, 404, "SYNC_UNAVAILABLE");
    assert_eq!(r.body["error"]["reason"], "NOT_ENABLED");
    // 一码一义的错误不带子码。
    let r = w.call("GET", "/api/v1/projects/NOPE/ui/work-items", None);
    assert!(r.body["error"].get("reason").is_none(), "{}", r.body);
}

/// 源码里 `#[cfg(test)]` 之前的部分（测试模块里的子码只是样例）。
fn production(text: &str) -> &str {
    text.split("#[cfg(test)]").next().unwrap_or(text)
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// `.reason("X")` 与 `reason: "X"` 里写死的子码。
fn literal_reasons(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for marker in [".reason(\"", "reason: \""] {
        let mut rest = text;
        while let Some(at) = rest.find(marker) {
            rest = &rest[at + marker.len()..];
            let end = rest.find('"').unwrap();
            let value = &rest[..end];
            if !value.is_empty()
                && value
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            {
                out.insert(value.to_owned());
            }
        }
    }
    out
}

/// 子码出现在界面英文目录里：`reasonTexts` 的键，或按码分派的 `REASON:` 键。
fn english_mentions(text: &str, reason: &str) -> bool {
    text.contains(&format!("  {reason}:"))
}

#[test]
fn every_reason_written_in_rust_has_english_in_the_ui_catalog() {
    let mut files = Vec::new();
    for krate in [
        "service",
        "sync",
        "dispatch",
        "ui-bridge",
        "domain",
        "store",
    ] {
        rust_files(&native().join(krate).join("src"), &mut files);
    }
    let mut reasons = BTreeSet::new();
    for f in &files {
        reasons.extend(literal_reasons(production(&read(f))));
    }
    // 同步密钥的子码由 `SecretError::reason()` 给出（`.reason(e.reason())`）。
    for e in [
        atm_sync::secrets::SecretError::Unavailable,
        atm_sync::secrets::SecretError::Protect,
        atm_sync::secrets::SecretError::Io(std::io::Error::other("x")),
        atm_sync::secrets::SecretError::Unreadable("x".into()),
    ] {
        reasons.insert(e.reason().to_owned());
    }
    // 扫描真的扫到了东西（扫描根写错时不会永远是绿的）。
    for known in [
        "SESSION_TIMEOUT_RANGE",
        "PURGE_NOT_IN_TRASH",
        "FIELD_TOO_LONG",
        "NOT_ENABLED",
        "START_FAILED",
        "TOKEN_FORMAT",
    ] {
        assert!(reasons.contains(known), "scan missed {known}: {reasons:?}");
    }
    assert!(reasons.len() >= 30, "{reasons:?}");
    let en = en_errors();
    let missing: Vec<&String> = reasons
        .iter()
        .filter(|r| !english_mentions(&en, r))
        .collect();
    assert!(
        missing.is_empty(),
        "reasons without English in packages/ui/src/i18n/en/errors.ts: {missing:?}"
    );
}

#[test]
fn the_reason_guard_notices_a_missing_entry() {
    let en = en_errors();
    assert!(english_mentions(&en, "SESSION_TIMEOUT_RANGE"));
    let without = en.replace("  SESSION_TIMEOUT_RANGE:", "  // removed:");
    assert!(!english_mentions(&without, "SESSION_TIMEOUT_RANGE"));
    assert_eq!(
        literal_reasons("x.reason(\"A_B\"); y { reason: \"C\" }; z.reason(r)"),
        BTreeSet::from(["A_B".to_owned(), "C".to_owned()])
    );
    assert!(
        literal_reasons(production(
            "a.reason(\"KEEP\");\n#[cfg(test)]\nb.reason(\"TEST_ONLY\");"
        ))
        .contains("KEEP")
    );
    assert!(
        !literal_reasons(production(
            "a.reason(\"KEEP\");\n#[cfg(test)]\nb.reason(\"TEST_ONLY\");"
        ))
        .contains("TEST_ONLY")
    );
}

#[test]
fn dispatch_and_unavailable_codes_are_display_codes() {
    let text = read(&repo().join("packages/ui/src/i18n/error-codes.ts"));
    let body = text
        .split("export const UI_ONLY_ERROR_CODES = [")
        .nth(1)
        .expect("UI_ONLY_ERROR_CODES")
        .split("] as const;")
        .next()
        .unwrap();
    let listed: BTreeSet<&str> = body
        .lines()
        .map(|l| l.trim())
        .filter(|l| l.starts_with('"'))
        .map(|l| l.trim_end_matches(',').trim_matches('"'))
        .collect();
    let mut wanted: Vec<&str> = atm_dispatch::errors::Code::ALL
        .iter()
        .map(|c| c.as_str())
        .collect();
    wanted.extend([
        "SYNC_STARTING",
        "DISPATCH_STARTING",
        "SYNC_UNAVAILABLE",
        "DISPATCH_UNAVAILABLE",
    ]);
    for code in wanted {
        assert!(
            listed.contains(code),
            "{code} missing from UI_ONLY_ERROR_CODES"
        );
    }
}

#[test]
fn dispatch_failures_and_import_warnings_have_catalog_entries() {
    let en = en_errors();
    let runs = block_keys(&en, "dispatchRun: {");
    let wanted: BTreeSet<String> = atm_dispatch::failure::CODES
        .iter()
        .map(|c| (*c).to_owned())
        .collect();
    assert_eq!(
        runs, wanted,
        "dispatchRun keys vs atm_dispatch::failure::CODES"
    );
    let warnings = block_keys(&en, "importWarning: {");
    let wanted: BTreeSet<String> = [
        atm_service::work::ImportWarning::TasksBeforeFirstHeading,
        atm_service::work::ImportWarning::NoStructure,
    ]
    .iter()
    .map(|w| w.code().to_owned())
    .collect();
    assert_eq!(warnings, wanted, "importWarning keys");
}
