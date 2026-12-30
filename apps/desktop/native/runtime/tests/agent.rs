//! 真实的三段一起跑：开发用的 `atm-runtime`、真实的 atm-mcp 桥、一个只会调工具的 Agent。没有替身，也不碰真实的
//! 数据根。桥报的客户端身份要与服务按 pid 查到的逐刻度相同，否则下一次清扫就把活着的会话关掉。

#[path = "../../http/tests/support/bridge_process.rs"]
mod bridge_process;
mod support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use atm_store::publication::Layout;
use bridge_process::{Bridge, shim, standin};
use serde_json::{Value, json};
use support::*;

/// 开发运行时。用例失败时也结束它。
struct Runtime(Child);

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Runtime {
    fn start(n: &Path) -> Runtime {
        let log = std::fs::File::create(n.with_extension("log")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_atm-runtime"))
            .arg("--n")
            .arg(n)
            .arg("--legacy")
            .arg(n.with_extension("none"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        let descriptor = n.join("runtime").join("daemon.json");
        wait_for(|| {
            assert!(child.try_wait().unwrap().is_none(), "the runtime exited");
            std::fs::read(&descriptor)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .is_some_and(|d| d["pid"] == json!(child.id()))
        });
        Runtime(child)
    }
}

fn wait_for(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !check() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 桥按默认位置找数据根，只是用户目录换成 `home`：没有环境变量指给它，两边算出来的要是同一个。
fn default_root(home: &Path) -> PathBuf {
    let base = if cfg!(windows) {
        home.to_path_buf()
    } else {
        home.join("Library/Application Support")
    };
    std::fs::create_dir_all(&base).unwrap();
    base.join(atm_install_state::startup::V3_DIR_NAME)
}

fn at_home(home: &Path, mut command: Command) -> Command {
    let user = if cfg!(windows) {
        "LOCALAPPDATA"
    } else {
        "HOME"
    };
    command
        .args(["--profile", "core"])
        .env(user, home)
        .env_remove("ATM3_DATA_DIR")
        .env_remove("ATM_DATA_DIR");
    command
}

fn ok(b: &mut Bridge, tool: &str, args: Value) -> Value {
    let r = b.call(tool, args);
    assert_ne!(r["isError"], json!(true), "{tool}: {r}");
    r["structuredContent"].clone()
}

/// 这个客户端的会话在不在线。
fn state(n: &Path, client: &str) -> String {
    let db = rusqlite::Connection::open_with_flags(
        Layout::new(n).database(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    db.query_row(
        "SELECT connection_state || ' ' || COALESCE(retirement_reason, close_reason, '')
         FROM agent_sessions WHERE client_identity LIKE '%@' || ?1",
        [client],
        |r| r.get(0),
    )
    .unwrap()
}

fn git_repo(d: &Path) -> PathBuf {
    let repo = d.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(git.success());
    repo
}

#[test]
fn an_agent_works_through_the_real_bridge_and_stays_online_after_a_sweep() {
    let d = dir("agent");
    let (home, cwd) = (d.join("home"), git_repo(&d));
    let n = default_root(&home);
    let runtime = Runtime::start(&n);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&n).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "daemon.json holds the token in clear");
    }

    // 只给 cwd：不写 agent_id，之后也不带 session 与 project。
    let mut agent = Bridge::spawn(at_home(&home, Command::new(&shim().0)));
    agent.initialize("claude-code");
    let begun = ok(
        &mut agent,
        "atm_begin",
        json!({ "cwd": cwd, "allow_project_create": true }),
    );
    assert!(begun["session"].is_string(), "{begun}");
    assert_ne!(begun["session_required"], json!(true), "{begun}");
    let created = ok(
        &mut agent,
        "atm_task_create",
        json!({ "items": [{ "title": "写完它", "status": "IN_PROGRESS" }] }),
    );
    let task = created["refs"]["1"].as_str().unwrap().to_owned();
    ok(
        &mut agent,
        "atm_progress_add",
        json!({ "task_key": task, "summary": "写了一半" }),
    );

    // 另一个 Agent 的客户端是一个单独的进程，结束它。
    let mut c = Command::new(standin());
    c.arg(&shim().0);
    let mut crashed = Bridge::spawn(at_home(&home, c));
    crashed.initialize("codex-mcp-client");
    ok(&mut crashed, "atm_begin", json!({ "cwd": cwd }));
    drop(crashed);
    assert_eq!(state(&n, "codex-mcp-client"), "ONLINE ");

    // 运行时启动时先扫一轮。同一轮里关掉已经不在的那个，留着还在的这个。
    drop(runtime);
    let runtime = Runtime::start(&n);
    wait_for(|| state(&n, "codex-mcp-client") != "ONLINE ");
    assert_eq!(state(&n, "codex-mcp-client"), "CLOSED client exited");
    assert_eq!(state(&n, "claude-code"), "ONLINE ");

    // 服务换了一个进程，桥照样接得上；任务还是它的。
    ok(
        &mut agent,
        "atm_task_patch",
        json!({ "task_key": task, "operation": "complete", "evidence": ["写完了"] }),
    );
    ok(&mut agent, "atm_end", json!({ "summary": "收工" }));
    assert!(state(&n, "claude-code").starts_with("CLOSED"));
    drop(runtime);
}
