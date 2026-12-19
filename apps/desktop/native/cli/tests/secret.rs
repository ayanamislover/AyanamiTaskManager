//! `atm secret list / run`（ATM-D-805；规格 docs/secrets-vault.md §13）：真实服务 + 真实 atm.exe。
#![cfg(windows)]

mod support;

use atm_domain::principal::{Principal, UiSurface};
use atm_service::vault::items::NewItem;
use atm_vault::local::Kind;
use atm_vault::secret::SecretBytes;
use serde_json::{Value, json};
use support::*;

const SECRET: &str = "tok_cli-secret-0123456789";

fn user() -> Principal {
    Principal::trusted_ui(UiSurface::Tray)
}

fn add(w: &World, name: &str, kind: Kind, value: &[u8]) {
    w.svc
        .vault_create_item(
            &user(),
            NewItem {
                name: name.into(),
                kind,
                value: SecretBytes::new(value.to_vec()),
                note: Default::default(),
                sync: false,
            },
        )
        .unwrap();
}

fn secret_world(name: &str) -> World {
    let w = world(name);
    add(&w, "DEPLOY_TOKEN", Kind::Env, SECRET.as_bytes());
    add(&w, "other.key", Kind::Env, b"tok_other-secret-value");
    add(&w, "cert.bin", Kind::File, &[0xff, 0xfe, 0x00, 0x01]);
    w
}

fn uses(w: &World) -> Vec<(String, String, Option<String>, i64)> {
    w.svc
        .store()
        .read(|tx| {
            tx.prepare(
                "SELECT principal, result, grant_id, json_array_length(item_ids_json)
                 FROM vault_audit WHERE action = 'ITEM_USE' ORDER BY id",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()
        })
        .unwrap()
}

const ECHO: &[&str] = &[
    "powershell.exe",
    "-NoProfile",
    "-Command",
    "\"v=$env:DEPLOY_TOKEN o=$env:OTHER len=$($env:DEPLOY_TOKEN.Length)\"; exit 5",
];

fn run_args<'a>(project: &'a str, tail: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["secret", "run", "--project", project, "-e", "DEPLOY_TOKEN"];
    args.extend_from_slice(&["-e", "OTHER=other.key", "--"]);
    args.extend_from_slice(tail);
    args
}

#[test]
fn nothing_is_given_until_the_user_allows_the_project_and_after_it_is_revoked() {
    let w = secret_world("cli-secret-denied");
    let refused = |w: &World| {
        for args in [vec!["--json", "secret", "list", "--project", &w.project], {
            let mut a = vec!["--json"];
            a.extend(run_args(&w.project, ECHO));
            a
        }] {
            let r = w.atm(&args);
            assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
            let e = &r.json()["error"];
            assert_eq!(e["code"], "USER_AUTHORIZATION_REQUIRED", "{e}");
            assert_eq!(e["details"]["project"], w.project);
            assert_eq!(e["fix"]["kind"], "ask_user", "{e}");
            assert!(
                e["fix"]["message"].as_str().unwrap().contains("密钥库"),
                "{e}"
            );
            assert!(!r.stdout.contains(SECRET) && !r.stdout.contains("DEPLOY_TOKEN"));
        }
    };
    refused(&w);
    w.svc
        .vault_set_project_access(&user(), &w.project, true)
        .unwrap();
    assert_eq!(
        w.ok(&["secret", "list", "--project", &w.project])["project"],
        w.project
    );
    w.svc
        .vault_set_project_access(&user(), &w.project, false)
        .unwrap();
    refused(&w);
    assert!(uses(&w).is_empty());
    // Agent 自己不能授权。
    assert!(
        w.svc
            .vault_set_project_access(&w.agent(), &w.project, true)
            .is_err()
    );
}

#[test]
fn an_allowed_project_runs_commands_with_masked_secrets_and_every_use_is_recorded() {
    let w = secret_world("cli-secret-run");
    w.svc
        .vault_set_project_access(&user(), &w.project, true)
        .unwrap();
    // 文件条目（二进制）不能放进环境变量，不列。
    assert_eq!(
        w.ok(&["secret", "list", "--project", &w.project]),
        json!({"project": w.project, "names": ["DEPLOY_TOKEN", "other.key"]})
    );
    for n in 1..=2 {
        let r = w.atm(&run_args(&w.project, ECHO));
        assert_eq!(r.code, 5, "{}{}", r.stdout, r.stderr);
        assert_eq!(
            r.stdout.trim_end(),
            format!("v=[REDACTED] o=[REDACTED] len={}", SECRET.len()),
            "{}",
            r.stderr
        );
        assert_eq!(uses(&w).len(), n);
    }
    assert!(uses(&w).iter().all(|u| *u
        == (
            "AGENT".to_owned(),
            "OK".to_owned(),
            Some(w.project_id.clone()),
            2
        )));

    // 名字写错：说有哪些；一个都不给，也不算用过。
    let r = w.atm(&[
        "--json",
        "secret",
        "run",
        "--project",
        &w.project,
        "-e",
        "DEPLOY_TOKEN",
        "-e",
        "X=NO_SUCH",
        "--",
        "cmd.exe",
        "/c",
        "echo started",
    ]);
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
    let e: Value = r.json()["error"].clone();
    assert_eq!(e["details"]["item"], "NO_SUCH", "{e}");
    assert_eq!(
        e["details"]["available"],
        json!(["DEPLOY_TOKEN", "other.key"]),
        "{e}"
    );
    assert!(!r.stdout.contains("started"));
    assert_eq!(uses(&w).len(), 2);

    let r = w.atm(&[
        "secret",
        "run",
        "--project",
        &w.project,
        "-e",
        "X=NO_SUCH",
        "--",
        "cmd.exe",
    ]);
    assert!(
        r.stderr.contains("可用：DEPLOY_TOKEN, other.key"),
        "{}",
        r.stderr
    );
    let r = w.atm(&["secret", "list", "--project", &w.project]);
    assert_eq!(r.stdout, "DEPLOY_TOKEN\nother.key\n");

    // 命令不存在：127，不打印值。
    let r = w.atm(&run_args(&w.project, &["no-such-program-atm"]));
    assert_eq!(r.code, 127, "{}{}", r.stdout, r.stderr);
    assert!(!r.stderr.contains(SECRET));
}

#[test]
fn the_project_is_found_from_the_current_directory() {
    let w = secret_world("cli-secret-cwd");
    let repo = w.root.join("repo");
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    w.ok(&[
        "project", "create", "repo", "--name", "仓库", "--code", "REPO", "--mode", "solo",
    ]);
    w.svc
        .vault_set_project_access(&user(), "REPO", true)
        .unwrap();
    let at = |dir: &std::path::Path| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_atm"))
            .args(["--json", "secret", "list"])
            .current_dir(dir)
            .env("ATM3_DATA_DIR", &w.root)
            .env("LOCALAPPDATA", w.root.join("localappdata"))
            .env_remove("ATM_ENDPOINT")
            .env_remove("ATM_TOKEN")
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(at(&repo)["project"], "REPO");
    // 不属于任何项目的目录。
    let outside = at(std::path::Path::new(&std::env::var("SystemRoot").unwrap()));
    assert!(outside["error"]["code"].is_string(), "{outside}");
}

/// 命令的 stderr 写不出去（这里是只读句柄，同磁盘写满）：提示也写不出去，但不崩溃，退出码照旧（评审 r3）。
#[test]
fn an_unwritable_stderr_keeps_the_exit_code() {
    let w = secret_world("cli-secret-stderr");
    w.svc
        .vault_set_project_access(&user(), &w.project, true)
        .unwrap();
    for (code, expected) in [(0, 1), (6, 6)] {
        let script = format!("[Console]::Error.Write('x'); exit {code}");
        let readonly = std::fs::File::open(env!("CARGO_MANIFEST_PATH")).unwrap();
        let status = std::process::Command::new(env!("CARGO_BIN_EXE_atm"))
            .args(run_args(
                &w.project,
                &["powershell.exe", "-NoProfile", "-Command", &script],
            ))
            .env("ATM3_DATA_DIR", &w.root)
            .env("LOCALAPPDATA", w.root.join("localappdata"))
            .env_remove("ATM_ENDPOINT")
            .env_remove("ATM_TOKEN")
            .stdout(std::process::Stdio::null())
            .stderr(readonly)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(expected));
    }
}
