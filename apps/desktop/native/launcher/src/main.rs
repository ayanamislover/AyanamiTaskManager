//! Root launcher (`<installRoot>\AyanamiTaskManager.exe`, de-electron plan v9 §3.1).
//!
//! Every stable entry lands here: Start-menu/desktop shortcuts, the Run value, the MCP
//! shim's wake-up, and old Agent commands resolved through `<dataDir>\current`. It holds
//! no token and never talks to the daemon. Per start, in milliseconds:
//!
//! 1. barrier — an unfinished install transaction makes it wait for the installer, or run
//!    `atm-setup --recover` if the installer died; RECOVERY_FAILED stops every start;
//! 2. read `app.json.current` and check that version's host exists;
//! 3. route — GUI starts are handed over without waiting; `--cli`/`--doctor`/`--mcp-stdio`
//!    and the Electron-as-node legacy form are run with inherited stdio and their exit code
//!    passed through; Squirrel events exit 0; anything else is an error, never a GUI.
//!
//! `--ensure-running` (the "AyanamiTaskManager 保活" scheduled task, every 5 minutes) is
//! answered before all of this: it decides and leaves — no waiting, no recovery, no dialog.
#![windows_subsystem = "windows"]

mod i18n;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use atm_install_state::Outcome;
use atm_install_state::keepalive::{self, Decision, Facts};
use atm_install_state::repair::repair_entry_label;

const INSTALLER_WAIT: Duration = Duration::from_secs(60);
const RECOVERY_WAIT: Duration = Duration::from_secs(300);
use atm_install_state::LEGACY_PREFIX;

const GUI_ARGS: &[&str] = &[
    "--background",
    "--random-startup-delay",
    "--agent-wake",
    "--squirrel-firstrun",
];
const SQUIRREL_EVENTS: &[&str] = &[
    "--squirrel-install",
    "--squirrel-updated",
    "--squirrel-uninstall",
    "--squirrel-obsolete",
];

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Gui(Vec<String>),
    /// Inherited stdio, wait, pass the exit code through.
    Headless(Vec<String>),
    Exit(i32),
    Usage(String),
}

fn route(argv: &[String], electron_run_as_node: bool) -> Route {
    let first = argv.first().map(String::as_str);
    if electron_run_as_node {
        // Validated again by the host; the launcher only decides "not a GUI".
        return Route::Headless(argv.to_vec());
    }
    match first {
        Some("--cli" | "--doctor" | "--mcp-stdio") => Route::Headless(argv.to_vec()),
        Some(event) if SQUIRREL_EVENTS.contains(&event) => Route::Exit(0),
        _ if argv.iter().all(|arg| GUI_ARGS.contains(&arg.as_str())) => Route::Gui(
            argv.iter()
                .filter(|arg| *arg != "--squirrel-firstrun")
                .cloned()
                .collect(),
        ),
        _ => Route::Usage(format!("unknown arguments {argv:?}")),
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn message(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW};
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(text).as_ptr(),
            wide("AyanamiTaskManager").as_ptr(),
            MB_OK | MB_ICONWARNING,
        )
    };
}

/// Headless callers (an Agent's MCP spawn, a terminal) must never get a modal dialog.
fn fail(headless: bool, text: &str, code: i32) -> i32 {
    eprintln!("ATM_LAUNCHER: {text}");
    if !headless {
        message(text);
    }
    code
}

/// `app.json` 指着什么。
#[derive(Debug, PartialEq, Eq)]
enum Pointed {
    /// 新式宿主 `app-<current>\AyanamiTaskManager.exe`（文件在不在由调用方看）。
    Host(PathBuf),
    /// `legacy:<1.x>`：装着的是 Electron 1.x，没有新式宿主可以启动。
    Legacy,
    /// 没有 `app.json`，或读不出来。
    Missing,
}

/// 读 `app.json` 并把 `legacy:` 分流出去，再拼宿主路径。首次读取和 `--recover` 之后的再读都只走这里：
/// 恢复期间指针可能变成 `legacy:`，直接拼会得到 `app-legacy:1.4.0`（冒号在 Windows 路径里是备用数据流）
/// （W4i peer r5 P2-01）。
fn pointed(root: &Path) -> Pointed {
    match atm_install_state::read_pointer(root) {
        Ok(Some(pointer)) if pointer.current.starts_with(LEGACY_PREFIX) => Pointed::Legacy,
        Ok(Some(pointer)) => Pointed::Host(
            atm_install_state::app_dir_for(root, &pointer.current).join("AyanamiTaskManager.exe"),
        ),
        _ => Pointed::Missing,
    }
}

fn setup_candidates(root: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![root.join("atm-setup.exe")];
    if let Ok(Some(pointer)) = atm_install_state::read_pointer(root)
        && !pointer.current.starts_with(LEGACY_PREFIX)
    {
        candidates
            .push(atm_install_state::app_dir_for(root, &pointer.current).join("atm-setup.exe"));
    }
    candidates
}

fn run_setup(root: &Path, args: &[&str], wait: bool) -> bool {
    for setup in setup_candidates(root) {
        if !setup.is_file() {
            continue;
        }
        let mut command = Command::new(&setup);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let Ok(mut child) = command.spawn() else {
            continue;
        };
        if !wait {
            return true;
        }
        let deadline = Instant::now() + RECOVERY_WAIT;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                return status.success();
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        return false;
    }
    false
}

/// The barrier (§3.0 installed-normal). `Err` is the exit code to use.
fn barrier(root: &Path, headless: bool) -> Result<(), i32> {
    let started = Instant::now();
    let mut recovered = false;
    loop {
        let journal = match atm_install_state::read_journal(root) {
            Ok(journal) => journal,
            Err(_) if !recovered => {
                recovered = true;
                run_setup(root, &["--recover", "--quiet"], true);
                continue;
            }
            Err(error) => {
                return Err(fail(
                    headless,
                    &i18n::state_unreadable(&error.to_string(), repair_entry_label()),
                    3,
                ));
            }
        };
        let Some(journal) = journal else {
            return Ok(());
        };
        if journal.outcome == Some(Outcome::RecoveryFailed) {
            return Err(fail(
                headless,
                &i18n::last_install_unfinished(repair_entry_label()),
                3,
            ));
        }
        if journal.is_terminal() {
            if journal.commit_pending {
                // Registrations left over by COMMIT: finish them in the background.
                run_setup(root, &["--repair", "--quiet"], false);
            }
            return Ok(());
        }
        if atm_install_state::lock_held(root) {
            if started.elapsed() >= INSTALLER_WAIT {
                return Err(fail(headless, i18n::INSTALLING.get(), 3));
            }
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        if recovered {
            return Err(fail(
                headless,
                &i18n::install_unfinished(repair_entry_label()),
                3,
            ));
        }
        recovered = true;
        run_setup(root, &["--recover", "--quiet"], true);
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// The install root: the directory of this executable. Started through `<dataDir>\current`,
/// that is the junction's target.
fn root_dir() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let me = std::fs::canonicalize(&me).unwrap_or(me);
    let me = PathBuf::from(me.to_string_lossy().trim_start_matches(r"\\?\"));
    me.parent().map(Path::to_path_buf)
}

/// `--ensure-running` (B1): decide and leave. An unfinished install transaction (the barrier)
/// means nothing is done here — no recovery, no dialog: that is the user's or setup's. Only
/// the version `app.json` points at is started, `--background`, out of the task's job. The
/// exit code is always 0 (the task history keeps no meaningless failures); what was decided
/// goes to `N\logs\keepalive.log`.
fn ensure_running(root: &Path) -> i32 {
    let (Ok(n), Ok(l)) = (
        atm_install_state::startup::v3_root(),
        atm_install_state::data_dir(),
    ) else {
        return 0;
    };
    let install_busy = atm_install_state::lock_held(root)
        || match atm_install_state::read_journal(root) {
            Ok(Some(journal)) => {
                !journal.is_terminal() || journal.outcome == Some(Outcome::RecoveryFailed)
            }
            Ok(None) => false,
            Err(_) => true,
        };
    let host = match atm_install_state::read_pointer(root) {
        Ok(Some(pointer)) if atm_install_state::startup::is_v3(&pointer.current) => Some(
            atm_install_state::app_dir_for(root, &pointer.current).join("AyanamiTaskManager.exe"),
        ),
        _ => None,
    }
    .filter(|host| host.is_file());
    let facts = Facts {
        install_busy,
        current_v3: host.is_some(),
        running: atm_install_state::ipc::primary_alive(&l),
        user_quit: keepalive::user_quit_applies(&n, keepalive::logon_id().as_deref()),
        last_exit: keepalive::last_exit(&n),
    };
    let mut breaker = keepalive::read_breaker(&n);
    let before = breaker.clone();
    let now = now_ms();
    let decision = keepalive::decide(&facts, &mut breaker, now);
    if breaker != before {
        let _ = keepalive::write_breaker(&n, &breaker);
    }
    let note = match (&decision, host) {
        (Decision::Running, _) => return 0,
        (Decision::Launch, Some(host)) => {
            match atm_install_state::procs::spawn(&host, &["--background"]) {
                Ok((_child, started)) => {
                    format!(
                        "Launch {} (pid {}) after {:?}",
                        host.display(),
                        started.pid,
                        facts.last_exit
                    )
                }
                Err(error) => format!("Launch failed: {error}"),
            }
        }
        (other, _) => format!("{other:?}"),
    };
    keepalive::log(&n, now, &note);
    0
}

fn real_main() -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.first().map(String::as_str) == Some(keepalive::ENSURE_RUNNING) {
        return match root_dir() {
            Some(root) if argv.len() == 1 => ensure_running(&root),
            _ => 2,
        };
    }
    resolve_language();
    let electron_as_node =
        std::env::var_os("ELECTRON_RUN_AS_NODE").is_some_and(|value| value == "1");
    let decision = route(&argv, electron_as_node);
    let headless = matches!(decision, Route::Headless(_));
    let args = match decision {
        Route::Exit(code) => return code,
        Route::Usage(text) => {
            eprintln!("{text}");
            return 2;
        }
        Route::Gui(args) | Route::Headless(args) => args,
    };
    let Some(root) = root_dir() else {
        return 2;
    };
    if let Err(code) = barrier(&root, headless) {
        return code;
    }
    let Pointed::Host(mut host) = pointed(&root) else {
        return fail(
            headless,
            &i18n::no_installed_version(repair_entry_label()),
            3,
        );
    };
    if !host.is_file() {
        run_setup(&root, &["--recover", "--quiet"], true);
        host = match pointed(&root) {
            Pointed::Host(host) if host.is_file() => host,
            Pointed::Legacy => {
                return fail(headless, i18n::RESTORED_LEGACY.get(), 3);
            }
            _ => {
                return fail(headless, &i18n::files_incomplete(repair_entry_label()), 3);
            }
        };
    }
    let mut command = Command::new(&host);
    command.args(&args);
    if headless {
        // Inherited stdio: the host (and the Node entry behind it) talks to our caller.
        match command.status() {
            Ok(status) => status.code().unwrap_or(1),
            Err(error) => fail(true, &format!("ATM_HOST_START_FAILED: {error}"), 1),
        }
    } else {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match command.spawn() {
            Ok(_) => 0,
            Err(error) => fail(false, &i18n::cannot_start(&error.to_string()), 1),
        }
    }
}

/// 界面语言（ADR-018 第 2 节）：`ATM_LANG` → `N` 的偏好文件 → Windows 显示语言，只读。
/// `--ensure-running` 不显示任何文字，不解析。
fn resolve_language() {
    let resolved = match atm_install_state::startup::v3_root() {
        Ok(n) => atm_locale::resolve(&n),
        Err(_) => atm_locale::resolve_with(
            &atm_locale::PrefsRead::Missing,
            std::env::var(atm_locale::ENV_VAR).ok().as_deref(),
            atm_locale::system_language,
        ),
    };
    atm_locale::set_current(resolved.lang);
}

fn main() {
    atm_install_state::stop_std_handle_inheritance();
    std::process::exit(real_main());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    /// W4i peer r5 P2-01：`app.json` 的 `legacy:` 指针不会被拼成宿主路径；普通版本指向 `app-<v>` 下的宿主。
    #[test]
    fn a_legacy_pointer_never_becomes_a_host_path() {
        let root = std::path::absolute(
            std::env::var_os("CARGO_TARGET_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target")),
        )
        .unwrap()
        .join("launcher-unit")
        .join("pointed");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(pointed(&root), Pointed::Missing);
        let write = |current: &str| {
            std::fs::write(
                root.join(atm_install_state::APP_POINTER),
                format!(r#"{{"current":"{current}"}}"#),
            )
            .unwrap();
        };
        write("legacy:1.4.0");
        assert_eq!(pointed(&root), Pointed::Legacy);
        write("3.0.0");
        assert_eq!(
            pointed(&root),
            Pointed::Host(
                atm_install_state::app_dir_for(&root, "3.0.0").join("AyanamiTaskManager.exe")
            )
        );
        std::fs::write(root.join(atm_install_state::APP_POINTER), b"{nope").unwrap();
        assert_eq!(pointed(&root), Pointed::Missing);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn routes_cover_every_old_and_new_entry() {
        assert_eq!(route(&[], false), Route::Gui(vec![]));
        assert_eq!(
            route(&args(&["--background", "--random-startup-delay"]), false),
            Route::Gui(args(&["--background", "--random-startup-delay"]))
        );
        assert_eq!(
            route(&args(&["--squirrel-firstrun"]), false),
            Route::Gui(vec![])
        );
        assert_eq!(
            route(&args(&["--squirrel-updated", "1.2.2"]), false),
            Route::Exit(0)
        );
        assert_eq!(
            route(&args(&["--mcp-stdio", "--profile", "core"]), false),
            Route::Headless(args(&["--mcp-stdio", "--profile", "core"]))
        );
        assert_eq!(
            route(&args(&[r"C:\d\mcp-stdio.cjs", "--profile", "memory"]), true),
            Route::Headless(args(&[r"C:\d\mcp-stdio.cjs", "--profile", "memory"]))
        );
        assert!(matches!(
            route(&args(&["--cli", "status"]), false),
            Route::Headless(_)
        ));
        // Unknown input is an error, never a GUI start.
        assert!(matches!(
            route(&args(&["--inspect"]), false),
            Route::Usage(_)
        ));
        assert!(matches!(
            route(&args(&["--background", "x"]), false),
            Route::Usage(_)
        ));
    }
}
