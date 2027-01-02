//! `atm secret list / run`（ATM-D-805；规格 docs/secrets-vault.md §13）：真实服务 + 真实 atm.exe。

mod support;

use atm_domain::principal::{Principal, UiSurface};
use atm_service::vault::access::Scope;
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
                group: String::new(),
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

/// 打印两个变量与第一个的长度，退出码 5。
#[cfg(windows)]
const ECHO: &[&str] = &[
    "powershell.exe",
    "-NoProfile",
    "-Command",
    "\"v=$env:DEPLOY_TOKEN o=$env:OTHER len=$($env:DEPLOY_TOKEN.Length)\"; exit 5",
];
#[cfg(not(windows))]
const ECHO: &[&str] = &[
    "sh",
    "-c",
    "echo \"v=$DEPLOY_TOKEN o=$OTHER len=${#DEPLOY_TOKEN}\"; exit 5",
];

/// 系统的 shell 与「跑这一句」的开关。
const SHELL: [&str; 2] = if cfg!(windows) {
    ["cmd.exe", "/c"]
} else {
    ["sh", "-c"]
};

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
        .vault_set_project_access(&user(), &w.project, Some(Scope::Keep))
        .unwrap();
    assert_eq!(
        w.ok(&["secret", "list", "--project", &w.project])["project"],
        w.project
    );
    w.svc
        .vault_set_project_access(&user(), &w.project, None)
        .unwrap();
    refused(&w);
    assert!(uses(&w).is_empty());
    // Agent 自己不能授权。
    assert!(
        w.svc
            .vault_set_project_access(&w.agent(), &w.project, Some(Scope::Keep))
            .is_err()
    );
}

#[test]
fn an_allowed_project_runs_commands_with_masked_secrets_and_every_use_is_recorded() {
    let w = secret_world("cli-secret-run");
    w.svc
        .vault_set_project_access(&user(), &w.project, Some(Scope::Keep))
        .unwrap();
    // 文件条目（二进制）不能放进环境变量，不列。
    assert_eq!(
        w.ok(&["secret", "list", "--project", &w.project]),
        json!({"project": w.project, "names": ["DEPLOY_TOKEN", "other.key"], "groups": {}})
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
        SHELL[0],
        SHELL[1],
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
        SHELL[0],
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
        .vault_set_project_access(&user(), "REPO", Some(Scope::Keep))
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
    let outside = at(std::path::Path::new(if cfg!(windows) {
        r"C:\Windows"
    } else {
        "/usr"
    }));
    assert!(outside["error"]["code"].is_string(), "{outside}");
}

/// 命令的 stderr 写不出去（这里是只读句柄，同磁盘写满）：提示也写不出去，但不崩溃，退出码照旧（评审 r3）。
#[test]
fn an_unwritable_stderr_keeps_the_exit_code() {
    let w = secret_world("cli-secret-stderr");
    w.svc
        .vault_set_project_access(&user(), &w.project, Some(Scope::Keep))
        .unwrap();
    for (code, expected) in [(0, 1), (6, 6)] {
        let (shell, script): (&[&str], _) = if cfg!(windows) {
            (
                &["powershell.exe", "-NoProfile", "-Command"],
                format!("[Console]::Error.Write('x'); exit {code}"),
            )
        } else {
            (&["sh", "-c"], format!("printf x >&2; exit {code}"))
        };
        let mut tail = shell.to_vec();
        tail.push(&script);
        let readonly = std::fs::File::open(env!("CARGO_MANIFEST_PATH")).unwrap();
        let status = std::process::Command::new(env!("CARGO_BIN_EXE_atm"))
            .args(run_args(&w.project, &tail))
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

/// 没有 Job 的系统上：被信号结束的命令照 shell 的习惯报 128 加信号号；留在后台、还占着输出的子进程不拖住命令。
#[cfg(not(windows))]
#[test]
fn a_signal_is_reported_and_a_background_child_does_not_hold_the_command() {
    let w = secret_world("cli-secret-signals");
    w.svc
        .vault_set_project_access(&user(), &w.project, Some(Scope::Keep))
        .unwrap();
    let r = w.atm(&run_args(&w.project, &["sh", "-c", "kill -TERM $$"]));
    assert_eq!(r.code, 128 + 15, "{}{}", r.stdout, r.stderr);

    // 最后一截恰好是密钥的开头、又没换行：遮罩器扣着它等下文，收尾时要交出来。
    let started = std::time::Instant::now();
    let r = w.atm(&run_args(
        &w.project,
        &[
            "sh",
            "-c",
            "sleep 20 & echo \"v=$DEPLOY_TOKEN\"; printf 'tok_cli-sec'; printf tok >&2; exit 3",
        ],
    ));
    assert_eq!(
        (r.code, r.stdout.as_str(), r.stderr.as_str()),
        (3, "v=[REDACTED]\ntok_cli-sec", "tok")
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(15));
}

/// 同一个目录里给 Windows 准备的那份（`gradlew.bat`）不能顶替写明的那一个。
#[cfg(not(windows))]
#[test]
fn the_program_that_was_named_is_the_one_that_runs() {
    use std::os::unix::fs::PermissionsExt;
    let w = secret_world("cli-secret-wrapper");
    w.svc
        .vault_set_project_access(&user(), &w.project, Some(Scope::Keep))
        .unwrap();
    for (name, text) in [
        ("gradlew", "unix $1"),
        ("gradlew.bat", "windows"),
        ("gradlew.cmd", "windows"),
    ] {
        let file = w.root.join(name);
        std::fs::write(&file, format!("#!/bin/sh\necho \"{text}\"\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (code, text) = atm_with(
        &w,
        &run_args(&w.project, &["./gradlew", "build"]),
        None,
        &[],
    );
    assert_eq!((code, text.as_str()), (0, "unix build\n"));
}

/// 起 atm.exe，`input` 从标准输入给（`None` 是空的标准输入）；`env` 是多出来的环境变量。
fn atm_with(w: &World, args: &[&str], input: Option<&[u8]>, env: &[(&str, &str)]) -> (i32, String) {
    use std::io::Write;
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_atm"))
        .args(args)
        .current_dir(&w.root)
        .env("ATM_LANG", "zh-CN")
        .env("ATM3_DATA_DIR", &w.root)
        .env("LOCALAPPDATA", w.root.join("localappdata"))
        .env_remove("ATM_ENDPOINT")
        .env_remove("ATM_TOKEN")
        .envs(env.iter().copied())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let _ = stdin.write_all(input.unwrap_or_default());
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap(), text.into_owned())
}

/// 取回 `name` 的值（项目已获准）。
fn stored(w: &World, name: &str) -> String {
    let selector = atm_service::session::ProjectSelector {
        code: Some(w.project.clone()),
        ..Default::default()
    };
    let got = w
        .svc
        .vault_use_items(&w.agent(), selector, vec![name.into()], None)
        .unwrap();
    got["values"][name].as_str().unwrap().to_owned()
}

/// `secret set`（ATM-D-807）：没授权的项目也能存新的；值来自文件、变量、标准输入，不出现在输出与库文件里。
#[test]
fn an_agent_saves_new_secrets_without_asking_the_user() {
    let w = secret_world("cli-secret-set");
    let file = |name: &str, bytes: &[u8]| {
        let path = w.root.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let props = file(
        "keystore.properties",
        b"alias=atm\r\nstorePassword=tok_set-prop=1\r\n",
    );
    let key = file("key.pem", b"-----BEGIN\ntok_set-pem\n");
    let jks = file("a.jks", &[0xff, 0xfe, 0x00, 0x01]);
    let env = [("FROM_ENV", "tok_set-env\r\n")];
    for (args, input) in [
        (
            vec!["S_PROP", "--from-file", &props, "--key", "storePassword"],
            None,
        ),
        (vec!["S_PEM", "--from-file", &key], None),
        (vec!["S_JKS", "--from-file", &jks, "--base64"], None),
        (vec!["S_ENV", "--from-env", "FROM_ENV"], None),
        (vec!["S_STDIN"], Some(&b"tok_set-stdin\r\n"[..])),
    ] {
        let name = args[0];
        let mut all = vec!["secret", "set", "--project", &w.project];
        all.extend(&args);
        let (code, text) = atm_with(&w, &all, input, &env);
        assert_eq!(
            (code, text.trim_end()),
            (0, format!("已存进密钥库：{name}").as_str())
        );
    }
    let (code, text) = atm_with(
        &w,
        &[
            "--json",
            "secret",
            "set",
            "S_OUTSIDE",
            "--project",
            "NO_SUCH",
        ],
        Some(b"tok_set-x"),
        &[],
    );
    assert_eq!(
        (code, text.trim_end()),
        (0, r#"{"name":"S_OUTSIDE","replaced":false}"#)
    );

    // 使用记录：是 Agent 存的、在哪个项目里。
    let rows: Vec<(String, Option<String>, Option<String>)> = w
        .svc
        .store()
        .read(|tx| {
            tx.prepare(
                "SELECT principal, agent_id, grant_id FROM vault_audit
                 WHERE action = 'ITEM_CREATE' AND principal <> 'USER' ORDER BY id",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()
        })
        .unwrap();
    assert_eq!(rows.len(), 6);
    assert!(rows.iter().all(|r| r.0 == "AGENT" && r.1.is_some()));
    assert!(
        rows[..5]
            .iter()
            .all(|r| r.2.as_deref() == Some(&w.project_id))
    );
    assert_eq!(rows[5].2, None);

    // 存了不等于能读：取用仍要用户授权这个项目。
    let r = w.atm(&["secret", "list", "--project", &w.project]);
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    w.svc
        .vault_set_project_access(&user(), &w.project, Some(Scope::Keep))
        .unwrap();
    assert_eq!(stored(&w, "S_PROP"), "tok_set-prop=1");
    assert_eq!(stored(&w, "S_PEM"), "-----BEGIN\ntok_set-pem\n");
    assert_eq!(stored(&w, "S_JKS"), "//4AAQ==");
    assert_eq!(stored(&w, "S_ENV"), "tok_set-env");
    assert_eq!(stored(&w, "S_STDIN"), "tok_set-stdin");

    // 库文件（含 WAL）里没有明文。
    for name in ["atm.sqlite", "atm.sqlite-wal"] {
        let bytes = std::fs::read(w.root.join("data").join(name)).unwrap();
        assert!(!bytes.windows(8).any(|b| b == b"tok_set-"), "{name}");
    }
}

/// 覆盖旧值：要写明 `--replace`，而且项目已获准取用；旧值进历史。
#[test]
fn replacing_a_secret_needs_the_flag_and_an_allowed_project() {
    let w = secret_world("cli-secret-replace");
    let set = |more: &[&str]| {
        let mut args = vec![
            "--json",
            "secret",
            "set",
            "DEPLOY_TOKEN",
            "--project",
            &w.project,
        ];
        args.extend(more);
        let (code, text) = atm_with(&w, &args, Some(b"tok_new-value"), &[]);
        assert!(!text.contains("tok_new"), "{text}");
        (code, serde_json::from_str::<Value>(&text).unwrap())
    };
    let history = || -> i64 {
        w.svc
            .store()
            .read(|tx| tx.query_row("SELECT count(*) FROM vault_item_history", [], |r| r.get(0)))
            .unwrap()
    };
    // 没写 --replace：告诉 Agent 加上它，不是让它去问用户。
    let (code, v) = set(&[]);
    assert_eq!(
        (code, &v["error"]["fix"]["param"]),
        (1, &json!("replace")),
        "{v}"
    );
    let (code, v) = set(&["--replace"]);
    assert_eq!(
        (code, &v["error"]["code"]),
        (3, &json!("USER_AUTHORIZATION_REQUIRED")),
        "{v}"
    );
    assert_eq!(history(), 0);
    w.svc
        .vault_set_project_access(&user(), &w.project, Some(Scope::Keep))
        .unwrap();
    assert_eq!(stored(&w, "DEPLOY_TOKEN"), SECRET);
    let (code, v) = set(&["--replace"]);
    assert_eq!(
        (code, v),
        (0, json!({"name": "DEPLOY_TOKEN", "replaced": true}))
    );
    assert_eq!(
        (stored(&w, "DEPLOY_TOKEN").as_str(), history()),
        ("tok_new-value", 1)
    );
}

fn id_of(w: &World, name: &str) -> String {
    let items = w.svc.vault_list_items(&user()).unwrap();
    let item = items.iter().find(|i| i["name"] == name).unwrap();
    item["id"].as_str().unwrap().to_owned()
}

/// 限定范围的项目（ATM-D-810）：没选中的密钥列不出、取不到、换不掉、移不动，报错里也没有别的名字；它自己新存的进范围。
#[test]
fn a_limited_project_sees_only_the_chosen_secrets_and_the_ones_it_saves() {
    let w = secret_world("cli-secret-scope");
    let allow = |scope| {
        w.svc
            .vault_set_project_access(&user(), &w.project, scope)
            .unwrap()
    };
    let names = || w.ok(&["secret", "list", "--project", &w.project])["names"].clone();
    allow(Some(Scope::Selected {
        items: vec![id_of(&w, "DEPLOY_TOKEN")],
        groups: vec![],
    }));
    assert_eq!(names(), json!(["DEPLOY_TOKEN"]));
    assert_eq!(stored(&w, "DEPLOY_TOKEN"), SECRET);

    let json = |args: &[&str]| {
        let mut all = vec!["--json", "secret"];
        all.extend(args);
        all.extend(["--project", &w.project]);
        let (code, text) = atm_with(&w, &all, Some(b"tok_mine"), &[]);
        (code, serde_json::from_str::<Value>(&text).unwrap())
    };
    let r = w.atm(&[
        "--json",
        "secret",
        "run",
        "--project",
        &w.project,
        "-e",
        "OTHER=other.key",
        "--",
        SHELL[0],
        SHELL[1],
        "exit 0",
    ]);
    let e = &r.json()["error"];
    assert_eq!((r.code, &e["code"]), (1, &json!("INVALID_ARGUMENT")), "{e}");
    assert_eq!(e["details"]["available"], json!(["DEPLOY_TOKEN"]), "{e}");
    let (code, v) = json(&["set", "other.key", "--replace"]);
    assert_eq!(
        (code, &v["error"]["code"]),
        (3, &json!("USER_AUTHORIZATION_REQUIRED")),
        "{v}"
    );
    let (code, v) = json(&["group", "G", "DEPLOY_TOKEN", "other.key"]);
    assert_eq!(
        (code, &v["error"]["code"]),
        (1, &json!("INVALID_ARGUMENT")),
        "{v}"
    );

    // 自己存的进范围，带着分组；整条失败的移动什么都没改。
    let (code, v) = json(&["set", "MINE", "--group", " 服务器 "]);
    assert_eq!((code, &v["replaced"]), (0, &json!(false)), "{v}");
    assert_eq!(
        w.ok(&["secret", "list", "--project", &w.project]),
        json!({"project": w.project, "names": ["DEPLOY_TOKEN", "MINE"], "groups": {"服务器": ["MINE"]}})
    );
    assert_eq!(stored(&w, "MINE"), "tok_mine");
    assert_eq!(
        json(&["group", "服务器", "DEPLOY_TOKEN", "MINE"]),
        (0, json!({"group": "服务器", "moved": 1}))
    );
    assert_eq!(
        json(&["group", "", "MINE"]),
        (0, json!({"group": "", "moved": 1}))
    );
    let (code, v) = json(&["group", &"长".repeat(41), "MINE"]);
    assert_eq!(
        (code, &v["error"]["code"]),
        (1, &json!("INVALID_ARGUMENT")),
        "{v}"
    );

    // 关掉再打开，范围还在；删掉的条目从范围里消失；换成「全部」后以后新加的也在内。
    allow(None);
    assert_eq!(w.atm(&["secret", "list", "--project", &w.project]).code, 3);
    allow(Some(Scope::Keep));
    assert_eq!(names(), json!(["DEPLOY_TOKEN", "MINE"]));
    let mine = w.svc.vault_list_items(&user()).unwrap();
    let mine = mine.iter().find(|i| i["name"] == "MINE").unwrap();
    w.svc
        .vault_delete_item(
            &user(),
            mine["id"].as_str().unwrap(),
            mine["version"].as_i64().unwrap(),
        )
        .unwrap();
    assert_eq!(names(), json!(["DEPLOY_TOKEN"]));
    allow(Some(Scope::All));
    add(&w, "LATER", Kind::Env, b"tok_later-value");
    assert_eq!(names(), json!(["DEPLOY_TOKEN", "LATER", "other.key"]));
    // 选了不存在的条目：整个不变。
    let before = w.svc.vault_project_access(&user()).unwrap();
    assert!(
        w.svc
            .vault_set_project_access(
                &user(),
                &w.project,
                Some(Scope::Selected {
                    items: vec!["01JZ0000000000000000000000".into()],
                    groups: vec![],
                })
            )
            .is_err()
    );
    assert_eq!(w.svc.vault_project_access(&user()).unwrap(), before);
}

#[test]
fn a_granted_group_opens_whatever_joins_it_later() {
    let w = secret_world("cli-secret-group-grant");
    let id = |name: &str| id_of(&w, name);
    let put = |names: &[&str], group: &str| {
        let ids = names.iter().map(|n| id(n)).collect();
        w.svc.vault_group_items(&user(), ids, group).unwrap()
    };
    let allow = |items: Vec<String>, groups: &[&str]| {
        let groups = groups.iter().map(|g| (*g).to_owned()).collect();
        w.svc
            .vault_set_project_access(&user(), &w.project, Some(Scope::Selected { items, groups }))
    };
    let names = || w.ok(&["secret", "list", "--project", &w.project])["names"].clone();
    let groups = || w.svc.vault_project_access(&user()).unwrap()[0]["groups"].clone();
    let agent = |args: &[&str]| {
        let mut all = vec!["--json", "secret"];
        all.extend(args);
        all.extend(["--project", &w.project]);
        let (code, text) = atm_with(&w, &all, Some(b"tok_agent"), &[]);
        assert_eq!(code, 0, "{text}");
    };
    add(&w, "SSH_A", Kind::Env, b"tok_ssh-a-value");
    add(&w, "SSH_B", Kind::Env, b"tok_ssh-b-value");
    add(&w, "WEB_A", Kind::Env, b"tok_web-a-value");
    put(&["SSH_A"], "服务器");
    put(&["WEB_A"], "网站");

    // 只授权分组：现在组里的能用，之后进组的也能用，移出去就不能用。
    allow(vec![], &["服务器"]).unwrap();
    assert_eq!((names(), groups()), (json!(["SSH_A"]), json!(["服务器"])));
    put(&["SSH_B"], "服务器");
    assert_eq!(names(), json!(["SSH_A", "SSH_B"]));
    assert_eq!(stored(&w, "SSH_B"), "tok_ssh-b-value");
    put(&["SSH_B"], "");
    assert_eq!(names(), json!(["SSH_A"]));

    // 组空了，授权留着：轮换时删掉再存回来照样能用。
    put(&["SSH_A"], "");
    assert_eq!((names(), groups()), (json!([]), json!(["服务器"])));
    allow(vec![], &["服务器", "网站"]).unwrap();
    put(&["SSH_A", "SSH_B"], "服务器");
    assert_eq!(names(), json!(["SSH_A", "SSH_B", "WEB_A"]));
    // 没有这个分组：整个不变。
    assert!(allow(vec![], &["没有的"]).is_err());
    assert!(allow(vec![], &[""]).is_err());
    assert_eq!(names(), json!(["SSH_A", "SSH_B", "WEB_A"]));

    // 改名：授权跟着走，之后进新名字的也能用。
    allow(vec![], &["服务器"]).unwrap();
    let rename = |from: &str, to: &str| w.svc.vault_rename_group(&user(), from, to);
    assert_eq!(rename("服务器", " SSH ").unwrap(), 2);
    assert_eq!(groups(), json!(["SSH"]));
    put(&["other.key"], "SSH");
    assert_eq!(names(), json!(["SSH_A", "SSH_B", "other.key"]));
    assert!(rename("服务器", "X").is_err());
    assert!(rename("", "X").is_err());

    // Agent 存进已授权的分组、把条目移出去，它自己的项目都照旧能用。
    agent(&["set", "MINE", "--group", "SSH"]);
    agent(&["group", "", "SSH_B"]);
    agent(&["set", "other.key", "--replace", "--group", "杂项"]);
    let all = json!(["MINE", "SSH_A", "SSH_B", "other.key"]);
    assert_eq!(names(), all);
    // MINE 靠的是分组：用户移出去就收回；SSH_B、other.key 已经单独选上。
    let before = w.svc.vault_project_access(&user()).unwrap();
    let mut single = [id("SSH_B"), id("other.key")];
    single.sort();
    let mut picked: Vec<String> = serde_json::from_value(before[0]["itemIds"].clone()).unwrap();
    picked.sort();
    assert_eq!(picked, single);

    // 并进已有的分组：原来能用的不变，那个分组里原来的没有跟着开放。
    assert_eq!(rename("SSH", "网站").unwrap(), 2);
    assert_eq!((names(), groups()), (all, json!([])));

    // 解散：原来能用的也不变。
    allow(vec![], &["网站"]).unwrap();
    assert_eq!(rename("网站", "").unwrap(), 3);
    assert_eq!(
        (names(), groups()),
        (json!(["MINE", "SSH_A", "WEB_A"]), json!([]))
    );
}

#[test]
fn a_source_that_gives_nothing_is_refused_before_anything_is_sent() {
    let w = secret_world("cli-secret-sources");
    let binary = w.root.join("b.bin");
    std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
    let binary = binary.to_str().unwrap();
    for args in [
        &["X"][..],
        &["X", "--from-env", "ATM_TEST_UNSET"],
        &["X", "--from-file", "no-such-file"],
        &["X", "--from-file", binary],
        &["X", "--from-file", binary, "--key", "K"],
    ] {
        let mut all = vec!["--json", "secret", "set"];
        all.extend(args);
        let (code, text) = atm_with(&w, &all, None, &[]);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (code, &v["error"]["code"]),
            (1, &json!("SECRET_SOURCE")),
            "{args:?} {v}"
        );
    }
    let (code, text) = atm_with(&w, &["secret", "set", "X", "tok_misplaced"], None, &[]);
    assert_eq!(code, 2, "{text}");
    assert!(!text.contains("tok_misplaced"), "{text}");
}
