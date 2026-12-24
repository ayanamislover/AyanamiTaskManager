#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! AyanamiTaskManager desktop host: a WebView2 window, the tray and the ATM 3 service in this
//! same process (W5a: `atm-runtime` is linked, no Node core). Replaces the Electron main process.

mod agents;
mod app;
mod args;
mod assets;
mod bridge;
mod child_env;
mod frame;
mod headless;
mod health;
mod i18n;
#[cfg(test)]
mod keepalive_guard;
mod language;
mod lifecycle;
mod notify;
mod paths;
mod probe;
mod service;
mod session_end;
mod single_instance;
mod tray;
mod ui_api;
mod update;
mod watchdog;
mod webview_frames;
mod win;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use atm_install_state::repair::repair_entry_label;
use atm_install_state::{Admission, Context, LaunchIntent};

// 正式宿主永远不带 e2e 的界面来源（09 §2）：e2e 适配器只在测试构建里，特性一旦被合并进宿主的构建就编译失败。
const _: () = assert!(
    !atm_domain::principal::E2E_SURFACE,
    "atm-host must never be built with atm-domain/e2e"
);

const INSTALLER_WAIT: Duration = Duration::from_secs(60);
const MAX_HOST_LOG_BYTES: u64 = 512 * 1024;
const HOST_LOG_FILES: usize = 3;

/// 宿主日志 `<N>\logs\host.log`：一行一条，令牌脱敏（`lifecycle::redact_line`），512 KiB × 3 轮换（W5g）。
pub fn log(data_dir: &Path, line: &str) {
    let dir = data_dir.join("logs");
    let _ = fs::create_dir_all(&dir);
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    let text = format!(
        "{secs} pid={} {}\n",
        std::process::id(),
        lifecycle::redact_line(line)
    );
    lifecycle::rotate(
        &dir,
        "host",
        "log",
        text.len() as u64,
        MAX_HOST_LOG_BYTES,
        HOST_LOG_FILES,
    );
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("host.log"))
    {
        let _ = file.write_all(text.as_bytes());
    }
}

fn message_box(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let text = win::wide(text);
    let title = win::wide("AyanamiTaskManager");
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

/// WebView2 and Node read these from the environment and would override what the host
/// configures (debug ports, browser args, user data folders). Remove them before any
/// thread or child exists. Returns the names it removed (never the values), for host.log.
fn scrub_own_environment() -> Vec<String> {
    let keys: Vec<_> = std::env::vars_os()
        .filter_map(|(key, _)| key.into_string().ok())
        .filter(|key| {
            let upper = key.to_ascii_uppercase();
            upper.starts_with("WEBVIEW2_") || upper == "NODE_OPTIONS"
        })
        .collect();
    for key in &keys {
        // SAFETY: single-threaded at this point, nothing else reads the environment.
        unsafe { std::env::remove_var(key) };
    }
    keys
}

fn relaunch_through(launcher: &Path, argv: &[String], headless: bool) -> i32 {
    if headless {
        // The caller (an Agent, a script) talks to this process: stdio and the exit code go
        // through to the current version's entry.
        return match Command::new(launcher).args(argv).status() {
            Ok(status) => status.code().unwrap_or(1),
            Err(error) => {
                eprintln!("ATM_CURRENT_VERSION_UNAVAILABLE: {error}");
                2
            }
        };
    }
    match Command::new(launcher).args(argv).spawn() {
        Ok(_) => 0,
        Err(error) => {
            message_box(&i18n::cannot_start_current(&error.to_string()));
            2
        }
    }
}

/// GUI starts explain in a message box; headless entries (CLI, MCP stdio) and hosts setup
/// started on stderr — a box nobody sees would hang an Agent's tool call.
fn refuse(unattended: bool, text: &str) {
    if unattended {
        eprintln!("ATM_INSTALL_STATE: {text}");
    } else {
        message_box(text);
    }
}

/// `atm-setup --recover --quiet`, like the root launcher's barrier: setup must not put up its own
/// box. A headless entry (an Agent's MCP stdio, the CLI) would wait on a modal nobody sees, and a
/// GUI start gets this host's own message (`refuse`) when recovery does not finish — setup's
/// details stay in `state\setup.log`.
fn run_recovery(install_root: &Path, app_dir: &Path) -> bool {
    let candidates = [
        install_root.join("atm-setup.exe"),
        app_dir.join("atm-setup.exe"),
    ];
    let Some(setup) = candidates.iter().find(|path| path.is_file()) else {
        return false;
    };
    Command::new(setup)
        .args(["--recover", "--quiet"])
        .status()
        .is_ok_and(|status| status.success())
}

/// §3.0 admission for installed layouts. Returns the exit code to stop with, if any.
/// §3.0 admission, for every physical entry — the headless ones too: a cached
/// `app-<old>\AyanamiTaskManager.exe --mcp-stdio` lands on the current version, and waits
/// out (or is refused by) an unfinished transaction like a GUI start.
fn admit(layout: &paths::Layout, parsed: &args::Args, argv: &[String]) -> Result<Context, i32> {
    let headless = parsed.headless.is_some();
    let intent = match (&parsed.txn_start, &parsed.health_probe) {
        (Some(txn), _) => LaunchIntent::TxnStart(txn.clone()),
        (None, Some(txn)) => LaunchIntent::Probe(txn.clone()),
        _ => LaunchIntent::Normal,
    };
    // A host setup started (`--txn-start`, `--health-probe`) has nobody in front of it: setup, or
    // the recovery that takes it over, reports how the transaction ended. Like a headless entry it
    // explains a refusal on stderr; a box here would sit on the desktop while that recovery
    // replaces this process (W8 drill: INSTALL_LOCK_BUSY under a running recovery).
    let unattended = headless || intent != LaunchIntent::Normal;
    let tell = |text: &str| {
        if unattended {
            log(&layout.v3_root, &format!("admission refused: {text}"));
        }
        refuse(unattended, text);
    };
    let started = Instant::now();
    let mut recovered = false;
    loop {
        let context = atm_install_state::detect_context(
            &layout.app_dir,
            &intent,
            atm_install_state::read_journal,
            atm_install_state::lock_held,
        );
        if !layout.packaged && context == Context::Unknown {
            return Ok(Context::Portable);
        }
        let decision = atm_install_state::admit(
            &context,
            atm_install_state::read_pointer,
            atm_install_state::read_journal,
            atm_install_state::lock_held,
        );
        match decision {
            Admission::Proceed => return Ok(context),
            Admission::RedirectToLauncher(root) => {
                return Err(relaunch_through(
                    &root.join("AyanamiTaskManager.exe"),
                    argv,
                    headless,
                ));
            }
            Admission::WaitForInstaller if started.elapsed() < INSTALLER_WAIT => {
                std::thread::sleep(Duration::from_millis(500));
            }
            Admission::WaitForInstaller => {
                tell(i18n::INSTALLING.get());
                return Err(3);
            }
            Admission::NeedsRecovery if !recovered => {
                recovered = true;
                let root = layout
                    .app_dir
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                if !run_recovery(&root, &layout.app_dir) {
                    tell(&i18n::install_state_incomplete(repair_entry_label()));
                    return Err(3);
                }
            }
            Admission::NeedsRecovery | Admission::RecoveryFailed => {
                tell(&i18n::install_unfinished(repair_entry_label()));
                return Err(3);
            }
            Admission::Reject(reason) => {
                log(&layout.v3_root, &format!("admission rejected: {reason}"));
                return Err(2);
            }
        }
    }
}

fn autostart_target(layout: &paths::Layout, context: &Context) -> PathBuf {
    match context {
        Context::InstalledNormal { install_root, .. } | Context::TxnStart { install_root, .. } => {
            install_root.join("AyanamiTaskManager.exe")
        }
        _ => layout.host_exe.clone(),
    }
}

/// `N\runtime\host.json`: who holds the primary mutex, so setup can stop this host by
/// identity even before the service lease exists (login delay, a slow start). Stale
/// records are harmless: setup checks pid *and* start time.
fn publish_host_record(v3_root: &Path) {
    let pid = std::process::id();
    let record = atm_install_state::ipc::HostRecord {
        pid,
        started_at_ms: health::process_started_at_ms(),
    };
    let Ok(body) = serde_json::to_value(&record) else {
        return;
    };
    if let Err(error) = health::write_atomically(&v3_root.join("runtime"), "host.json", &body) {
        log(v3_root, &format!("host record not written: {error}"));
    }
}

/// 用户自己启动：托盘「退出」留下的标记作废，熔断复位。熔断过的，用通知说明自动恢复为什么停过
/// （方案 §5：「下次由用户启动时，用通知说明原因」）。
fn keepalive_user_started(v3_root: &Path, lifecycle: &lifecycle::Lifecycle) {
    use atm_install_state::keepalive;
    keepalive::clear_user_quit(v3_root);
    let Some(breaker) = keepalive::reset_breaker(v3_root) else {
        return;
    };
    let exits = breaker.exits.len();
    lifecycle.record(
        lifecycle::Event::KeepaliveReset,
        &[("abnormalExits", serde_json::json!(exits))],
    );
    keepalive::log(
        v3_root,
        atm_install_state::handoff::now_ms(),
        &format!("Reset by the user's start ({exits} abnormal exits)"),
    );
    notify::show(
        v3_root,
        i18n::KEEPALIVE_RESET_TITLE.get(),
        &i18n::keepalive_reset_body(exits),
        None,
    );
}

fn real_main() -> i32 {
    let scrubbed = scrub_own_environment();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let electron_as_node =
        std::env::var_os("ELECTRON_RUN_AS_NODE").is_some_and(|value| value == "1");
    let parsed = match args::parse(&argv, electron_as_node) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    // Old Squirrel Update.exe may still call these during migration; nothing to do.
    if parsed.squirrel_event.is_some() {
        return 0;
    }
    let layout = match paths::resolve() {
        Ok(layout) => layout,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    // 准入阶段的提示（对话框、stderr）也按界面语言：先只读地解析一次，偏好文件留给主实例的 `language::start`。
    language::preview(&layout.v3_root);
    if let Some(txn) = &parsed.health_probe {
        // Decided before admission: an unbound probe must not fall into the GUI paths
        // (recovery prompt, redirect), get nothing, and leave nothing in the data root.
        let context = atm_install_state::detect_context(
            &layout.app_dir,
            &LaunchIntent::Probe(txn.clone()),
            atm_install_state::read_journal,
            atm_install_state::lock_held,
        );
        return match &context {
            Context::SetupProbe {
                install_root,
                version,
                txn,
            } => probe::run(&layout, install_root, version, txn),
            _ => 3,
        };
    }
    let context = match admit(&layout, &parsed, &argv) {
        Ok(context) => context,
        Err(code) => return code,
    };
    if let Some(mode) = &parsed.headless {
        return headless::run(&layout, mode);
    }
    let Some(primary) = single_instance::acquire(&layout.data_dir) else {
        let command = if parsed.agent_wake || parsed.background {
            single_instance::Command::Wake
        } else {
            single_instance::Command::Show
        };
        #[cfg(feature = "smoke")]
        let command = if parsed.smoke_quit {
            single_instance::Command::SmokeQuit
        } else {
            parsed.smoke_command.clone().unwrap_or(command)
        };
        single_instance::send(&layout.data_dir, &command, Duration::from_secs(5));
        return 0;
    };
    // ADR-018 第 2 节：首次运行在启动 runtime 之前写下偏好文件（含 hadData），之后解析一次界面语言。
    let language = language::start(&layout.v3_root);
    publish_host_record(&layout.v3_root);
    // 主实例记下清掉了哪些变量（只记名字）：安装态的验收凭它确认注入的 WebView2 参数真送到了宿主
    // （W8 关口 peer r15 P2-01）。
    if !scrubbed.is_empty() {
        log(
            &layout.v3_root,
            &format!("scrubbed from the environment: {}", scrubbed.join(", ")),
        );
    }
    notify::set_process_identity();
    let version =
        atm_install_state::product_version(&layout.app_dir).unwrap_or_else(|| "dev".into());
    // lifecycle（W5g）：只有主实例记；上次没有干净退出就在这里报出来。
    let lifecycle = lifecycle::install(layout.v3_root.join("logs"), &version);
    lifecycle::install_panic_hook(layout.v3_root.clone());
    lifecycle.start(parsed.background, parsed.agent_wake);
    // 保活（方案 §5、B1）：只有用户自己的启动才算数。登录自启与保活任务都是 `--background`，
    // Agent 唤醒和 setup 拉起也不是用户的意思。
    if !parsed.background && !parsed.agent_wake && !matches!(context, Context::TxnStart { .. }) {
        keepalive_user_started(&layout.v3_root, lifecycle);
    }
    let target = autostart_target(&layout, &context);
    // setup 拉起（`--txn-start`）：SERVICE_HEALTHY 见证由 runtime 在入口开好之后写。
    let handoff = match &context {
        Context::TxnStart {
            install_root, txn, ..
        } => Some(atm_runtime::Handoff {
            install_root: install_root.clone(),
            txn: txn.clone(),
        }),
        _ => None,
    };
    app::run(layout, parsed, primary, target, version, handoff, language)
}

fn main() {
    atm_install_state::stop_handle_inheritance();
    std::process::exit(real_main());
}
