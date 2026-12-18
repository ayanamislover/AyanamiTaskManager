//! 守卫⑤（规格 §6.14 允许字段；ADR-020 §8；WI-02）的静态部分与使用记录。动态部分（含哨兵的输入触发每个错误
//! 分支与每种回执）在 `ui-bridge/tests/vault.rs`，经界面路由的完整输出验。
//!
//! - 密钥库服务里的错误只由 `vault::allowed::error` 构造：别处没有 `DomainError::new` 与 `.detail(`；
//! - 密钥库的界面路由不拼字符串（没有 `format!`），参数错误只回字段名；
//! - 使用记录的条目只收 ID：塞进名字或值，整次写入失败、什么都不留下。

mod support;

use atm_service::vault::audit::{self, Action, Entry, Outcome};
use std::path::{Path, PathBuf};
use support::*;

fn native() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// 去掉 `//` 注释与 `#[cfg(test)]` 之后的部分（单元测试可以随便写）。
fn production(text: &str) -> String {
    let body = text.split("#[cfg(test)]").next().unwrap_or_default();
    body.lines()
        .map(|l| l.split("//").next().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 违规的位置：`(文件, 模式)`。
fn violations(files: &[(String, String)], patterns: &[&str]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, text) in files {
        let code = production(text);
        for p in patterns {
            if code.contains(p) {
                out.push((name.clone(), (*p).to_owned()));
            }
        }
    }
    out
}

fn vault_sources() -> Vec<(String, String)> {
    let dir = native().join("service").join("src").join("vault");
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".rs") && name != "allowed.rs" {
            out.push((name, std::fs::read_to_string(e.path()).unwrap()));
        }
    }
    assert!(out.len() >= 7, "the scan found {} files", out.len());
    out
}

#[test]
fn vault_errors_are_built_only_from_allowed_fields() {
    let files = vault_sources();
    assert_eq!(
        violations(&files, &["DomainError::new", ".detail("]),
        Vec::<(String, String)>::new()
    );
    let ui = native().join("ui-bridge").join("src").join("vault.rs");
    let ui = vec![("vault.rs".to_owned(), std::fs::read_to_string(ui).unwrap())];
    assert_eq!(
        violations(&ui, &["format!", ".detail("]),
        Vec::<(String, String)>::new()
    );
    // 阳性对照：扫描器认得出违规（不是永远返回空）。
    let planted = vec![(
        "x.rs".to_owned(),
        "fn f() { DomainError::new(C, format!(\"{v}\")).detail(\"value\", v) }\n// DomainError::new in a comment\n"
            .to_owned(),
    )];
    assert_eq!(
        violations(&planted, &["DomainError::new", ".detail(", "format!"]).len(),
        3
    );
    assert_eq!(
        violations(
            &[(
                "y.rs".into(),
                "// DomainError::new\n#[cfg(test)]\nfn t() { x.detail(1) }".into()
            )],
            &["DomainError::new", ".detail("]
        ),
        Vec::<(String, String)>::new()
    );
}

#[test]
fn the_audit_log_takes_ids_only() {
    let w = world("vault-audit-ids");
    let svc = &w.svc;
    let at = "2026-12-11T00:00:00.000Z";
    let id = "01JFZ8M2Q4G7R5T6Y8V9W0X1V1".to_owned();
    let write = |ids: Vec<String>| {
        svc.store().write(move |tx| {
            audit::write(
                tx,
                "USER",
                at,
                &Entry {
                    action: Action::ItemReveal,
                    item_ids: &ids,
                    outcome: Outcome::Ok,
                },
            )
        })
    };
    for bad in ["DEPLOY_TOKEN", "tok-secret-value", ""] {
        assert!(write(vec![id.clone(), bad.to_owned()]).is_err(), "{bad:?}");
    }
    let rows = || -> i64 {
        svc.store()
            .read(|tx| tx.query_row("SELECT count(*) FROM vault_audit", [], |r| r.get(0)))
            .unwrap()
    };
    assert_eq!(rows(), 0, "a refused entry left a row");
    // 阳性对照：ID 照常写进去。
    write(vec![id]).unwrap();
    assert_eq!(rows(), 1);
}
