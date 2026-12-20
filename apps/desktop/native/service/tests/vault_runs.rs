//! 运行器的服务层（规格 §5.2、§5.4、§6.7、§6.8、§6.10、§6.11；ADR-020 §3.4；WI-03）。程序只用系统的 `cmd.exe`
//! 运行测试自己写的 `.cmd`，文件都在构建目录下的 `service-tests` 里；私有运行目录落在世界目录的 `vault/run` 下。
//!
//! - 主路径：env 与 file 绑定、输出遮罩、终态与使用记录、私有目录删掉、清理清单里的宿主变量不传下去、工作目录；
//! - §5.2 的拒绝：没有授权、待批准、撤销、限定会话、条目缺失、回收站、没有绑定路径、密钥库不可用；
//! - 保存时的拒绝：批处理路径与参数、保留环境变量名，什么都不写；
//! - 每次确认（授权被改 → `DENIED/GRANT_CHANGED`）、并发上限、超时、取消、`since` 超前；
//! - 第 3～7 步的故障注入（`FAILED` + 原因）与崩溃窗口的启动回收（`INTERRUPTED`、目录删掉）；
//! - `def_digest` 逐字段变异 → `NEEDS_APPROVAL`；改 `status` 与条目的值不变；
//! - 哨兵：值、参数不进错误、使用记录与运行行。
#![cfg(windows)]

mod support;

use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::{JobId, Principal};
use atm_service::vault::Vault;
use atm_service::vault::grants::GrantInput;
use atm_service::vault::items::NewItem;
use atm_service::vault::runs::{CrashPoint, Decision, Faults, RunEnv, RunInput, RunView};
use atm_service::write::Service;
use atm_vault::digest::Binding;
use atm_vault::keyfile::Sealer;
use atm_vault::local::Kind;
use atm_vault::secret::{SecretBytes, SecretText};
use rusqlite::params;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::*;

const TOKEN: &str = "tok_live_SENTINEL_0123456789";
const KEY_FILE: &str = "line-one-SENTINEL-key\nline-two-SENTINEL-key\n";

#[derive(Clone, Default)]
struct Fake;

impl Sealer for Fake {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        let mut out = b"FAKE".to_vec();
        out.extend(data.iter().map(|b| b ^ 0x5a));
        Some(out)
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        Some(
            sealed
                .strip_prefix(b"FAKE")?
                .iter()
                .map(|b| b ^ 0x5a)
                .collect(),
        )
    }
}

/// 一个能起运行的世界：密钥库、项目 PA 的主路径 `proj`、两个条目（env 与 file）。
struct Lab {
    svc: Arc<Service>,
    vault: Arc<Vault>,
    dir: PathBuf,
    proj: PathBuf,
    token_id: String,
    key_id: String,
}

fn run_env() -> RunEnv {
    let mut env = RunEnv::from_host();
    env.host_env
        .push(("ATM_TEST_LEAK".into(), "leak-atm".into()));
    env.host_env
        .push(("ClaudeCode".into(), "leak-claude".into()));
    env.pipe_grace = Duration::from_millis(300);
    env
}

fn lab(name: &str) -> Lab {
    let w = world_built(name, None, None, |svc, dir| {
        svc.with_vault(Vault::open(&dir.join("vault"), Box::new(Fake)).with_run_env(run_env()))
    });
    let svc = Arc::new(w.svc);
    let vault = svc.vault_handle().unwrap();
    let proj = std::path::absolute(w.dir.join("proj")).unwrap();
    std::fs::create_dir_all(proj.join("sub")).unwrap();
    let canonical = proj.to_string_lossy().into_owned();
    let key = atm_store::paths::path_key(&canonical);
    svc.store()
        .write(move |tx| {
            tx.execute(
                "INSERT INTO project_paths (id, project_id, path_key, canonical_path, is_primary, last_seen_at)
                 VALUES ('PP1', 'PA', ?1, ?2, 1, ?3)",
                params![key, canonical, T0],
            )
        })
        .unwrap();
    let token_id = svc
        .vault_create_item(&user(), item("DEPLOY_TOKEN", Kind::Env, TOKEN.as_bytes()))
        .unwrap()
        .id;
    let key_id = svc
        .vault_create_item(&user(), item("deploy.key", Kind::File, KEY_FILE.as_bytes()))
        .unwrap()
        .id;
    Lab {
        svc,
        vault,
        dir: w.dir,
        proj,
        token_id,
        key_id,
    }
}

fn item(name: &str, kind: Kind, value: &[u8]) -> NewItem {
    NewItem {
        name: name.to_owned(),
        kind,
        value: SecretBytes::new(value.to_vec()),
        note: SecretText::copy_from(""),
        sync: false,
        group: String::new(),
    }
}

fn system_cmd() -> String {
    atm_vault::runner::system_dir()
        .unwrap()
        .join("cmd.exe")
        .to_string_lossy()
        .into_owned()
}

impl Lab {
    fn script(&self, name: &str, body: &str) -> String {
        let path = self.proj.join(name);
        std::fs::write(&path, format!("@echo off\r\n{body}")).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn grant(
        &self,
        name: &str,
        program: &str,
        edit: impl FnOnce(&mut GrantInput),
    ) -> Result<String, DomainError> {
        let mut input = GrantInput {
            project_id: "PA".into(),
            name: name.into(),
            program: program.into(),
            cwd: ".".into(),
            ..GrantInput::default()
        };
        edit(&mut input);
        self.svc.vault_save_grant(&user(), input).map(|g| g.id)
    }

    /// 打印两个绑定、工作目录与清理清单里的宿主变量。
    fn show_grant(&self) -> String {
        let program = self.script(
            "show.cmd",
            "echo token=%DEPLOY_TOKEN%\r\ntype \"%KEY_FILE%\"\r\necho.\r\necho cwd=%CD%\r\necho leak=%ATM_TEST_LEAK%%CLAUDECODE%\r\n",
        );
        let (t, k) = (self.token_id.clone(), self.key_id.clone());
        self.grant("show", &program, |g| {
            g.cwd = "sub".into();
            g.bindings = vec![
                bind(&t, "DEPLOY_TOKEN", "env"),
                bind(&k, "KEY_FILE", "file"),
            ];
        })
        .unwrap()
    }

    fn spin_grant(&self, name: &str, timeout_s: Option<u32>) {
        let program = self.script(&format!("{name}.cmd"), ":l\r\ngoto l\r\n");
        self.grant(name, &program, |g| g.timeout_s = timeout_s)
            .unwrap();
    }

    fn run(
        &self,
        p: &Principal,
        command: &str,
        session: Option<&str>,
        extra: &[&str],
    ) -> Result<RunView, DomainError> {
        self.svc.vault_run(
            p,
            RunInput {
                project_id: "PA".into(),
                command: command.into(),
                session: session.map(str::to_owned),
                extra_args: extra.iter().map(|s| (*s).to_owned()).collect(),
            },
        )
    }

    /// 等到终态，返回终态视图与全部输出。
    fn finish(&self, run_id: &str) -> (RunView, String) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let v = self
                .svc
                .vault_run_output(
                    &user(),
                    "PA",
                    run_id,
                    None,
                    0,
                    Duration::from_millis(500),
                    None,
                )
                .unwrap();
            if !matches!(v.state.as_str(), "STARTING" | "RUNNING") {
                return (v.clone(), v.output);
            }
            assert!(Instant::now() < deadline, "run {run_id} did not end");
        }
    }

    /// 并发名额都还回来了。监督线程先落终态、再归还名额，看到终态的那一刻名额可能还没还（CI 上红过一次），等一小会儿。
    fn slots_come_back(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.vault.active_runs() != 0 {
            assert!(Instant::now() < deadline, "a run kept its slot");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn col(&self, run_id: &str, column: &str) -> rusqlite::types::Value {
        let sql = format!("SELECT {column} FROM vault_runs WHERE id = ?1");
        let id = run_id.to_owned();
        self.svc
            .store()
            .read(move |tx| tx.query_row(&sql, [id], |r| r.get(0)))
            .unwrap()
    }

    fn text(&self, run_id: &str, column: &str) -> String {
        match self.col(run_id, column) {
            rusqlite::types::Value::Text(t) => t,
            other => format!("{other:?}"),
        }
    }

    fn count(&self, sql: &str) -> i64 {
        let sql = sql.to_owned();
        self.svc
            .store()
            .read(move |tx| tx.query_row(&sql, [], |r| r.get(0)))
            .unwrap()
    }

    fn exec(&self, sql: &str) {
        let sql = sql.to_owned();
        self.svc
            .store()
            .write(move |tx| tx.execute_batch(&sql))
            .unwrap();
    }

    fn audit(&self, run_id: &str) -> Vec<String> {
        let id = run_id.to_owned();
        self.svc
            .store()
            .read(move |tx| {
                tx.prepare("SELECT action || ' ' || result FROM vault_audit WHERE run_id = ?1 ORDER BY rowid")?
                    .query_map([id], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<String>>>()
            })
            .unwrap()
    }

    fn faults(&self, faults: Faults) {
        let mut env = run_env();
        env.faults = faults;
        self.vault.set_run_env(env);
    }

    fn run_dir(&self, run_id: &str) -> PathBuf {
        self.dir.join("vault").join("run").join(run_id)
    }
}

fn bind(item: &str, env: &str, as_: &str) -> Binding {
    Binding {
        item: item.into(),
        env: env.into(),
        as_: as_.into(),
    }
}

fn code(r: Result<impl std::fmt::Debug, DomainError>) -> (ErrorCode, Option<String>) {
    let e = r.unwrap_err();
    (e.code, e.reason.map(str::to_owned))
}

fn system() -> Principal {
    Principal::system_job(JobId::VaultCleanup)
}

// ---------------------------------------------------------------------------------------------------------------

#[test]
fn a_run_injects_bindings_masks_output_and_cleans_up() {
    let lab = lab("vault-runs-main");
    lab.show_grant();
    let v = lab.run(&agent(), "show", Some("S1"), &[]).unwrap();
    assert_eq!(v.state, "RUNNING");
    let (end, out) = lab.finish(&v.run_id);
    assert_eq!(end.state, "EXITED");
    assert_eq!(end.exit_code, Some(0));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "token=[REDACTED]");
    assert_eq!(lines[1], "[REDACTED]");
    assert_eq!(lines[2], format!("cwd={}", lab.proj.join("sub").display()));
    // 清理清单（ATM 前缀、Claude 会话变量，不分大小写）没有传下去。
    assert_eq!(lines[3], "leak=");
    assert!(!out.contains("SENTINEL"));
    // 私有目录已删；终态、出生标识、输出字节数落库。
    assert!(!lab.run_dir(&v.run_id).exists());
    assert_eq!(lab.text(&v.run_id, "dir_state"), "REMOVED");
    assert!(lab.text(&v.run_id, "birth").starts_with("win32:"));
    assert_eq!(
        lab.col(&v.run_id, "out_bytes"),
        rusqlite::types::Value::Integer(out.len() as i64)
    );
    assert_eq!(lab.text(&v.run_id, "agent_id"), "claude");
    assert_eq!(lab.audit(&v.run_id), ["RUN_START OK", "RUN_END OK"]);
    assert_eq!(
        lab.count("SELECT count(*) FROM vault_items WHERE last_used_at IS NOT NULL"),
        2
    );
    lab.slots_come_back();
    // 输出的分页：上限截在字符边界，`next` 是本次交付的末尾。
    let page = lab
        .svc
        .vault_run_output(&user(), "PA", &v.run_id, None, 0, Duration::ZERO, Some(5))
        .unwrap();
    assert_eq!(
        (page.output.as_str(), page.next, page.truncated),
        ("token", 5, true)
    );
    assert_eq!(
        code(lab.svc.vault_run_output(
            &user(),
            "PA",
            &v.run_id,
            None,
            1_000_000,
            Duration::ZERO,
            None
        )),
        (ErrorCode::INVALID_ARGUMENT, Some("SINCE_AHEAD".into()))
    );
}

#[test]
fn agents_need_a_session_and_see_only_their_own_runs() {
    let lab = lab("vault-runs-agent");
    lab.show_grant();
    assert_eq!(
        code(lab.run(&agent(), "show", None, &[])).0,
        ErrorCode::SESSION_REQUIRED
    );
    assert_eq!(
        code(lab.run(&agent(), "show", Some("NOPE"), &[])).0,
        ErrorCode::SESSION_NOT_FOUND
    );
    let v = lab.run(&agent(), "show", Some("S1"), &[]).unwrap();
    lab.finish(&v.run_id);
    let other = lab.svc.vault_run_output(
        &agent(),
        "PA",
        &v.run_id,
        Some("SX"),
        0,
        Duration::ZERO,
        None,
    );
    assert_eq!(code(other).0, ErrorCode::SECRET_RUN_NOT_FOUND);
    let wrong_project = lab.svc.vault_run_output(
        &agent(),
        "PE",
        &v.run_id,
        Some("S1"),
        0,
        Duration::ZERO,
        None,
    );
    assert_eq!(code(wrong_project).0, ErrorCode::SECRET_RUN_NOT_FOUND);
    let mine = lab
        .svc
        .vault_run_output(
            &agent(),
            "PA",
            &v.run_id,
            Some("S1"),
            0,
            Duration::ZERO,
            None,
        )
        .unwrap();
    assert!(mine.output.starts_with("token=[REDACTED]"));
}

#[test]
fn the_eight_conditions_refuse_before_anything_runs() {
    let lab = lab("vault-runs-refuse");
    let gid = lab.show_grant();
    let runs = || lab.count("SELECT count(*) FROM vault_runs");
    // 没有这条授权。
    let e = lab.run(&user(), "nope", None, &[]).unwrap_err();
    assert_eq!(
        (e.code, e.reason),
        (ErrorCode::SECRET_COMMAND_NOT_GRANTED, Some("NONE"))
    );
    // 不允许追加参数。
    assert_eq!(
        code(lab.run(&user(), "show", None, &["x"])),
        (
            ErrorCode::INVALID_ARGUMENT,
            Some("EXTRA_ARGS_NOT_ALLOWED".into())
        )
    );
    // 程序文件不在了（运行时不再解析，也不按 PATH 重新找）。
    let show = lab.proj.join("show.cmd");
    std::fs::rename(&show, lab.proj.join("show.moved")).unwrap();
    assert_eq!(
        code(lab.run(&user(), "show", None, &[])),
        (
            ErrorCode::SECRET_COMMAND_INVALID,
            Some("INVALID_PROGRAM".into())
        )
    );
    std::fs::rename(lab.proj.join("show.moved"), &show).unwrap();
    // 项目在回收站。
    lab.exec("UPDATE projects SET lifecycle = 'TRASHED' WHERE id = 'PA'");
    assert_eq!(
        code(lab.run(&user(), "show", None, &[])),
        (
            ErrorCode::PROJECT_LIFECYCLE_CONFLICT,
            Some("PROJECT_TRASHED".into())
        )
    );
    lab.exec("UPDATE projects SET lifecycle = 'ACTIVE' WHERE id = 'PA'");
    // 过期（用户保存时就给了过去的时间）。
    let program = lab.script("hi.cmd", "echo hi\r\n");
    lab.grant("old", &program, |g| g.expires_at = Some(PAST.into()))
        .unwrap();
    assert_eq!(
        code(lab.run(&user(), "old", None, &[])),
        (
            ErrorCode::SECRET_COMMAND_NOT_GRANTED,
            Some("EXPIRED".into())
        )
    );
    // 不经用户改了定义（这里改 expires_at）：待批准。
    lab.exec(&format!(
        "UPDATE vault_grants SET expires_at = '2099-01-01T00:00:00.000Z' WHERE id = '{gid}'"
    ));
    assert_eq!(
        code(lab.run(&user(), "show", None, &[])),
        (
            ErrorCode::SECRET_COMMAND_NOT_GRANTED,
            Some("NEEDS_APPROVAL".into())
        )
    );
    // 没有绑定路径。
    lab.exec("DELETE FROM vault_grants; DELETE FROM project_paths");
    lab.show_grant();
    assert_eq!(
        code(lab.run(&user(), "show", None, &[])).0,
        ErrorCode::PROJECT_PATH_UNBOUND
    );
    // 条目被删。
    let version: i64 = lab.count(&format!(
        "SELECT version FROM vault_items WHERE id = '{}'",
        lab.key_id
    ));
    lab.svc
        .vault_delete_item(&user(), &lab.key_id, version)
        .unwrap();
    assert_eq!(
        code(lab.run(&user(), "show", None, &[])),
        (ErrorCode::SECRET_ITEM_MISSING, Some("DELETED".into()))
    );
    assert_eq!(runs(), 0, "a refusal left a run row");
    assert_eq!(
        lab.count("SELECT count(*) FROM vault_audit WHERE action = 'RUN_START' AND result LIKE 'REFUSED:%'"),
        8
    );
}

#[test]
fn a_session_limited_grant_ends_with_its_session() {
    let lab = lab("vault-runs-session");
    let program = lab.script("hi.cmd", "echo hi\r\n");
    lab.grant("hi", &program, |g| g.session = Some("S1".into()))
        .unwrap();
    assert_eq!(
        code(lab.run(&agent(), "hi", Some("SX"), &[])),
        (
            ErrorCode::SECRET_COMMAND_NOT_GRANTED,
            Some("SESSION".into())
        )
    );
    let v = lab.run(&agent(), "hi", Some("S1"), &[]).unwrap();
    assert_eq!(lab.finish(&v.run_id).1, "hi\r\n");
    lab.exec(&format!(
        "UPDATE agent_sessions SET closed_at = '{T1}' WHERE id = 'S1'"
    ));
    assert_eq!(
        code(lab.run(&agent(), "hi", Some("S1"), &[])),
        (
            ErrorCode::SECRET_COMMAND_NOT_GRANTED,
            Some("SESSION".into())
        )
    );
    assert_eq!(
        code(lab.run(&user(), "hi", None, &[])),
        (
            ErrorCode::SECRET_COMMAND_NOT_GRANTED,
            Some("SESSION".into())
        )
    );
}

#[test]
fn saving_refuses_batch_paths_arguments_and_reserved_names_without_writing() {
    let lab = lab("vault-runs-save");
    let grants = || lab.count("SELECT count(*) FROM vault_grants");
    let ok = lab.script("ok.cmd", "echo ok\r\n");
    let bad_dir = lab.proj.join("a&b");
    std::fs::create_dir_all(&bad_dir).unwrap();
    std::fs::write(bad_dir.join("x.cmd"), "@echo off\r\n").unwrap();
    let bad = bad_dir.join("x.cmd").to_string_lossy().into_owned();
    let invalid = |r: Result<String, DomainError>| code(r);
    assert_eq!(
        invalid(lab.grant("a", &bad, |_| {})),
        (ErrorCode::SECRET_COMMAND_INVALID, Some("BATCH_PATH".into()))
    );
    assert_eq!(
        invalid(lab.grant("a", &ok, |g| g.allow_extra_args = true)),
        (ErrorCode::SECRET_COMMAND_INVALID, Some("BATCH_ARG".into()))
    );
    assert_eq!(
        invalid(lab.grant("a", &ok, |g| g.argv = vec!["a b".into()])),
        (ErrorCode::SECRET_COMMAND_INVALID, Some("BATCH_ARG".into()))
    );
    assert_eq!(
        invalid(lab.grant("a", &lab.script("x.ps1", ""), |_| {})),
        (
            ErrorCode::SECRET_COMMAND_INVALID,
            Some("UNSUPPORTED_EXTENSION".into())
        )
    );
    assert_eq!(
        invalid(lab.grant("a", &ok, |g| g.cwd = "..\\up".into())),
        (ErrorCode::SECRET_COMMAND_INVALID, Some("CWD".into()))
    );
    for name in [
        "PATH",
        "path",
        "ComSpec",
        "TEMP",
        "ATM_X",
        "atm3_data_dir",
        "CLAUDECODE",
        "AYANAMI_TASK_USER_TOKEN",
    ] {
        let r = lab.grant("a", &ok, |g| g.env = vec![(name.into(), "v".into())]);
        assert_eq!(invalid(r).0, ErrorCode::INVALID_ARGUMENT, "{name}");
        let t = lab.token_id.clone();
        let r = lab.grant("a", &ok, |g| g.bindings = vec![bind(&t, name, "env")]);
        assert_eq!(invalid(r).0, ErrorCode::INVALID_ARGUMENT, "{name}");
    }
    // 普通变量与绑定的名字合起来不分大小写不得重复。
    let t = lab.token_id.clone();
    let r = lab.grant("a", &ok, |g| {
        g.env = vec![("Deploy".into(), "v".into())];
        g.bindings = vec![bind(&t, "DEPLOY", "env")];
    });
    assert_eq!(invalid(r).0, ErrorCode::INVALID_ARGUMENT);
    assert_eq!(grants(), 0, "a refused save wrote a grant");
    assert_eq!(lab.count("SELECT count(*) FROM vault_runs"), 0);
    // 阳性对照：同样的输入改合格就写进去，批处理固定 cmd.exe。
    let id = lab.grant("a", &ok, |g| g.argv = vec!["x".into()]).unwrap();
    assert_eq!(grants(), 1);
    assert_eq!(
        lab.count(&format!(
            "SELECT count(*) FROM vault_grants WHERE id = '{id}' AND interpreter = '{}'",
            system_cmd()
        )),
        1
    );
}

#[test]
fn extra_arguments_reach_a_direct_launch_and_are_not_stored() {
    let lab = lab("vault-runs-extra");
    lab.grant("echo", &system_cmd(), |g| {
        g.argv = vec!["/d".into(), "/c".into(), "echo".into()];
        g.allow_extra_args = true;
    })
    .unwrap();
    let v = lab
        .run(&user(), "echo", None, &["extra-SENTINEL-arg"])
        .unwrap();
    let (_, out) = lab.finish(&v.run_id);
    assert_eq!(out, "extra-SENTINEL-arg\r\n");
    assert_eq!(
        lab.col(&v.run_id, "extra_args"),
        rusqlite::types::Value::Integer(1)
    );
    let too_long = "x".repeat(4097);
    assert_eq!(
        code(lab.run(&user(), "echo", None, &[&too_long])),
        (ErrorCode::INVALID_ARGUMENT, Some("LIMIT".into()))
    );
}

#[test]
fn confirm_each_waits_for_the_user_and_rechecks_the_grant() {
    let lab = lab("vault-runs-confirm");
    let gid = lab
        .grant("echo", &system_cmd(), |g| {
            g.argv = vec!["/d".into(), "/c".into(), "echo".into()];
            g.allow_extra_args = true;
            g.confirm = true;
        })
        .unwrap();
    let version = || {
        lab.count(&format!(
            "SELECT version FROM vault_grants WHERE id = '{gid}'"
        ))
    };
    // 用户点「运行」：追加参数只在内存里，确认之后才交给程序。
    let w = lab.run(&agent(), "echo", Some("S1"), &["later"]).unwrap();
    assert_eq!(w.state, "WAITING_USER");
    assert_eq!(lab.text(&w.run_id, "state"), "WAITING_USER");
    let v = lab
        .svc
        .vault_run_confirm(&user(), &w.run_id, Decision::Run, version())
        .unwrap();
    assert_eq!(v.state, "RUNNING");
    assert_eq!(lab.finish(&w.run_id).1, "later\r\n");
    assert_eq!(
        lab.audit(&w.run_id),
        [
            "RUN_CONFIRM_ASKED OK",
            "RUN_CONFIRMED OK",
            "RUN_START OK",
            "RUN_END OK"
        ]
    );
    // 等待期间授权被改：DENIED / GRANT_CHANGED，不起进程。
    let w = lab.run(&agent(), "echo", Some("S1"), &[]).unwrap();
    let before = version();
    lab.svc
        .vault_update_grant(
            &user(),
            &gid,
            before,
            GrantInput {
                project_id: "PA".into(),
                name: "echo".into(),
                program: system_cmd(),
                argv: vec!["/d".into(), "/c".into(), "echo".into(), "changed".into()],
                cwd: ".".into(),
                allow_extra_args: true,
                confirm: true,
                ..GrantInput::default()
            },
        )
        .unwrap();
    let v = lab
        .svc
        .vault_run_confirm(&user(), &w.run_id, Decision::Run, before)
        .unwrap();
    assert_eq!(
        (v.state.as_str(), v.fail_reason.as_deref()),
        ("DENIED", Some("GRANT_CHANGED"))
    );
    assert_eq!(lab.col(&w.run_id, "pid"), rusqlite::types::Value::Null);
    // 用户拒绝。
    let w = lab.run(&agent(), "echo", Some("S1"), &[]).unwrap();
    let v = lab
        .svc
        .vault_run_confirm(&user(), &w.run_id, Decision::Deny, version())
        .unwrap();
    assert_eq!(v.state, "DENIED");
    // 已经不在等待：版本冲突。
    assert_eq!(
        code(
            lab.svc
                .vault_run_confirm(&user(), &w.run_id, Decision::Run, version())
        )
        .0,
        ErrorCode::VERSION_CONFLICT
    );
    // Agent 不能确认。
    assert!(
        lab.svc
            .vault_run_confirm(&agent(), &w.run_id, Decision::Run, version())
            .is_err()
    );
}

#[test]
fn concurrency_timeout_and_cancel() {
    let lab = lab("vault-runs-limits");
    lab.spin_grant("spin", None);
    lab.spin_grant("slow", Some(1));
    let running: Vec<String> = (0..4)
        .map(|_| lab.run(&user(), "spin", None, &[]).unwrap().run_id)
        .collect();
    let e = lab.run(&user(), "spin", None, &[]).unwrap_err();
    assert_eq!(e.code, ErrorCode::SECRET_RUN_LIMIT);
    assert_eq!(e.details.get("limit"), Some(&serde_json::json!(4)));
    for id in &running {
        let v = lab
            .svc
            .vault_run_cancel(&user(), "PA", id, None, Duration::from_secs(10))
            .unwrap();
        assert_eq!(v.state, "CANCELLED");
    }
    lab.slots_come_back();
    let started = Instant::now();
    let v = lab.run(&user(), "slow", None, &[]).unwrap();
    let (end, _) = lab.finish(&v.run_id);
    assert_eq!(end.state, "TIMEOUT");
    assert!(started.elapsed() < Duration::from_secs(15));
}

#[test]
fn failures_in_steps_3_to_7_are_recorded_with_their_reason() {
    let lab = lab("vault-runs-faults");
    lab.show_grant();
    for (faults, reason) in [
        (
            Faults {
                job_list: true,
                ..Faults::default()
            },
            "JOB",
        ),
        (
            Faults {
                create_process: true,
                ..Faults::default()
            },
            "CREATE_PROCESS",
        ),
        (
            Faults {
                birth_record: true,
                ..Faults::default()
            },
            "BIRTH_RECORD",
        ),
        (
            Faults {
                dir_acl: true,
                ..Faults::default()
            },
            "DIR_ACL",
        ),
    ] {
        lab.faults(faults);
        let v = lab.run(&user(), "show", None, &[]).unwrap();
        assert_eq!(
            (v.state.as_str(), v.fail_reason.as_deref()),
            ("FAILED", Some(reason))
        );
        assert_eq!(lab.text(&v.run_id, "state"), "FAILED");
        assert_eq!(lab.text(&v.run_id, "dir_state"), "REMOVED", "{reason}");
        assert!(!lab.run_dir(&v.run_id).exists(), "{reason}");
        assert_eq!(
            lab.audit(&v.run_id),
            [
                "RUN_START OK".to_owned(),
                format!("RUN_END FAILED:{reason}")
            ]
        );
    }
    lab.slots_come_back();
    // 工作目录上有 junction：FAILED(CWD)。
    lab.faults(Faults::default());
    let real = lab.proj.join("real");
    std::fs::create_dir_all(&real).unwrap();
    let status = std::process::Command::new(system_cmd())
        .args(["/d", "/c", "mklink", "/J"])
        .arg(lab.proj.join("link"))
        .arg(&real)
        .output()
        .unwrap();
    assert!(status.status.success());
    let program = lab.script("hi.cmd", "echo hi\r\n");
    lab.grant("linked", &program, |g| g.cwd = "link".into())
        .unwrap();
    let v = lab.run(&user(), "linked", None, &[]).unwrap();
    assert_eq!(
        (v.state.as_str(), v.fail_reason.as_deref()),
        ("FAILED", Some("CWD"))
    );
}

#[test]
fn startup_recovery_interrupts_every_crash_window_and_removes_the_files() {
    let lab = lab("vault-runs-recover");
    lab.show_grant();
    let mut cases = Vec::new();
    for (point, state, dir) in [
        (CrashPoint::Committed, "STARTING", "PLANNED"),
        (CrashPoint::DirPresent, "STARTING", "PRESENT"),
        (CrashPoint::Spawned, "STARTING", "PRESENT"),
        (CrashPoint::Running, "RUNNING", "PRESENT"),
    ] {
        lab.faults(Faults {
            crash_after: Some(point),
            ..Faults::default()
        });
        assert_eq!(
            code(lab.run(&user(), "show", None, &[])).0,
            ErrorCode::INTERNAL_ERROR
        );
        let id: String = {
            let sql = "SELECT id FROM vault_runs ORDER BY rowid DESC LIMIT 1".to_owned();
            lab.svc
                .store()
                .read(move |tx| tx.query_row(&sql, [], |r| r.get(0)))
                .unwrap()
        };
        assert_eq!(
            (
                lab.text(&id, "state").as_str(),
                lab.text(&id, "dir_state").as_str()
            ),
            (state, dir),
            "{point:?}"
        );
        assert_eq!(lab.run_dir(&id).exists(), dir == "PRESENT", "{point:?}");
        if point == CrashPoint::DirPresent {
            // 私有目录：受保护 ACL（只有当前用户与 SYSTEM，不继承上层），文件已写完、刷盘。
            let dacl = atm_vault::acl::dacl_sddl(&lab.run_dir(&id)).unwrap();
            let sid = atm_vault::acl::current_user_sid().unwrap();
            // 期望值先按系统写法规范化：CI 的内置 Administrator 读回来是 `LA`，不是完整 SID。
            let want = atm_vault::acl::canonical_sddl(&atm_vault::acl::dir_sddl(&sid)).unwrap();
            let aces = |sddl: &str| {
                let mut v: Vec<String> = sddl.split('(').skip(1).map(str::to_owned).collect();
                v.sort();
                v
            };
            assert!(dacl.starts_with("D:P"), "{dacl}");
            assert_eq!(dacl.matches("(A;").count(), 2, "{dacl}");
            assert_eq!(aces(&dacl), aces(&want), "{dacl}");
            assert_eq!(
                std::fs::read(lab.run_dir(&id).join("deploy.key")).unwrap(),
                KEY_FILE.as_bytes()
            );
        }
        cases.push(id);
    }
    // 等待确认中的也回收。
    lab.faults(Faults::default());
    let program = lab.script("hi.cmd", "echo hi\r\n");
    lab.grant("ask", &program, |g| g.confirm = true).unwrap();
    let waiting = lab.run(&user(), "ask", None, &[]).unwrap().run_id;
    // 删不掉的目录：库里的路径与期望的不一致（被改过）→ 不动它，记 REMOVE_FAILED。
    let stray = lab.dir.join("stray");
    std::fs::create_dir_all(&stray).unwrap();
    lab.exec(&format!(
        "UPDATE vault_runs SET dir_path = '{}' WHERE id = '{}'",
        stray.display(),
        cases[1]
    ));
    let report = lab.svc.vault_recover_runs(&system()).unwrap();
    assert_eq!(report.interrupted, 5);
    for id in cases.iter().chain([&waiting]) {
        assert_eq!(lab.text(id, "state"), "INTERRUPTED");
        assert_eq!(
            lab.audit(id).last().map(String::as_str),
            Some("RUN_END FAILED:INTERRUPTED")
        );
    }
    for (i, id) in cases.iter().enumerate() {
        let want = if i == 1 { "REMOVE_FAILED" } else { "REMOVED" };
        assert_eq!(lab.text(id, "dir_state"), want, "{i}");
    }
    assert!(
        stray.exists(),
        "a path that is not <RUN_DIR>/<id> was touched"
    );
    assert!(!lab.run_dir(&cases[2]).exists() && !lab.run_dir(&cases[3]).exists());
    let status = lab.svc.vault_status(&user()).unwrap();
    assert!(
        status["states"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("VAULT_RUN_DIRS_LEFT"))
    );
    // 每小时的清理重试删除；路径改回来就删得掉。
    lab.exec(&format!(
        "UPDATE vault_runs SET dir_path = '{}' WHERE id = '{}'",
        lab.run_dir(&cases[1]).display(),
        cases[1]
    ));
    let report = lab
        .svc
        .vault_cleanup(&system(), atm_domain::time::Timestamp::parse(T1).unwrap())
        .unwrap();
    assert_eq!((report.run_dirs_removed, report.run_dirs_failed), (1, 0));
    assert!(!lab.run_dir(&cases[1]).exists());
    assert_eq!(lab.text(&cases[1], "dir_state"), "REMOVED");
}

/// §6.10 验收：库里 `D` 的每个字段（含 `name`、`interpreter`、`bindings` 的子字段）不经用户改一次，都回到
/// `NEEDS_APPROVAL`；改 `status` 之外的非权限列与条目的值不影响。
#[test]
fn every_definition_column_edited_behind_the_user_needs_approval() {
    let lab = lab("vault-runs-digest");
    let gid = lab.show_grant();
    let status = || -> String {
        let list = lab.svc.vault_list_grants(&user(), "PA").unwrap();
        list.iter()
            .find(|g| g["id"] == serde_json::json!(gid))
            .map(|g| g["status"].as_str().unwrap().to_owned())
            .unwrap()
    };
    assert_eq!(status(), "ACTIVE");
    let row: Vec<String> = {
        let gid = gid.clone();
        lab.svc
            .store()
            .read(move |tx| {
                tx.query_row(
                    "SELECT name, program, coalesce(interpreter, ''), argv_json, cwd_rel, env_json, bindings_json,
                            coalesce(session_id, ''), coalesce(expires_at, '')
                     FROM vault_grants WHERE id = ?1",
                    [gid],
                    |r| (0..9).map(|i| r.get::<_, String>(i)).collect::<rusqlite::Result<Vec<_>>>(),
                )
            })
            .unwrap()
    };
    let bindings = &row[6];
    let edits: Vec<(&str, String)> = vec![
        ("name", "'renamed'".into()),
        ("program", format!("'{}x'", row[1])),
        ("interpreter", "NULL".into()),
        ("argv_json", "'[\"x\"]'".into()),
        ("cwd_rel", "'.'".into()),
        ("env_json", "'{\"A\":\"b\"}'".into()),
        (
            "bindings_json",
            format!(
                "'{}'",
                bindings
                    .replacen("\"env\"", "\"file\"", 1)
                    .replace('\'', "''")
            ),
        ),
        (
            "bindings_json",
            format!(
                "'{}'",
                bindings.replacen("DEPLOY_TOKEN", "DEPLOY_TOKEN2", 1)
            ),
        ),
        (
            "bindings_json",
            format!("'{}'", bindings.replacen(&lab.token_id, &lab.key_id, 1)),
        ),
        ("allow_extra_args", "1".into()),
        ("confirm_each", "1".into()),
        ("session_id", "'S1'".into()),
        ("expires_at", "'2099-01-01T00:00:00.000Z'".into()),
        ("timeout_s", "601".into()),
        ("project_id", "'PE'".into()),
    ];
    for (column, value) in edits {
        let sql = format!("UPDATE vault_grants SET {column} = {value} WHERE id = '{gid}'");
        let original: Vec<rusqlite::types::Value> = {
            let gid = gid.clone();
            lab.svc
                .store()
                .read(move |tx| {
                    tx.query_row("SELECT * FROM vault_grants WHERE id = ?1", [gid], |r| {
                        (0..21)
                            .map(|i| r.get(i))
                            .collect::<rusqlite::Result<Vec<_>>>()
                    })
                })
                .unwrap()
        };
        lab.exec(&sql);
        let now = if column == "project_id" {
            let list = lab.svc.vault_list_grants(&user(), "PE").unwrap();
            list[0]["status"].as_str().unwrap().to_owned()
        } else {
            status()
        };
        assert_eq!(now, "NEEDS_APPROVAL", "{column} = {value}");
        // 还原整行。
        let gid3 = gid.clone();
        lab.svc
            .store()
            .write(move |tx| {
                tx.execute("DELETE FROM vault_grants WHERE id = ?1", [&gid3])?;
                let marks = (1..=21)
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(",");
                tx.execute(
                    &format!("INSERT INTO vault_grants VALUES ({marks})"),
                    rusqlite::params_from_iter(original.iter()),
                )
            })
            .unwrap();
        assert_eq!(status(), "ACTIVE", "restore after {column}");
    }
    // 不是权限字段：版本号、时间戳、来源申请；条目的值。
    lab.exec(&format!(
        "UPDATE vault_grants SET version = version + 7, updated_at = '{T1}', from_request = NULL WHERE id = '{gid}'"
    ));
    let version = lab.count(&format!(
        "SELECT version FROM vault_items WHERE id = '{}'",
        lab.token_id
    ));
    lab.svc
        .vault_update_item(
            &user(),
            &lab.token_id,
            atm_service::vault::items::ItemPatch {
                version,
                value: Some(SecretBytes::new(b"tok_changed_value".to_vec())),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(status(), "ACTIVE");
    // 撤销：REVOKED。
    let v = lab.count(&format!(
        "SELECT version FROM vault_grants WHERE id = '{gid}'"
    ));
    lab.svc.vault_revoke_grant(&user(), &gid, v).unwrap();
    assert_eq!(status(), "REVOKED");
    assert_eq!(
        code(lab.run(&user(), "show", None, &[])),
        (ErrorCode::SECRET_COMMAND_NOT_GRANTED, Some("NONE".into()))
    );
}

/// 守卫⑤的运行器部分：值、追加参数、普通环境变量值不进错误、使用记录与运行行。
#[test]
fn values_and_arguments_stay_out_of_errors_audit_and_rows() {
    let lab = lab("vault-runs-sentinel");
    lab.show_grant();
    lab.grant("echo", &system_cmd(), |g| {
        g.argv = vec!["/d".into(), "/c".into(), "echo".into()];
        g.env = vec![("PLAIN".into(), "plain-SENTINEL-value".into())];
        g.allow_extra_args = true;
    })
    .unwrap();
    let mut errors = Vec::new();
    errors.push(
        lab.run(&user(), "show", None, &["arg-SENTINEL"])
            .unwrap_err(),
    );
    errors.push(
        lab.run(&user(), "nope", None, &["arg-SENTINEL"])
            .unwrap_err(),
    );
    errors.push(
        lab.run(
            &user(),
            "echo",
            None,
            &[&format!("{}{}", "x".repeat(4096), "SENTINEL")],
        )
        .unwrap_err(),
    );
    for e in &errors {
        let text = format!("{} {:?} {:?}", e.message, e.details, e.reason);
        assert!(!text.contains("SENTINEL"), "{text}");
    }
    let v = lab.run(&user(), "echo", None, &["arg-SENTINEL"]).unwrap();
    lab.finish(&v.run_id);
    let v = lab.run(&user(), "show", None, &[]).unwrap();
    lab.finish(&v.run_id);
    let dump: String = lab
        .svc
        .store()
        .read(|tx| {
            let mut all = String::new();
            for table in ["vault_audit", "vault_runs"] {
                let mut st = tx.prepare(&format!("SELECT * FROM {table}"))?;
                let n = st.column_count();
                let rows = st.query_map([], |r| {
                    (0..n)
                        .map(|i| {
                            r.get::<_, rusqlite::types::Value>(i)
                                .map(|v| format!("{v:?}"))
                        })
                        .collect::<rusqlite::Result<Vec<_>>>()
                })?;
                for row in rows {
                    all.push_str(&row?.join("|"));
                    all.push('\n');
                }
            }
            Ok::<_, rusqlite::Error>(all)
        })
        .unwrap();
    assert!(dump.contains("RUN_START"), "the dump is empty");
    assert!(!dump.contains("SENTINEL"), "{dump}");
}

#[test]
fn without_a_usable_vault_nothing_starts() {
    let w = world_built("vault-runs-unavailable", None, None, |svc, _| svc);
    let svc = Arc::new(w.svc);
    let run = |command: &str| {
        svc.vault_run(
            &user(),
            RunInput {
                project_id: "PA".into(),
                command: command.into(),
                ..RunInput::default()
            },
        )
    };
    // §5.2 的顺序：第 7 条（密钥库可用）之前的原因先报。
    assert_eq!(
        code(run("show")),
        (ErrorCode::SECRET_COMMAND_NOT_GRANTED, Some("NONE".into()))
    );
    // 一条前六条都满足的授权（直接写库，摘要照算）：报密钥库不可用。
    let def = atm_vault::digest::Definition {
        project: "PA".into(),
        name: "plain".into(),
        program: system_cmd(),
        interpreter: None,
        argv: vec![],
        cwd: ".".into(),
        env: vec![],
        bindings: vec![],
        allow_extra_args: false,
        confirm: false,
        session: None,
        expires_at: None,
        timeout_s: 600,
    };
    let digest = def.def_digest();
    let program = system_cmd();
    svc.store()
        .write(move |tx| {
            tx.execute(
                "INSERT INTO vault_grants (id, project_id, name, program, interpreter, argv_json, cwd_rel,
                     allow_extra_args, env_json, bindings_json, confirm_each, session_id, expires_at, timeout_s,
                     def_digest, approved_digest, status, version, created_at, updated_at)
                 VALUES ('01JFZ8M2Q4G7R5T6Y8V9W0X1G1', 'PA', 'plain', ?1, NULL, '[]', '.', 0, '{}', '[]', 0, NULL,
                     NULL, 600, ?2, ?2, 'ACTIVE', 1, ?3, ?3)",
                params![program, digest, T0],
            )
        })
        .unwrap();
    assert_eq!(code(run("plain")).0, ErrorCode::VAULT_UNAVAILABLE);
    assert_eq!(
        svc.store()
            .read(
                |tx| tx.query_row("SELECT count(*) FROM vault_runs", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        0
    );
    let report = svc.vault_recover_runs(&system()).unwrap();
    assert_eq!(report.interrupted, 0);
}
