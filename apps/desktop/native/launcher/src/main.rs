//! Root launcher (`<installRoot>\AyanamiTaskManager.exe`, §3.1).
//!
//! Every stable entry lands here: Start-menu/desktop shortcuts, the Run value and the MCP
//! shim's wake-up. It holds no token and never talks to the service. Per start, in
//! milliseconds:
//!
//! 1. barrier — an unfinished install transaction makes it wait for the installer, or run
//!    `atm-setup --recover` if the installer died; RECOVERY_FAILED stops every start;
//! 2. read `app.json.current` and check that version's host exists;
//! 3. route — GUI starts are handed over without waiting; `--cli` and `--doctor` are run with
//!    inherited stdio and their exit code passed through; anything else is an error, never a
//!    GUI.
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

const GUI_ARGS: &[&str] = &["--background", "--random-startup-delay", "--agent-wake"];

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Gui,
    /// Inherited stdio, wait, pass the exit code through.
    Headless,
    Usage(String),
}

fn route(argv: &[String]) -> Route {
    match argv.first().map(String::as_str) {
        Some("--cli" | "--doctor") => Route::Headless,
        _ if argv.iter().all(|arg| GUI_ARGS.contains(&arg.as_str())) => Route::Gui,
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

/// `app.json` 指着的宿主 `app-<current>\AyanamiTaskManager.exe`（文件在不在由调用方看）；没有 `app.json` 是 `None`。
fn pointed(root: &Path) -> Result<Option<PathBuf>, atm_install_state::StateError> {
    Ok(atm_install_state::read_pointer(root)?.map(|pointer| {
        atm_install_state::app_dir_for(root, &pointer.current).join("AyanamiTaskManager.exe")
    }))
}

fn setup_candidates(root: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![root.join("atm-setup.exe")];
    if let Ok(Some(pointer)) = atm_install_state::read_pointer(root) {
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

/// The install root: the directory of this executable. Started through `<docsRoot>\current`,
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
    let (Ok(n), Ok(docs)) = (
        atm_install_state::startup::v3_root(),
        atm_install_state::docs_root(),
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
    let host = pointed(root).ok().flatten().filter(|host| host.is_file());
    let facts = Facts {
        install_busy,
        installed: host.is_some(),
        running: atm_install_state::ipc::primary_alive(&docs),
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
    let headless = match route(&argv) {
        Route::Usage(text) => {
            eprintln!("{text}");
            return 2;
        }
        Route::Gui => false,
        Route::Headless => true,
    };
    let Some(root) = root_dir() else {
        return 2;
    };
    if let Err(code) = barrier(&root, headless) {
        return code;
    }
    let mut host = match pointed(&root) {
        Ok(Some(host)) => host,
        Ok(None) => {
            return fail(
                headless,
                &i18n::no_installed_version(repair_entry_label()),
                3,
            );
        }
        Err(error) => {
            return fail(
                headless,
                &i18n::state_unreadable(&error.to_string(), repair_entry_label()),
                3,
            );
        }
    };
    if !host.is_file() {
        run_setup(&root, &["--recover", "--quiet"], true);
        // The recovery may have moved the pointer.
        host = match pointed(&root) {
            Ok(Some(host)) if host.is_file() => host,
            Err(error) => {
                return fail(
                    headless,
                    &i18n::state_unreadable(&error.to_string(), repair_entry_label()),
                    3,
                );
            }
            _ => {
                return fail(headless, &i18n::files_incomplete(repair_entry_label()), 3);
            }
        };
    }
    let mut command = Command::new(&host);
    command.args(&argv);
    if headless {
        // Inherited stdio: the host (and atm.exe behind it) talks to our caller.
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
    atm_install_state::stop_handle_inheritance();
    std::process::exit(real_main());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn the_pointer_names_the_host_and_an_unreadable_one_is_not_a_missing_one() {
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
        assert_eq!(pointed(&root).unwrap(), None);
        let pointer = root.join(atm_install_state::APP_POINTER);
        std::fs::write(&pointer, r#"{"current":"3.0.0"}"#).unwrap();
        assert_eq!(
            pointed(&root).unwrap(),
            Some(atm_install_state::app_dir_for(&root, "3.0.0").join("AyanamiTaskManager.exe"))
        );
        for damaged in [r#"{"current":"legacy:1.4.0"}"#, "{nope"] {
            std::fs::write(&pointer, damaged).unwrap();
            assert!(pointed(&root).is_err(), "{damaged}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn routes_cover_every_entry() {
        assert_eq!(route(&[]), Route::Gui);
        assert_eq!(
            route(&args(&["--background", "--random-startup-delay"])),
            Route::Gui
        );
        assert_eq!(route(&args(&["--agent-wake"])), Route::Gui);
        assert_eq!(route(&args(&["--cli", "status"])), Route::Headless);
        assert_eq!(route(&args(&["--doctor"])), Route::Headless);
        // Unknown input is an error, never a GUI start.
        for unknown in [&["--inspect"][..], &["--background", "x"]] {
            assert!(matches!(route(&args(unknown)), Route::Usage(_)));
        }
    }
}
