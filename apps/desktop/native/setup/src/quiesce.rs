//! QUIESCE / UNDO_STOP: stop the running service before the pointer moves.
//!
//! QUIT over the second-instance pipe: the host shuts the service down gracefully (lease
//! released, daemon.json cleared); `--force` terminates one that does not — by pid *and*
//! creation time, never by name.

use std::path::Path;
use std::time::{Duration, Instant};

use atm_install_state::ProcessIdentity;
use atm_install_state::ipc::{self, Command};

use crate::env::Env;
use crate::fsx;
use crate::procs::{self, Proc};

/// The process holding the service lease.
pub fn service(env: &Env) -> Option<Proc> {
    procs::find(env.lease_holder()?)
}

/// A host image of this install.
fn is_ours(proc: &Proc, install_root: &Path) -> bool {
    proc.image.as_ref().is_some_and(|image| {
        image
            .file_name()
            .is_some_and(|file| file.eq_ignore_ascii_case(crate::env::LAUNCHER))
            && fsx::is_within(image, install_root)
    })
}

/// The primary host as `N\runtime\host.json` records it — only if that process is alive,
/// started when the record says, and is a host image of this install.
pub fn recorded_host(env: &Env) -> Option<Proc> {
    let record = ipc::read_host_record(&env.v3_root)?;
    let proc = procs::find(record.pid)?;
    (proc.started_at_ms() == record.started_at_ms && is_ours(&proc, &env.install_root))
        .then_some(proc)
}

/// Any instance of this install: a lease holder, or a primary host without one yet — waiting
/// out `--random-startup-delay`, or restarting its service (Codex P1-1).
fn instance_alive(env: &Env) -> bool {
    service(env).is_some_and(|holder| is_ours(&holder, &env.install_root))
        || ipc::primary_alive(&env.docs_root)
}

fn wait_drained(env: &Env, target: Option<&ProcessIdentity>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !target.is_some_and(procs::alive) && !instance_alive(env) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Who quiesce waits for and, with `--force`, terminates: the lease holder, or — no lease but a
/// live primary — the recorded host. A recorded host that is a *different* process contradicts
/// the lease: fail closed rather than let a file widen what we may terminate.
fn quiesce_target(
    holder: Option<&Proc>,
    recorded: Option<&Proc>,
) -> Result<Option<ProcessIdentity>, String> {
    if let (Some(holder), Some(recorded)) = (holder, recorded)
        && (recorded.pid != holder.pid || recorded.created != holder.created)
    {
        return Err(format!(
            "QUIESCE_IDENTITY_MISMATCH: the lease holder ({}) is not the recorded host ({})",
            holder.pid, recorded.pid
        ));
    }
    Ok(holder.or(recorded).map(Proc::identity))
}

pub fn stop_service(env: &Env, force: bool, timeout: Duration) -> Result<(), String> {
    let holder = service(env);
    if let Some(holder) = &holder
        && !is_ours(holder, &env.install_root)
    {
        return Err(format!(
            "QUIESCE_FOREIGN_SERVICE: process {} serves this data root and is not a host of this install",
            holder.pid
        ));
    }
    if holder.is_none() && !ipc::primary_alive(&env.docs_root) {
        return Ok(());
    }
    let target = quiesce_target(holder.as_ref(), recorded_host(env).as_ref())?;
    let delivered = ipc::send(&env.docs_root, &Command::Quit, Duration::from_secs(5));
    say!(
        "quiesce: QUIT delivered={delivered} target={:?} leased={}",
        target.as_ref().map(|target| target.pid),
        holder.is_some()
    );
    if wait_drained(env, target.as_ref(), timeout) {
        return Ok(());
    }
    if !force {
        return Err("QUIESCE_TIMEOUT: the running ATM did not exit".into());
    }
    say!("quiesce: --force, terminating by identity");
    if let Some(target) = &target {
        procs::terminate(target);
    }
    if wait_drained(env, target.as_ref(), Duration::from_secs(10)) {
        Ok(())
    } else if ipc::primary_alive(&env.docs_root) {
        Err("QUIESCE_PRIMARY_UNKNOWN: a host holds the single-instance lock and is not the recorded one".into())
    } else {
        Err("QUIESCE_TERMINATE_FAILED".into())
    }
}

/// UNDO_STOP: the host setup itself started (START / ROLLBACK_START), and any service that
/// runs from `app_dir`.
///
/// Only returns `Ok` once they are gone (07 §8: a failed START confirms its process
/// exited before anything is rolled back). One still alive after the
/// terminate is an error: the undo step retries once, then the transaction is
/// RECOVERY_FAILED instead of switching versions under a live process.
pub fn stop_started(
    env: &Env,
    started: Option<&ProcessIdentity>,
    app_dir: &Path,
) -> Result<(), String> {
    if service(env)
        .and_then(|holder| holder.image)
        .is_some_and(|image| fsx::is_within(&image, app_dir))
    {
        stop_service(env, true, Duration::from_secs(30))?;
    }
    if let Some(started) = started
        && procs::alive(started)
    {
        let _ = ipc::send(&env.docs_root, &Command::Quit, Duration::from_secs(3));
        if !procs::wait_all_gone(std::slice::from_ref(started), Duration::from_secs(20)) {
            procs::terminate(started);
            confirm_gone(std::slice::from_ref(started), Duration::from_secs(10))?;
        }
    }
    // Probe or START leftovers from this version (setup started them; they are ours).
    let leftovers: Vec<ProcessIdentity> = procs::under(app_dir)
        .iter()
        .map(|proc| proc.identity())
        .collect();
    for proc in &leftovers {
        procs::terminate(proc);
    }
    confirm_gone(&leftovers, Duration::from_secs(10))
}

/// `Ok` once every one of `targets` has exited (within `timeout`); otherwise the ones still
/// running, by pid.
fn confirm_gone(targets: &[ProcessIdentity], timeout: Duration) -> Result<(), String> {
    if procs::wait_all_gone(targets, timeout) {
        return Ok(());
    }
    let alive: Vec<u32> = targets
        .iter()
        .filter(|proc| procs::alive(proc))
        .map(|proc| proc.pid)
        .collect();
    Err(format!(
        "UNDO_STOP: processes {alive:?} are still running after they were told to stop"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 07 §8：撤销之前确认进程真的退出了。还活着的照实报出来（undo 重试一次后 RECOVERY_FAILED），
    /// 不当作已经停了接着切版本。
    #[test]
    fn a_process_that_has_not_exited_is_reported_not_assumed_gone() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "ping", "-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let me = procs::find(child.id()).unwrap().identity();
        let still = confirm_gone(std::slice::from_ref(&me), Duration::from_millis(300));
        assert!(
            still
                .as_ref()
                .is_err_and(|e| e.contains(&me.pid.to_string())),
            "{still:?}"
        );
        procs::terminate(&me);
        let _ = child.wait();
        assert_eq!(
            confirm_gone(std::slice::from_ref(&me), Duration::from_secs(5)),
            Ok(())
        );
        assert_eq!(confirm_gone(&[], Duration::ZERO), Ok(()));
    }

    #[test]
    fn only_the_host_image_of_this_install_is_ours() {
        let root = PathBuf::from(r"C:\Users\u\AppData\Local\AyanamiTaskManagerDesktop");
        let host = |image: Option<PathBuf>| Proc {
            image,
            ..proc(10, 100)
        };
        let app = root.join("app-3.0.0");
        assert!(is_ours(
            &host(Some(app.join("AyanamiTaskManager.exe"))),
            &root
        ));
        for other in [
            // A portable copy on the same data root, another image, an image that cannot be read.
            Some(PathBuf::from(r"C:\Temp\AyanamiTaskManager.exe")),
            Some(app.join("atm-setup.exe")),
            None,
        ] {
            assert!(!is_ours(&host(other.clone()), &root), "{other:?}");
        }
    }

    fn proc(pid: u32, created: u64) -> Proc {
        Proc {
            pid,
            parent: 1,
            image: Some(PathBuf::from(r"C:\i\AyanamiTaskManager.exe")),
            created,
        }
    }

    #[test]
    fn the_target_is_the_lease_holder_or_the_recorded_host() {
        let holder = proc(10, 100);
        let pid = |target: Option<ProcessIdentity>| target.map(|t| t.pid);
        assert_eq!(pid(quiesce_target(Some(&holder), None).unwrap()), Some(10));
        assert_eq!(
            pid(quiesce_target(Some(&holder), Some(&holder)).unwrap()),
            Some(10)
        );
        assert_eq!(pid(quiesce_target(None, Some(&holder)).unwrap()), Some(10));
        assert_eq!(pid(quiesce_target(None, None).unwrap()), None);
    }

    #[test]
    fn a_recorded_host_that_contradicts_the_lease_fails_closed() {
        let holder = proc(10, 100);
        for recorded in [proc(11, 101), proc(10, 999)] {
            let refused = quiesce_target(Some(&holder), Some(&recorded));
            assert!(
                refused
                    .as_ref()
                    .is_err_and(|e| e.starts_with("QUIESCE_IDENTITY_MISMATCH")),
                "{refused:?}"
            );
        }
    }
}
