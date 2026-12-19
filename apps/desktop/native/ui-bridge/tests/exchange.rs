//! 界面的数据交换路由（W6c）：#27 导出、#110 来源列表、#111 预览、#112 导入。
//!
//! - 导出只有 User，写进 `N\exports`；格式不认识时 400 / 422。
//! - 列表只列 `N\exports` 里的 `.aytproj`；预览只读，什么都不写。
//! - 导入：项目包成为新项目（代码被占用时 409 带建议代码，代码按规则校验并转大写）；来源只能按文件名点名，
//!   路径、未知来源一律拒绝，包括 2.x 的导出目录与备份（ATM-D-806）；2.x 导出的包说明去哪里导。
//!   Agent 不能导出、不能导入。

mod support;

use atm_domain::error::ErrorCode;
use atm_service::exchange::ImportFrom;
use serde_json::{Value, json};
use sha2::Digest;
use std::fs;
use std::path::{Path, PathBuf};
use support::*;

fn listing(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn sha(b: &[u8]) -> String {
    sha2::Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

fn package_source(name: &str) -> Value {
    json!({"kind": "PACKAGE", "origin": "EXPORTS", "name": name})
}

#[test]
fn a_project_exports_and_imports_back_as_a_new_project() {
    let w = world("exchange-roundtrip");
    let code = w.project("Alpha", "ALPHA");
    let obj = w.objective(&code, "目标");
    let key = w.task(&code, &obj, "导出往返的任务");

    let out = w.ok("POST", "/api/v1/exports/ALPHA?format=aytproj", None, 200);
    assert_eq!(out["format"], "aytproj");
    assert_eq!(out["projectCode"], "ALPHA");
    let path = PathBuf::from(out["path"].as_str().unwrap());
    assert_eq!(path.parent().unwrap(), w.dir.join("exports"));
    assert_eq!(out["sha256"], sha(&fs::read(&path).unwrap()));
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    // 缺省格式是 aytproj（与 2.0 相同）；JSON、CSV 也在。
    let plain = w.ok("POST", "/api/v1/exports/ALPHA", None, 200);
    assert_eq!(plain["format"], "aytproj");
    for f in ["json", "csv"] {
        let v = w.ok(
            "POST",
            &format!("/api/v1/exports/ALPHA?format={f}"),
            None,
            200,
        );
        assert!(
            v["path"].as_str().unwrap().ends_with(&format!(".{f}")),
            "{v}"
        );
    }
    error(
        &w.call("POST", "/api/v1/exports/ALPHA?format=zip", None),
        400,
        "INVALID_ARGUMENT",
    );
    error(
        &w.call("POST", "/api/v1/exports/NOPE", None),
        404,
        "PROJECT_NOT_FOUND",
    );
    let denied = w.call_as(&agent(), "POST", "/api/v1/exports/ALPHA", None);
    assert_ne!(denied.status, 200, "{}", denied.body);
    // 服务层自己也拒绝 Agent（界面入口之外的调用方），在写任何文件之前（P-004）。
    let exports = listing(&w.dir.join("exports"));
    let e = w.svc.export_project(&agent(), "ALPHA", "csv").unwrap_err();
    assert_eq!(e.code, ErrorCode::USER_AUTHORIZATION_REQUIRED, "{e:?}");
    assert_eq!(listing(&w.dir.join("exports")), exports);

    // 列表：只有 .aytproj，JSON / CSV 不在。
    let list = w.get("/api/v1/imports/packages");
    let packages = list["packages"].as_array().unwrap();
    assert_eq!(packages.len(), 2, "{list}");
    assert!(
        packages
            .iter()
            .all(|p| p["origin"] == "EXPORTS" && p["name"].as_str().unwrap().ends_with(".aytproj"))
    );
    assert!(
        packages
            .iter()
            .any(|p| p["source"] == package_source(&name))
    );

    // 预览：只读。
    let projects_before = w.get("/api/v1/projects");
    let exports_before = listing(&w.dir.join("exports"));
    let seen = w.ok(
        "POST",
        "/api/v1/imports/packages/preview",
        Some(json!({"source": package_source(&name)})),
        200,
    );
    assert_eq!(seen["kind"], "PROJECT");
    assert_eq!(seen["formatVersion"], 2);
    assert_eq!(seen["project"]["code"], "ALPHA");
    assert_eq!(seen["codeTaken"], true);
    assert_eq!(seen["suggestedCode"], "ALPHA2");
    assert_eq!(seen["counts"]["work_items"], 1);
    assert_eq!(seen["source"], package_source(&name));
    assert_eq!(w.get("/api/v1/projects"), projects_before);
    assert_eq!(listing(&w.dir.join("exports")), exports_before);

    // 代码被占：409，带建议代码；代码不合规则：400。
    let taken = w.call(
        "POST",
        "/api/v1/imports/packages/apply",
        Some(json!({"source": package_source(&name)})),
    );
    error(&taken, 409, "PROJECT_CODE_CONFLICT");
    assert!(taken.body.to_string().contains("ALPHA2"), "{}", taken.body);
    error(
        &w.call(
            "POST",
            "/api/v1/imports/packages/apply",
            Some(json!({"source": package_source(&name), "code": "1bad"})),
        ),
        400,
        "INVALID_ARGUMENT",
    );
    // 来源只能按文件名点名。
    for bad in [
        json!({"kind": "PACKAGE", "origin": "EXPORTS", "name": format!("../exports/{name}")}),
        json!({"kind": "PACKAGE", "origin": "EXPORTS", "name": "x.json"}),
        json!({"kind": "PACKAGE", "origin": "ELSEWHERE", "name": name}),
        json!({"kind": "PACKAGE", "origin": "LEGACY_EXPORTS", "name": name}),
        json!({"kind": "LEGACY_BACKUP", "id": "LB-1"}),
        json!({"kind": "PATH", "path": path.to_string_lossy()}),
    ] {
        for route in ["preview", "apply"] {
            error(
                &w.call(
                    "POST",
                    &format!("/api/v1/imports/packages/{route}"),
                    Some(json!({"source": bad, "code": "ZED"})),
                ),
                400,
                "INVALID_ARGUMENT",
            );
        }
    }
    error(
        &w.call(
            "POST",
            "/api/v1/imports/packages/preview",
            Some(json!({"source": package_source("absent.aytproj")})),
        ),
        404,
        "NOT_FOUND",
    );
    let agent_apply = w.call_as(
        &agent(),
        "POST",
        "/api/v1/imports/packages/apply",
        Some(json!({"source": package_source(&name), "code": "ZED"})),
    );
    assert_ne!(agent_apply.status, 200, "{}", agent_apply.body);
    let from = ImportFrom::from_json(&package_source(&name)).unwrap();
    let e = w
        .svc
        .import_source(&agent(), &from, Some("ZED"))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::USER_AUTHORIZATION_REQUIRED, "{e:?}");
    // 列表与预览 Agent 也可以（import.preview 是 A+U），只读。
    assert!(w.svc.import_sources(&agent()).is_ok());
    assert_eq!(
        w.svc.preview_import_source(&agent(), &from).unwrap()["project"]["code"],
        "ALPHA"
    );
    assert_eq!(w.get("/api/v1/projects"), projects_before);

    // 导入：代码转大写；任务按新代码编号、内容相同。
    let got = w.ok(
        "POST",
        "/api/v1/imports/packages/apply",
        Some(json!({"source": package_source(&name), "code": "alpha-copy"})),
        200,
    );
    assert_eq!(got["kind"], "PROJECT");
    assert_eq!(got["code"], "ALPHA-COPY");
    assert_eq!(got["sourceCode"], "ALPHA");
    let copied = w.get(&format!(
        "/api/v1/projects/ALPHA-COPY/work-items/{}",
        key.replace("ALPHA-", "ALPHA-COPY-")
    ));
    let original = w.get(&format!("/api/v1/projects/ALPHA/work-items/{key}"));
    assert!(copied.to_string().contains("导出往返的任务"), "{copied}");
    assert_eq!(copied["title"], original["title"]);
    let codes: Vec<String> = w
        .get("/api/v1/projects")
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["code"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        codes.contains(&"ALPHA-COPY".to_string()) && codes.contains(&"ALPHA".to_string()),
        "{codes:?}"
    );
}

/// 2.x 导出的包放进了导出目录：预览与导入都说清要用哪个版本转。
#[test]
fn a_package_exported_by_2x_names_the_version_that_reads_it() {
    let w = world("exchange-from-2x");
    let exports = w.dir.join("exports");
    fs::create_dir_all(&exports).unwrap();
    let mut zip = zip::ZipWriter::new(fs::File::create(exports.join("old.aytproj")).unwrap());
    let db = b"2.x project database";
    for (name, body) in [
        ("project.sqlite", db.to_vec()),
        (
            "manifest.json",
            json!({
                "format": "ayanami-task-project", "formatVersion": 1, "applicationVersion": "2.0.0",
                "project": {"id": "P-LEG", "code": "LEG", "name": "Legacy"},
                "schemaVersion": 18, "createdAt": T0, "snapshotSha256": sha(db),
            })
            .to_string()
            .into_bytes(),
        ),
        (
            "SHA256SUMS.txt",
            format!("{}  project.sqlite\n", sha(db)).into_bytes(),
        ),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, &body).unwrap();
    }
    zip.finish().unwrap();
    for route in ["preview", "apply"] {
        let refused = w.call(
            "POST",
            &format!("/api/v1/imports/packages/{route}"),
            Some(json!({"source": package_source("old.aytproj")})),
        );
        error(&refused, 422, "BACKUP_MANIFEST_MISMATCH");
        let body = refused.body.to_string();
        assert!(
            body.contains("PACKAGE_FROM_2X")
                && body.contains(atm_store::publication::LAST_CONVERTING_VERSION),
            "{body}"
        );
    }
    assert!(w.get("/api/v1/projects").as_array().unwrap().is_empty());
}
