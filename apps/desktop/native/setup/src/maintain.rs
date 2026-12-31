//! `--repair`, `--uninstall`, `--status`: the non-transactional entry points.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use atm_install_state::{Outcome, Transaction, TxnKind, TxnState};

use crate::env::{self, Env};
use crate::fsx::{self, LinkState};
use crate::snapshot::{LinkSnapshot, ShortcutSnapshot, Snapshot};
use crate::txn::Setup;
use crate::{log, package, procs, quiesce, register, registry, shortcut, store};

fn io(error: std::io::Error) -> String {
    error.to_string()
}

/// Registrations as they are right now, shaped like a snapshot, so COMMIT's rules
/// (keep the Run arguments, keep a desktop shortcut only if the user has one) apply.
fn live(env: &Env) -> Result<Snapshot, String> {
    let mut shortcuts = Vec::new();
    for path in crate::snapshot::shortcut_paths(env) {
        shortcuts.push(ShortcutSnapshot {
            value: shortcut::read(&path)?,
            path,
        });
    }
    Ok(Snapshot {
        txn: "live".into(),
        pointer: None,
        root_files: Vec::new(),
        current_link: LinkSnapshot::Missing,
        uninstall: registry::read_key(&env.uninstall_key)?,
        run: registry::read_value(&env.run_key, env::RUN_VALUE)?,
        shortcuts,
        keepalive: crate::keepalive::Kept::Unknown,
    })
}

/// "ATM 修复": finish or undo an interrupted transaction — retrying a failed recovery from
/// the exact step it failed in — then make the root files, the `current` junction and the
/// registrations match `app.json.current` again.
pub fn repair(setup: &mut Setup) -> Result<(), String> {
    if let Some(mut txn) = setup.store.load(&setup.env).map_err(io)? {
        if txn.kind == TxnKind::Uninstall && !txn.is_terminal() {
            return Err(crate::i18n::REPAIR_UNINSTALLING.get().into());
        }
        // Without the step it failed in there is nothing to retry: the barrier below says so.
        if txn.outcome == Some(Outcome::RecoveryFailed) && txn.state != TxnState::Done {
            say!(
                "repair: retrying the recovery of {} at {:?} (undo {:?})",
                txn.id,
                txn.state,
                txn.undo
            );
            txn.outcome = None;
            setup.store.save(&txn).map_err(io)?;
        }
        if !txn.is_terminal() {
            let outcome = setup.recover()?;
            say!("repair: recovery finished with {outcome:?}");
            if outcome == Outcome::RecoveryFailed {
                return Err(crate::i18n::REPAIR_RECOVERY_FAILED.get().into());
            }
        }
    }
    // Nothing below may report success over a record that still bars every start.
    if let Some(txn) = setup.store.load(&setup.env).map_err(io)?
        && (!txn.is_terminal() || txn.outcome == Some(Outcome::RecoveryFailed))
    {
        return Err(crate::i18n::repair_barrier(
            &txn.id,
            &format!("{:?}", txn.state),
            &format!("{:?}", txn.outcome),
        ));
    }
    let pointer = setup
        .store
        .pointer(&setup.env)
        .map_err(io)?
        .ok_or(crate::i18n::REPAIR_NOT_INSTALLED.get())?;
    let app = setup.env.app_dir(&pointer.current);
    if !package::is_version_dir(&app) {
        return Err(crate::i18n::repair_version_missing(&pointer.current));
    }
    for (from, relative) in env::stable_sources(&app) {
        fsx::replace_file(&setup.env.install_root.join(relative), &from)
            .map_err(|error| format!("{relative}: {error}"))?;
    }
    fsx::retarget_junction(&setup.env.current_link(), &setup.env.install_root).map_err(io)?;
    // What COMMIT had left over (`commitPending`) is finished here too: a first install still owes its desktop shortcut.
    let pending = (setup.store.load(&setup.env).map_err(io)?).filter(|txn| txn.commit_pending);
    let first = pending.as_ref().is_some_and(|txn| txn.from.is_none());
    // No transaction: an existing entry keeps its name, a missing one follows the language.
    let repair = register::chosen_repair_name(&setup.env, None);
    register::commit(
        &setup.env,
        &pointer.current,
        &live(&setup.env)?,
        first,
        repair,
    )?;
    if let Some(mut txn) = pending {
        txn.commit_pending = false;
        setup.store.save(&txn).map_err(io)?;
    }
    say!("repair: {} consistent", pointer.current);
    Ok(())
}

fn launcher_running_from(env: &Env) -> bool {
    let me = std::env::current_exe().unwrap_or_default();
    fsx::is_within(&me, &env.install_root)
}

/// Uninstall keeps user data (§6) and is a transaction like the others (Codex P1-2): its
/// journal entry (state UNINSTALL) holds every start behind the barrier from before the
/// service is stopped until the files are gone, the lock is held for all of the deleting,
/// and a killed or incomplete uninstall is resumed by running it again. Run from inside the
/// install root, it re-runs itself from a temporary copy so the root can be deleted.
pub fn uninstall(env: &Env, quiet: bool, force: bool) -> Result<(), String> {
    if !quiet
        && !log::confirm(&crate::i18n::confirm_uninstall(
            &env.v3_root.display().to_string(),
        ))
    {
        return Err("UNINSTALL_CANCELLED".into());
    }
    if launcher_running_from(env) {
        return relaunch_from_temp(env, force);
    }
    let mut setup = Setup::open(env.clone(), crate::txn::Options { force, show: false })?;
    let mut txn = match setup.store.load(env).map_err(io)? {
        Some(txn) if txn.kind == TxnKind::Uninstall && !txn.is_terminal() => {
            say!("uninstall: resuming {}", txn.id);
            txn
        }
        existing => {
            if let Some(existing) = &existing
                && !existing.is_terminal()
                && existing.outcome != Some(Outcome::RecoveryFailed)
                && let Err(error) = setup.recover()
            {
                say!("uninstall: unfinished transaction not recovered ({error}); removing anyway");
            }
            let from = setup
                .store
                .pointer(env)
                .ok()
                .flatten()
                .map(|pointer| pointer.current);
            let mut txn = Transaction::new(
                store::new_txn_id(),
                from,
                "uninstall".into(),
                TxnKind::Uninstall,
            );
            txn.started_at_ms = store::now_ms();
            txn.snapshot_complete = true;
            say!("LOCK {} Uninstall {:?}", txn.id, txn.from);
            store::enter(&setup.store, &mut txn, TxnState::Uninstall).map_err(io)?;
            txn
        }
    };
    let left = remove_install(&setup)?;
    if !left.is_empty() {
        say!("uninstall incomplete; in use: {left:?}");
        return Err(crate::i18n::uninstall_incomplete(
            left.len(),
            &left[0].display().to_string(),
        ));
    }
    register::remove_uninstall_entry(env)?;
    store::finish(&setup.store, &mut txn, Outcome::Committed).map_err(io)?;
    remove_shared_names(env);
    drop(setup);
    crate::fault::pause_unlocked();
    finish_removal(env);
    // `state\` is gone by now (or kept by a newer setup's files): this line only reaches
    // stderr, or the temporary copy's own log.
    say!("uninstalled {}", env.install_root.display());
    Ok(())
}

/// Still holding the lock: the root `atm-setup.exe` and the journal. Both are names the
/// next setup writes as soon as *it* holds the lock (FENCE, LOCK), so once the lock is
/// released neither may be deleted by name — that would delete the next install's files
/// (Codex r2 P2-3). What fails here stays behind: harmless, the next FENCE replaces it.
fn remove_shared_names(env: &Env) {
    // Run from the Apps list, the root copy re-ran us from a temporary copy and is exiting.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while let Err(error) = fs::remove_file(env.setup()) {
        if error.kind() == std::io::ErrorKind::NotFound {
            break;
        }
        if std::time::Instant::now() >= deadline {
            say!("uninstall: {} stays ({error})", env::SETUP);
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let journal = env.state_dir().join(atm_install_state::JOURNAL);
    if let Err(error) = fs::remove_file(&journal)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        say!("uninstall: the finished journal stays ({error})");
    }
}

/// Everything of the install but `state\` (journal, lock) and `atm-setup.exe` (the Apps
/// list runs it to resume): service stopped, entry points removed, pointer first — from
/// that moment no start resolves a version — then the files. Returns what is still in use.
fn remove_install(setup: &Setup) -> Result<Vec<PathBuf>, String> {
    let env = &setup.env;
    quiesce::stop_service(env, true, Duration::from_secs(30))?;
    register::remove_entries(env)?;
    if let LinkState::Link(target) = fsx::link_state(&env.current_link())
        && fsx::same_path(&target, &env.install_root)
    {
        fs::remove_dir(env.current_link()).map_err(io)?;
    }
    setup.store.remove_pointer().map_err(io)?;
    let mut left = Vec::new();
    for entry in fsx::list_dir(&env.install_root) {
        let name = entry
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if name == atm_install_state::STATE_DIR || name == env::SETUP {
            continue;
        }
        remove_collecting(&entry, &env.install_root, &mut left);
    }
    if left.is_empty() {
        // The install's own records under state\, except the journal and the lock.
        for entry in fsx::list_dir(&env.state_dir()) {
            let name = entry
                .file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if name != atm_install_state::JOURNAL && name != atm_install_state::LOCK {
                remove_collecting(&entry, &env.install_root, &mut left);
            }
        }
    }
    Ok(left)
}

/// Guarded delete; what cannot go (held open by an Agent's MCP shim, say) is collected,
/// not fought over. Links are removed as links, never followed.
fn remove_collecting(path: &Path, root: &Path, left: &mut Vec<PathBuf>) {
    if fsx::remove_tree_within(path, root).is_ok() {
        return;
    }
    let is_real_dir = fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink());
    if is_real_dir {
        for child in fsx::list_dir(path) {
            remove_collecting(&child, root, left);
        }
        if fs::remove_dir(path).is_ok() {
            return;
        }
        if fsx::list_dir(path).is_empty() {
            left.push(path.to_path_buf());
        }
    } else if path.exists() || fs::symlink_metadata(path).is_ok() {
        left.push(path.to_path_buf());
    }
}

/// After the lock is released: the lock file and the two (by now empty) directories, no
/// other name. Each is safe against a setup that started in this instant: the lock file
/// cannot be deleted while that setup holds it (opened without sharing) and is recreated
/// when it takes it; a directory with anything of a new install in it is not empty, so
/// `remove_dir` fails instead of deleting it. No log line: it would recreate `state\`.
fn finish_removal(env: &Env) {
    let _ = fs::remove_file(env.state_dir().join(atm_install_state::LOCK));
    let _ = fs::remove_dir(env.state_dir());
    let _ = fs::remove_dir(&env.install_root);
}

fn relaunch_from_temp(env: &Env, force: bool) -> Result<(), String> {
    let me = std::env::current_exe().map_err(io)?;
    let temp = std::env::temp_dir().join(format!("atm-setup-uninstall-{}.exe", std::process::id()));
    fs::copy(&me, &temp).map_err(io)?;
    let mut args = vec!["--uninstall", "--quiet", "--from-temp"];
    if force {
        args.push("--force");
    }
    // Same environment: a drill's sandbox and data root carry over.
    procs::spawn(&temp, &args).map_err(io)?;
    let _ = env;
    Ok(())
}

/// The temporary copy deletes itself once it has exited.
pub fn schedule_self_delete() {
    let Ok(me) = std::env::current_exe() else {
        return;
    };
    let _ = spawn_hidden_cmd(&format!(
        "ping -n 3 127.0.0.1 >nul & del /f /q \"{}\"",
        me.display()
    ));
}

/// `cmd /d /c <command>` 在一个没有窗口的控制台里跑，它起的控制台子进程（ping）继承这个控制台。
/// 只能是 `CREATE_NO_WINDOW`：和 `DETACHED_PROCESS` 一起给时前者被系统忽略，cmd 没有控制台，
/// ping 只好自己新开一个——每次卸载桌面上弹一个 ping 窗口。
fn spawn_hidden_cmd(command: &str) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("cmd.exe")
        .raw_arg(format!("/d /c {command}"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
}

pub fn status(env: &Env) -> serde_json::Value {
    use atm_install_state::{read_journal, read_pointer};
    let pointer = read_pointer(&env.install_root);
    let journal = read_journal(&env.install_root);
    let unreadable = [pointer.as_ref().err(), journal.as_ref().err()]
        .into_iter()
        .flatten()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    serde_json::json!({
        "installRoot": env.install_root,
        "docsRoot": env.docs_root,
        "dataRoot": env.v3_root,
        "sandbox": env.sandbox,
        "pointer": pointer.ok().flatten(),
        "journal": journal.ok().flatten(),
        "unreadable": unreadable,
        "current": format!("{:?}", fsx::link_state(&env.current_link())),
        "service": quiesce::service(env).map(|proc| serde_json::json!({ "pid": proc.pid })),
        "lockHeld": atm_install_state::lock_held(&env.install_root),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use atm_install_state::{AppPointer, JOURNAL, LOCK};

    fn scratch_env(name: &str) -> Env {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("target")
            .join("setup-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dir = std::path::absolute(dir).unwrap();
        Env {
            install_root: dir.join("install"),
            docs_root: dir.join("docs"),
            v3_root: dir.join("v3-data"),
            start_menu_dir: dir.join("start-menu"),
            desktop_dir: dir.join("desktop"),
            // Never opened by these tests; a private name all the same.
            uninstall_key: r"Software\AyanamiTaskManagerUnitTest\Uninstall".into(),
            run_key: r"Software\AyanamiTaskManagerUnitTest\Run".into(),
            scheduler_dir: Some(dir.join("scheduler")),
            sandbox: true,
        }
    }

    fn cleanup(env: &Env) {
        let _ = fs::remove_dir_all(env.install_root.parent().unwrap());
    }

    /// A failed undo whose record does not say where it failed is never closed as COMMITTED, and
    /// neither is a record this setup cannot read.
    #[test]
    fn repair_never_reports_success_over_a_record_it_cannot_resume() {
        let env = scratch_env("repair-barrier");
        fs::create_dir_all(env.state_dir()).unwrap();
        let journal = env.state_dir().join(JOURNAL);
        fsx::write_json_atomic(
            &env.install_root.join(atm_install_state::APP_POINTER),
            &AppPointer {
                current: "3.0.0".into(),
                previous: None,
            },
        )
        .unwrap();
        let mut failed = Transaction::new(
            "t-old".into(),
            Some("3.0.0".into()),
            "3.0.1".into(),
            TxnKind::Install,
        );
        failed.state = TxnState::Done;
        failed.outcome = Some(Outcome::RecoveryFailed);
        let mut unknown = serde_json::to_value(&failed).unwrap();
        unknown["state"] = "FROM_LATER".into();
        for (record, code, detail) in [
            (
                serde_json::to_vec(&failed).unwrap(),
                "REPAIR_BARRIER_REMAINS:",
                "t-old",
            ),
            (
                serde_json::to_vec(&unknown).unwrap(),
                "STATE_UNREADABLE:",
                "FROM_LATER",
            ),
        ] {
            fs::write(&journal, &record).unwrap();
            let mut setup = Setup::open(
                env.clone(),
                crate::txn::Options {
                    force: false,
                    show: false,
                },
            )
            .unwrap();
            let error = repair(&mut setup).expect_err("repair must not report success");
            assert!(error.starts_with(code) && error.contains(detail), "{error}");
            drop(setup);
            assert_eq!(fs::read(&journal).unwrap(), record, "record left untouched");
        }
        let seen = status(&env);
        assert!(seen["journal"].is_null());
        assert!(
            seen["unreadable"].to_string().contains("FROM_LATER"),
            "{seen}"
        );
        cleanup(&env);
    }

    /// Codex r2 P2-3: once the lock is released, an uninstall deletes no name another setup
    /// writes — that setup may hold the lock and have written them already.
    #[test]
    fn uninstall_deletes_shared_names_only_under_its_lock() {
        let env = scratch_env("uninstall-names");
        let journal = env.state_dir().join(JOURNAL);
        let lock = store::acquire_lock(&env, Duration::from_secs(1)).unwrap();
        fs::write(env.setup(), b"ours").unwrap();
        fs::write(&journal, b"ours").unwrap();
        remove_shared_names(&env);
        assert!(!env.setup().exists() && !journal.exists());
        drop(lock);

        // The gap: the next setup takes the lock and writes its own files.
        let next = store::acquire_lock(&env, Duration::from_secs(1)).unwrap();
        fs::write(env.setup(), b"next").unwrap();
        fs::write(&journal, b"next").unwrap();
        finish_removal(&env);
        assert_eq!(fs::read(env.setup()).unwrap(), b"next");
        assert_eq!(fs::read(&journal).unwrap(), b"next");
        assert!(env.state_dir().join(LOCK).is_file(), "a held lock stays");
        drop(next);
        // …and a later finish over an install nobody left anything in removes it all.
        fs::remove_file(env.setup()).unwrap();
        fs::remove_file(&journal).unwrap();
        finish_removal(&env);
        assert!(!env.install_root.exists());
        cleanup(&env);
    }

    /// pid 属于 `pids` 的可见顶层窗口个数。
    fn visible_windows_of(pids: &[u32]) -> usize {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
        };
        struct Ctx<'a> {
            pids: &'a [u32],
            hits: usize,
        }
        unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> i32 {
            let ctx = unsafe { &mut *(lparam as *mut Ctx) };
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if ctx.pids.contains(&pid) && unsafe { IsWindowVisible(hwnd) } != 0 {
                ctx.hits += 1;
            }
            1
        }
        let mut ctx = Ctx { pids, hits: 0 };
        unsafe { EnumWindows(Some(each), &mut ctx as *mut Ctx as LPARAM) };
        ctx.hits
    }

    /// 自删除的 cmd 和它起的 ping 都不能在桌面上弹出窗口。
    #[test]
    fn the_self_delete_command_never_opens_a_console_window() {
        let mut cmd = spawn_hidden_cmd("ping -n 4 127.0.0.1 >nul").unwrap();
        let start = std::time::Instant::now();
        let mut ping = None;
        while ping.is_none() && start.elapsed() < Duration::from_secs(5) {
            ping = procs::snapshot().into_iter().find(|p| p.parent == cmd.id());
            std::thread::sleep(Duration::from_millis(20));
        }
        let ping = ping.expect("cmd never started ping");
        let pids = [cmd.id(), ping.pid];
        // 控制台窗口在子进程启动时就建好；再多看一会儿，防止晚到。
        let mut seen = 0;
        for _ in 0..25 {
            seen = seen.max(visible_windows_of(&pids));
            std::thread::sleep(Duration::from_millis(20));
        }
        procs::terminate(&ping.identity());
        let _ = cmd.kill();
        let _ = cmd.wait();
        assert_eq!(seen, 0, "a visible console window appeared for {pids:?}");
    }
}
