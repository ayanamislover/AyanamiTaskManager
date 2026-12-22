//! W5a：宿主与服务是同一个进程。
//!
//! - 静态守卫（W8a 起扩到整个 `src/`）：宿主的代码里没有任何 Node 入口——不监管 Node core（`core_process`、
//!   `Core::spawn`、`layout.core`、host-control 帧），不认 2.x 的打包布局（`atm-core.exe`、`core.mjs`、`cli.mjs`、
//!   `mcp-stdio.cjs`），不再替 Node 做 `--dpapi` / `--process-identity`。注释里提到这些不算。
//! - 真实进程：在合成的 LOCALAPPDATA 下后台启动开发版宿主。服务在宿主进程里开起来（`/health` 答的就是宿主的 pid），
//!   宿主没有任何子进程，旧根 `L` 一个文件也没写；QUIT 之后入口撤干净、进程退出码 0。
//! - 旧版没静止（`L\runtime\daemon.lock` 的持有者还活着）时不开任何入口，持有者走了之后再开。

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use atm_install_state::ipc;
use atm_install_state::procs::{self, Proc};
use serde_json::Value;

const HOST: &str = env!("CARGO_BIN_EXE_AyanamiTaskManager");

fn source(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn sources() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("list {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .map(|p| {
            let text =
                std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
            (p.file_name().unwrap().to_string_lossy().into_owned(), text)
        })
        .collect();
    out.sort();
    out
}

/// 产品代码：去掉文件末尾的 `#[cfg(test)] mod tests`（用例里会造 2.x 的布局当反例）和 `//` 注释（含文档注释）。
fn code(text: &str) -> String {
    let product = text
        .find("#[cfg(test)]\nmod tests")
        .map_or(text, |at| &text[..at]);
    product
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 代码里出现的 Node 入口痕迹。
fn node_references(text: &str) -> Vec<&'static str> {
    const FORBIDDEN: [&str; 13] = [
        "core_process",
        "Core::spawn",
        "CoreEvent",
        "layout.core",
        "core-stderr",
        "host-control",
        "CORE_EXIT_REJECTED",
        "atm-core.exe",
        "core.mjs",
        "cli.mjs",
        "mcp-stdio.cjs",
        "--dpapi",
        "--process-identity",
    ];
    let code = code(text);
    FORBIDDEN
        .into_iter()
        .filter(|needle| code.contains(needle))
        .collect()
}

#[test]
fn the_host_has_no_node_entry_left() {
    let files = sources();
    assert!(files.iter().any(|(name, _)| name == "app.rs"), "{files:?}");
    // 唯一的例外：旧 Agent 配置里的命令行 `AyanamiTaskManager.exe <L>\mcp-stdio.cjs`（ELECTRON_RUN_AS_NODE=1）
    // 要认出来、转给原生 shim（args.rs，从不运行那个脚本）。
    const ALLOWED: [(&str, &str); 1] = [("args.rs", "mcp-stdio.cjs")];
    for (name, text) in &files {
        let found: Vec<_> = node_references(text)
            .into_iter()
            .filter(|needle| !ALLOWED.contains(&(name.as_str(), *needle)))
            .collect();
        assert!(found.is_empty(), "{name} still references {found:?}");
    }
    // 阳性对照：守卫认得出 W4 时的监管写法、W7 时的打包布局与两个辅助入口；只在注释里提到不算。
    let w4 = "use crate::core_process::{CORE_EXIT_REJECTED, Core, CoreEvent, Launch, Spawn};\n\
              match Core::spawn(&self.layout.core, &self.layout.data_dir, spawn) {}";
    assert_eq!(
        node_references(w4),
        [
            "core_process",
            "Core::spawn",
            "CoreEvent",
            "layout.core",
            "CORE_EXIT_REJECTED"
        ]
    );
    let w7 = "let packaged_core = app_dir.join(\"runtime\").join(\"core.mjs\");\n\
              let node = app_dir.join(\"runtime\").join(\"atm-core.exe\");\n\
              pub const FLAG: &str = \"--dpapi\";\n\
              pub const FLAG: &str = \"--process-identity\";";
    assert_eq!(
        node_references(w7),
        ["atm-core.exe", "core.mjs", "--dpapi", "--process-identity"]
    );
    assert!(
        node_references("/// 2.x 的 runtime\\core.mjs 与 atm-core.exe\nlet x = 1; // --dpapi")
            .is_empty()
    );
    let with_tests =
        "let a = \"cli.mjs\";\n#[cfg(test)]\nmod tests {\n    let b = \"core.mjs\";\n}";
    assert_eq!(node_references(with_tests), ["cli.mjs"]);
}

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("host-single")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("local")).unwrap();
        Sandbox { root }
    }
    fn local(&self) -> PathBuf {
        self.root.join("local")
    }
    /// 没有覆盖时宿主用的两个根，都在合成的 LOCALAPPDATA 里。
    fn legacy(&self) -> PathBuf {
        self.local().join("AyanamiTaskManager")
    }
    fn n(&self) -> PathBuf {
        self.local().join("AyanamiTaskManager3")
    }

    fn host_log(&self) -> String {
        std::fs::read_to_string(self.n().join("logs").join("host.log")).unwrap_or_default()
    }

    fn start(&self) -> Running {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        let mut command = Command::new(HOST);
        command
            .arg("--background")
            .env("LOCALAPPDATA", self.local())
            .env("ATM_DEV_REPOSITORY_ROOT", repo)
            // 要是开了窗口，也不抢正在用电脑的人的焦点（host/src/app.rs background_window）。
            .env("ATM_BACKGROUND_WINDOW", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for key in ["ATM_DATA_DIR", "AYANAMI_TASK_DATA_DIR", "ATM3_DATA_DIR"] {
            command.env_remove(key);
        }
        Running(command.spawn().expect("start the host"))
    }
}

/// 用例失败（panic）时也结束自己拉起的宿主，不留给下一个用例或 cargo。
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_for<T>(timeout: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn descriptor(n: &Path) -> Option<Value> {
    let bytes = std::fs::read(n.join("runtime").join("daemon.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// 不要令牌的 `GET /health`。
fn health(port: u16) -> Option<Value> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(
        stream,
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;
    let (head, body) = response.split_once("\r\n\r\n")?;
    head.starts_with("HTTP/1.1 200").then_some(())?;
    serde_json::from_str(body.trim()).ok()
}

fn port_of(descriptor: &Value) -> u16 {
    descriptor["endpoint"]
        .as_str()
        .and_then(|e| e.strip_prefix("http://127.0.0.1:"))
        .and_then(|p| p.parse().ok())
        .expect("daemon.json endpoint")
}

/// 快照里这个进程的子进程。PID 会复用：早已退出的进程用过同一个 PID 时，它留下的子进程父 PID 也对得上
/// （CI 上把 VS 的 vctip.exe 算成了宿主的），所以只认启动时间不早于它的。
fn children_in(snapshot: &[Proc], pid: u32) -> Vec<&Proc> {
    let born = snapshot
        .iter()
        .find(|p| p.pid == pid)
        .map_or(0, Proc::started_at_ms);
    snapshot
        .iter()
        .filter(|p| p.parent == pid && p.pid != pid && p.started_at_ms() >= born)
        .collect()
}

#[test]
fn a_child_older_than_its_parent_belongs_to_an_earlier_owner_of_the_pid() {
    let proc = |pid, parent, seconds: u64| Proc {
        pid,
        parent,
        image: None,
        created: 133_000_000_000_000_000 + seconds * 10_000_000,
    };
    let snapshot = [proc(10, 4, 100), proc(11, 10, 90), proc(12, 10, 110)];
    let children: Vec<u32> = children_in(&snapshot, 10).iter().map(|p| p.pid).collect();
    assert_eq!(children, [12]);
}

fn quit_and_wait(sandbox: &Sandbox, Running(child): &mut Running) -> Option<i32> {
    assert!(
        ipc::send(
            &sandbox.legacy(),
            &ipc::Command::Quit,
            Duration::from_secs(5)
        ),
        "QUIT reaches the host over the pipe named after L"
    );
    let status = wait_for(Duration::from_secs(40), || child.try_wait().ok().flatten());
    status.and_then(|s| s.code())
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

#[test]
fn the_service_runs_inside_the_host_process() {
    let sandbox = Sandbox::new("serve");
    let mut child = sandbox.start();
    let pid = child.0.id();
    let started = wait_for(Duration::from_secs(60), || descriptor(&sandbox.n()));
    let Some(started) = started else {
        panic!(
            "no daemon.json under N within 60 s:\n{}",
            sandbox.host_log()
        );
    };
    assert_eq!(
        started["pid"].as_u64(),
        Some(u64::from(pid)),
        "daemon.json names the host"
    );
    assert_eq!(started["layout"], "single");
    let answer = health(port_of(&started)).expect("/health answers");
    assert_eq!(
        answer["pid"].as_u64(),
        Some(u64::from(pid)),
        "the service is the host process"
    );
    assert_eq!(answer["instanceId"], started["instanceId"]);

    // 单进程：没有 Node core、没有 atm-core.exe，也没有别的子进程（后台启动不建 WebView2）。
    let snapshot = procs::snapshot();
    let children = children_in(&snapshot, pid);
    assert!(children.is_empty(), "the host has children: {children:?}");

    // host.json 与宿主日志在 N；旧根 L 一个文件也没写。
    let record = ipc::read_host_record(&sandbox.n()).expect("N\\runtime\\host.json");
    assert_eq!(record.pid, pid);
    assert!(sandbox.n().join("logs").join("host.log").is_file());
    assert!(
        files_under(&sandbox.legacy()).is_empty(),
        "the host wrote into L: {:?}",
        files_under(&sandbox.legacy())
    );

    let code = quit_and_wait(&sandbox, &mut child);
    assert_eq!(code, Some(0), "QUIT ends the host cleanly");
    assert!(
        descriptor(&sandbox.n()).is_none(),
        "daemon.json is withdrawn on quit"
    );
    assert!(
        health(port_of(&started)).is_none(),
        "the old port no longer answers"
    );
}

/// 宿主的依赖声明打开 e2e 特性的地方（`features = [... "e2e" ...]` 或 `[features]` 里转发 `/e2e`）。
fn e2e_features(manifest: &str) -> Vec<String> {
    manifest
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter(|l| l.contains("\"e2e\"") || l.contains("/e2e\""))
        .map(str::to_owned)
        .collect()
}

/// P-012：e2e 的界面来源（`User{E2eTest}`）只在测试构建里。成功例：这次构建里 `E2E_SURFACE` 是 false，宿主的
/// 编译期断言在、依赖声明没打开 e2e。反例：依赖声明打开 e2e 的写法守卫认得出（阳性对照）；真被打开时宿主编译
/// 不过（`main.rs` 的 `const _: () = assert!`）。最终候选二进制的符号与监听检查在 W8 打包时绑定哈希。
#[test]
fn p012_the_host_is_never_built_with_the_e2e_surface() {
    const { assert!(!atm_domain::principal::E2E_SURFACE) };
    let main = source("main.rs");
    assert!(
        main.contains("const _: () = assert!(\n    !atm_domain::principal::E2E_SURFACE"),
        "the compile-time guard is in main.rs"
    );
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let found = e2e_features(&manifest);
    assert!(found.is_empty(), "host/Cargo.toml enables e2e: {found:?}");
    assert_eq!(
        e2e_features(
            "atm-domain = { path = \"../domain\", features = [\"e2e\"] }\n\
             [features]\nui = [\"atm-ui-bridge/e2e\"]\n# \"e2e\" in a comment"
        )
        .len(),
        2
    );
}

/// `fn on_second_instance` 的函数体（到下一个同级方法为止）。
fn second_instance_body(app: &str) -> &str {
    let start = app
        .find("fn on_second_instance")
        .expect("app.rs has on_second_instance");
    let rest = &app[start..];
    let end = rest[1..].find("\n    fn ").map_or(rest.len(), |i| i + 1);
    &rest[..end]
}

/// 第二实例的命令走到用户主体、界面分发或数据写入的痕迹（03 P-009：只能控制窗口和生命周期）。
/// smoke 构建的看门狗命令会让写线程卡住，但不写数据，不在此列。
fn user_paths(text: &str) -> Vec<&'static str> {
    const FORBIDDEN: [&str; 8] = [
        "webview(",
        "tray()",
        "trusted_ui",
        "Principal",
        ".dispatch(",
        "dispatch_ui",
        "dispatch_agents",
        ".write(",
    ];
    FORBIDDEN
        .into_iter()
        .filter(|needle| text.contains(needle))
        .collect()
}

/// P-009：第二实例（同一用户的另一个进程）把 Show / Navigate / Wake / Quit 交给主实例就退出，不开第二份服务；
/// 主实例处理这些命令时不构造 User，也不碰数据。
#[test]
fn a_second_instance_hands_its_command_over_and_leaves() {
    let app = source("app.rs");
    let body = second_instance_body(&app);
    assert!(body.contains("Command::Quit"), "{body}");
    let found = user_paths(body);
    assert!(found.is_empty(), "on_second_instance reaches {found:?}");
    // 阳性对照：守卫认得出「第二实例的命令走界面分发」的写法。
    let wrong = "let principal = atm_ui_bridge::webview(self.generation, self.epoch);\n\
                 ui.dispatch(&principal, request);";
    assert_eq!(user_paths(wrong), ["webview(", ".dispatch("]);

    let sandbox = Sandbox::new("second");
    let mut first = sandbox.start();
    let pid = first.0.id();
    let Some(started) = wait_for(Duration::from_secs(60), || descriptor(&sandbox.n())) else {
        panic!(
            "no daemon.json under N within 60 s:\n{}",
            sandbox.host_log()
        );
    };
    // 第二个进程（`--background` 是 Agent 唤醒）：交出命令、退出码 0，主实例照常服务。
    let mut second = sandbox.start();
    let exited = wait_for(Duration::from_secs(20), || {
        second.0.try_wait().ok().flatten()
    });
    assert_eq!(
        exited.and_then(|s| s.code()),
        Some(0),
        "the second instance hands over and exits"
    );
    let now = descriptor(&sandbox.n()).expect("the first instance still serves");
    assert_eq!(
        now["instanceId"], started["instanceId"],
        "no second service"
    );
    assert_eq!(now["pid"].as_u64(), Some(u64::from(pid)));
    assert_eq!(
        health(port_of(&now)).and_then(|h| h["pid"].as_u64()),
        Some(u64::from(pid))
    );
    assert_eq!(
        ipc::read_host_record(&sandbox.n()).map(|r| r.pid),
        Some(pid),
        "host.json still names the first instance"
    );

    // 另一个进程发 QUIT：主实例干净退出。
    assert_eq!(quit_and_wait(&sandbox, &mut first), Some(0));
    assert!(descriptor(&sandbox.n()).is_none());
}

#[test]
fn no_entry_opens_while_the_legacy_service_holds_its_lease() {
    let sandbox = Sandbox::new("legacy");
    // 2.x 服务的 lease：持有者就是本测试进程（pid 与创建时间都对得上，2.x 的锁没有 layout 字段）。
    let me = atm_install_state::procs::find(std::process::id()).unwrap();
    let ticks = atm_install_state::procs::filetime_to_dotnet_ticks(me.created);
    let runtime = sandbox.legacy().join("runtime");
    std::fs::create_dir_all(&runtime).unwrap();
    let lock = runtime.join("daemon.lock");
    std::fs::write(
        &lock,
        format!(
            r#"{{"pid":{},"processIdentity":{{"createdAtTicks":"{ticks}"}}}}"#,
            me.pid
        ),
    )
    .unwrap();

    let mut child = sandbox.start();
    let waited = wait_for(Duration::from_secs(20), || {
        std::fs::read_to_string(sandbox.n().join("logs").join("host.log"))
            .ok()
            .filter(|log| log.contains("WAIT_LEGACY_QUIESCE"))
    });
    assert!(
        waited.is_some(),
        "the host reports that it waits for the 2.x service"
    );
    assert!(
        descriptor(&sandbox.n()).is_none(),
        "no entry while 2.x holds its lease"
    );
    assert!(
        !sandbox.n().join("runtime").join("daemon.lock").exists(),
        "no 3.x lease either"
    );

    // 2.x 退出（lease 放掉）：宿主下一次检查时开起来。这个旧根没有数据，连它一起移走，走全新安装。
    std::fs::remove_dir_all(sandbox.legacy()).unwrap();
    let started = wait_for(Duration::from_secs(60), || descriptor(&sandbox.n()));
    assert!(
        started.is_some(),
        "the service opens once the 2.x service is gone:\n{}",
        sandbox.host_log()
    );
    assert_eq!(quit_and_wait(&sandbox, &mut child), Some(0));
}

/// 只有 2.x 的数据（ATM-D-806）：宿主停下、写下给桥与 CLI 看的原因，不开入口、不建库，旧数据一个字节不动。
#[test]
fn only_2x_data_stops_the_service_and_leaves_the_old_root_alone() {
    let sandbox = Sandbox::new("legacy-data");
    let registry = sandbox.legacy().join("registry").join("registry.sqlite");
    std::fs::create_dir_all(registry.parent().unwrap()).unwrap();
    std::fs::write(&registry, b"2.x data").unwrap();

    let mut child = sandbox.start();
    let notice = sandbox.n().join("runtime").join("legacy-data.json");
    assert!(
        wait_for(Duration::from_secs(60), || notice.is_file().then_some(())).is_some(),
        "{}",
        sandbox.host_log()
    );
    assert!(
        wait_for(Duration::from_secs(10), || sandbox
            .host_log()
            .contains("LEGACY_DATA_ONLY")
            .then_some(()))
        .is_some(),
        "{}",
        sandbox.host_log()
    );
    assert!(descriptor(&sandbox.n()).is_none(), "no entry");
    assert!(!sandbox.n().join("data").exists(), "no empty database");
    assert_eq!(quit_and_wait(&sandbox, &mut child), Some(0));
    assert_eq!(
        files_under(&sandbox.legacy()),
        std::slice::from_ref(&registry)
    );
    assert_eq!(std::fs::read(&registry).unwrap(), b"2.x data");
}
