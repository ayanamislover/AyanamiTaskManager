//! The install/update state machine (de-electron plan v9 §6).
//!
//! Every state is persisted before its work runs (`store::enter`), every step is
//! idempotent, and every failure edge leads to a terminal outcome: COMMITTED, ABORTED
//! (nothing switched, the old service restarted if it had been running), ROLLED_BACK, or
//! RECOVERY_FAILED (a human runs "ATM 修复"). Restores always use the transaction's own
//! `from` and SNAPSHOT, never whatever `app.json.previous` happens to say.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use atm_install_state::handoff;
use atm_install_state::startup::WaitPolicy;
use atm_install_state::{AppPointer, Outcome, Transaction, TxnKind, TxnState};

use crate::env::{self, Env};
use crate::fault;
use crate::fsx;
use crate::legacy;
use crate::package::{self, Package};
use crate::procs;
use crate::quiesce;
use crate::register;
use crate::snapshot::{self, Snapshot};
use crate::store::{self, InstallLock, Store};
use atm_install_state::ipc;

const PROBE_TIMEOUT: Duration = Duration::from_secs(90);
/// How long a replay waits for the host an earlier attempt started. That host may never
/// serve: having lost its transaction it goes through normal admission, finds the journal
/// unfinished and blocks on its own `--recover` — which waits for this one (P1-7 replay).
const TAKEOVER_TIMEOUT: Duration = Duration::from_secs(20);
const QUIESCE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_SEAL_ROUNDS: u8 = 3;
const MAX_ATTEMPTS: u32 = 2;
/// Refusals over the data on this machine, not failures of the package: once the user has dealt
/// with the data the same package installs, so these never count as attempts.
const DATA_REFUSALS: [&str; 2] = ["LEGACY_DATA_ONLY", "V3_DATA_UNTRUSTED"];

pub struct Options {
    /// Terminate a service that will not quit (the user said so explicitly).
    pub force: bool,
    /// Start versions with their window (an update the user started from the app);
    /// otherwise in the background, as autostart would.
    pub show: bool,
}

pub struct Setup {
    pub env: Env,
    pub store: Store,
    options: Options,
    _lock: InstallLock,
}

type Step = Result<(), String>;

fn io(error: std::io::Error) -> String {
    error.to_string()
}

fn code(error: &str) -> String {
    error
        .split(|c: char| c == ':' || c.is_whitespace())
        .next()
        .unwrap_or("FAILED")
        .chars()
        .take(64)
        .collect()
}

/// `host` is the process that started this setup. A START host whose setup died before it
/// was admitted runs `--recover` itself and waits for it to finish: it writes no progress
/// until then, so taking over its wait would only wait out the first-progress budget.
/// Such a host is not a live START to take over: a forward replay undoes and stops it like
/// any other, and ROLLBACK_START replaces it at once instead of waiting out the takeover.
fn started_us(host: &atm_install_state::ProcessIdentity) -> bool {
    // Only the process snapshot carries the parent pid (`procs::find` does not).
    let me = std::process::id();
    procs::snapshot()
        .into_iter()
        .find(|proc| proc.pid == me)
        .is_some_and(|me| me.parent == host.pid && procs::alive(host))
}

/// Where a failed or interrupted forward path ends. Before SWITCH nothing changed:
/// ABORTED. After it, ROLLED_BACK — unless nothing was installed before: a first install
/// has nothing to roll back to, it is ABORTED as well (Codex P2-2).
fn failure_outcome(txn: &Transaction) -> Outcome {
    match txn.state {
        _ if txn.from.is_none() => Outcome::Aborted,
        TxnState::Fence | TxnState::Quiesce | TxnState::Seal => Outcome::Aborted,
        _ => Outcome::RolledBack,
    }
}

impl Setup {
    pub fn open(env: Env, options: Options) -> Result<Setup, String> {
        let lock = store::acquire_lock(&env, Duration::from_secs(10)).map_err(io)?;
        Ok(Setup {
            store: Store::new(&env),
            env,
            options,
            _lock: lock,
        })
    }

    fn enter(&self, txn: &mut Transaction, state: TxnState) -> Step {
        store::enter(&self.store, txn, state).map_err(io)?;
        if fault::fail_at(state) {
            return Err(format!("DRILL_FAIL_AT: {state:?}"));
        }
        Ok(())
    }

    // ---- attempts: the same target failing twice is not retried automatically ----

    fn attempts_path(&self) -> PathBuf {
        self.env.state_dir().join("attempts.json")
    }
    fn attempts(&self) -> std::collections::BTreeMap<String, u32> {
        fsx::read_json_limited(&self.attempts_path(), 64 * 1024)
            .ok()
            .flatten()
            .unwrap_or_default()
    }
    fn record_attempt(&self, version: &str, succeeded: bool) {
        let mut attempts = self.attempts();
        if succeeded {
            attempts.remove(version);
        } else {
            *attempts.entry(version.into()).or_default() += 1;
        }
        let _ = fsx::write_json_atomic(&self.attempts_path(), &attempts);
    }

    // ---- entry points ----

    /// Install, or update to, the version in `package`.
    pub fn install(&mut self, package: &Package, retry: bool) -> Result<Outcome, String> {
        // `main` asked before taking the lock; another setup may have finished since.
        if let Some(why) = legacy::refuse(&self.env) {
            return Err(why);
        }
        self.recover_if_needed()?;
        let to = package.manifest.version.clone();
        if !retry && self.attempts().get(&to).copied().unwrap_or(0) >= MAX_ATTEMPTS {
            return Err(format!(
                "INSTALL_REFUSED: {to} failed {MAX_ATTEMPTS} times; run with --retry after fixing the cause"
            ));
        }
        // PRECHECK (§6 step 1): no transaction exists yet; failure changes nothing.
        package::verify_archive(package).map_err(io)?;
        let webview = crate::webview2::check(&package.manifest.min_web_view2)?;
        say!("precheck: package {to} ok, WebView2 {webview}");
        self.check_disk(package)?;
        let pointer = self.store.pointer(&self.env).map_err(io)?;
        let from = pointer.as_ref().map(|pointer| pointer.current.clone());
        if from.as_deref() == Some(to.as_str()) {
            let installed = self.env.app_dir(&to);
            return match package::verify_tree(&package.manifest, &installed) {
                Ok(()) => Err(format!("ALREADY_INSTALLED: {to}")),
                Err(_) => Err(format!(
                    "SAME_VERSION_DIFFERENT_CONTENT: {to} is installed with other content; refusing"
                )),
            };
        }
        let target = self.env.app_dir(&to);
        let previous = pointer
            .as_ref()
            .and_then(|pointer| pointer.previous.clone());
        let mut reuse = false;
        if target.exists() {
            if legacy::is_electron_dir(&target) {
                // An Electron directory with this very version number: the old app itself.
                // Never staged over, never deleted.
                return Err(format!(
                    "PRECHECK_VERSION_IS_LEGACY: app-{to} is the Electron install; package a newer version"
                ));
            }
            if package::verify_tree(&package.manifest, &target).is_ok() {
                reuse = true;
            } else if previous.as_deref() == Some(to.as_str()) {
                return Err(format!(
                    "PRECHECK_PREVIOUS_DIFFERS: app-{to} is the previous version with other content"
                ));
            } else {
                // A leftover nobody points at (an aborted stage from an older setup).
                fsx::remove_tree_within(&target, &self.env.install_root).map_err(io)?;
            }
        }
        let mut txn = Transaction::new(store::new_txn_id(), from, to.clone(), TxnKind::Install);
        txn.started_at_ms = store::now_ms();
        txn.repair_shortcut = Some(register::chosen_repair_name(&self.env, None).into());
        txn.from_running = quiesce::service_running(&self.env);
        say!(
            "LOCK {} {:?} {:?} -> {to} (service running: {})",
            txn.id,
            txn.kind,
            txn.from,
            txn.from_running
        );
        self.enter(&mut txn, TxnState::Lock)?;
        self.cleanup_before(&txn);
        let outcome = self.forward(&mut txn, Some(package), reuse);
        let refused = txn
            .error
            .as_deref()
            .is_some_and(|code| DATA_REFUSALS.contains(&code));
        if !refused {
            self.record_attempt(
                &to,
                outcome
                    .as_ref()
                    .is_ok_and(|outcome| *outcome == Outcome::Committed),
            );
        }
        outcome
    }

    /// Active rollback to `app.json.previous` (an ordinary activation).
    pub fn rollback(&mut self) -> Result<Outcome, String> {
        self.recover_if_needed()?;
        let pointer = self
            .store
            .pointer(&self.env)
            .map_err(io)?
            .ok_or("ROLLBACK_NOT_INSTALLED")?;
        let previous = pointer.previous.clone().ok_or("ROLLBACK_NO_PREVIOUS")?;
        if let Some(why) = legacy::refuse_rollback(&previous) {
            return Err(why);
        }
        if !legacy::is_new_style_dir(&self.env.app_dir(&previous)) {
            return Err(format!("ROLLBACK_PREVIOUS_MISSING: app-{previous}"));
        }
        let mut txn = Transaction::new(
            store::new_txn_id(),
            Some(pointer.current.clone()),
            previous.clone(),
            TxnKind::Activate,
        );
        txn.started_at_ms = store::now_ms();
        txn.repair_shortcut = Some(register::chosen_repair_name(&self.env, None).into());
        txn.from_running = quiesce::service_running(&self.env);
        say!("LOCK {} Activate {} -> {previous}", txn.id, pointer.current);
        self.enter(&mut txn, TxnState::Lock)?;
        self.forward(&mut txn, None, true)
    }

    fn recover_if_needed(&mut self) -> Result<(), String> {
        if let Some(mut txn) = self.store.load(&self.env).map_err(io)? {
            let entry = atm_install_state::repair::repair_label(register::chosen_repair_name(
                &self.env,
                Some(&txn),
            ));
            if txn.outcome == Some(Outcome::RecoveryFailed) {
                return Err(crate::i18n::recovery_failed_run_repair(entry));
            }
            if !txn.is_terminal() {
                say!(
                    "found unfinished transaction {} at {:?}; recovering first",
                    txn.id,
                    txn.state
                );
                if self.recover()? == Outcome::RecoveryFailed {
                    return Err(crate::i18n::unfinished_not_undone(entry));
                }
            } else if txn.commit_pending {
                self.finish_commit(&mut txn);
            }
        }
        Ok(())
    }

    fn check_disk(&self, package: &Package) -> Step {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let probe = if self.env.install_root.exists() {
            self.env.install_root.clone()
        } else {
            self.env
                .install_root
                .parent()
                .map(PathBuf::from)
                .unwrap_or_default()
        };
        let mut free = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                fsx::wide(&probe).as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        // Staged copy + log/journal headroom; the zip already sits on this machine.
        let needed = package.manifest.unpacked_bytes + 64 * 1024 * 1024;
        if ok != 0 && free < needed {
            return Err(format!(
                "PRECHECK_DISK_FULL: {free} bytes free, {needed} needed"
            ));
        }
        Ok(())
    }

    // ---- the forward path ----

    fn forward(
        &mut self,
        txn: &mut Transaction,
        package: Option<&Package>,
        reuse: bool,
    ) -> Result<Outcome, String> {
        match self.forward_steps(txn, package, reuse) {
            Ok(()) => Ok(Outcome::Committed),
            Err(error) => {
                say!("{:?} failed: {error}", txn.state);
                txn.error = Some(code(&error));
                let outcome = self.fail(txn)?;
                Err(format!("{error} (outcome {outcome:?})"))
            }
        }
    }

    fn forward_steps(
        &mut self,
        txn: &mut Transaction,
        package: Option<&Package>,
        reuse: bool,
    ) -> Step {
        let to = txn.to.clone();
        let target = self.env.app_dir(&to);
        // STAGE (§6 step 3)
        self.enter(txn, TxnState::Stage)?;
        if !reuse {
            let package = package.ok_or("STAGE_WITHOUT_PACKAGE")?;
            let staging = self
                .env
                .txn_dir(&txn.id)
                .join("staging")
                .join(format!("app-{to}"));
            if staging.exists() {
                fsx::remove_tree_within(&staging, &self.env.install_root).map_err(io)?;
            }
            package::extract(package, &staging).map_err(io)?;
            txn.staged = true;
            self.store.save(txn).map_err(io)?;
            fsx::move_path(&staging, &target).map_err(io)?;
            say!(
                "STAGE app-{to} verified ({} files)",
                package.manifest.files.len()
            );
        }
        // PROBE (§6 step 4): read-only, alongside the running old version.
        self.enter(txn, TxnState::Probe)?;
        self.probe(txn)?;
        // SNAPSHOT (§6 step 5)
        self.enter(txn, TxnState::Snapshot)?;
        let pointer = self.store.pointer(&self.env).map_err(io)?;
        let snap = snapshot::take(&self.env, &txn.id, pointer)?;
        txn.snapshot_complete = true;
        self.store.save(txn).map_err(io)?;
        // FENCE → QUIESCE → SEAL, at most three rounds (§6 steps 6–8a).
        loop {
            txn.seal_rounds += 1;
            self.enter(txn, TxnState::Fence)?;
            self.fence(txn)?;
            self.enter(txn, TxnState::Quiesce)?;
            quiesce::stop_new_style(&self.env, self.options.force, QUIESCE_TIMEOUT)?;
            self.enter(txn, TxnState::Seal)?;
            match self.seal(txn) {
                Ok(()) => break,
                Err(error) if txn.seal_rounds < MAX_SEAL_ROUNDS => {
                    say!(
                        "SEAL round {} not established: {error}; again",
                        txn.seal_rounds
                    );
                }
                Err(error) => return Err(format!("SEAL_FAILED: {error}")),
            }
        }
        // SWITCH (§6 step 9)
        self.enter(txn, TxnState::Switch)?;
        self.store
            .set_pointer(&AppPointer {
                current: to.clone(),
                previous: txn.from.clone(),
            })
            .map_err(io)?;
        say!("SWITCH app.json.current = {to}");
        // START (§6 step 10)
        self.enter(txn, TxnState::Start)?;
        self.start(txn, &to)?;
        // COMMIT (§6 step 11)
        self.enter(txn, TxnState::Commit)?;
        self.commit(txn, &snap);
        Ok(())
    }

    fn probe(&self, txn: &Transaction) -> Step {
        let host = self.env.app_dir(&txn.to).join(env::LAUNCHER);
        let report_path = self.env.health_dir().join(format!("probe-{}.json", txn.id));
        let _ = fs::remove_file(&report_path);
        let (mut child, identity) =
            procs::spawn(&host, &["--health-probe", "--txn", &txn.id]).map_err(io)?;
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(io)? {
                break status;
            }
            if Instant::now() >= deadline {
                procs::terminate(&identity);
                return Err("PROBE_TIMEOUT".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let report: Option<serde_json::Value> =
            fsx::read_json_limited(&report_path, 256 * 1024).map_err(io)?;
        let Some(report) = report else {
            return Err(format!("PROBE_NO_REPORT: host exited {:?}", status.code()));
        };
        say!("PROBE report: {report}");
        if status.code() != Some(0) || report.get("ok") != Some(&serde_json::Value::Bool(true)) {
            let code = report
                .get("code")
                .and_then(|code| code.as_str())
                .unwrap_or("PROBE_FAILED");
            return Err(match code {
                "LEGACY_DATA_ONLY" => {
                    crate::i18n::legacy_data_only(legacy::LAST_CONVERTING_VERSION)
                }
                "V3_DATA_UNTRUSTED" => {
                    crate::i18n::data_untrusted(&self.env.v3_root.display().to_string())
                }
                _ => format!("PROBE_FAILED: {code}"),
            });
        }
        Ok(())
    }

    fn fence(&self, txn: &Transaction) -> Step {
        let source = self.env.app_dir(&txn.to);
        for (from, relative) in env::stable_sources(&source) {
            fsx::replace_file(&self.env.install_root.join(relative), &from)
                .map_err(|error| format!("FENCE_ROOT_FILE: {relative}: {error}"))?;
        }
        fsx::retarget_junction(&self.env.current_link(), &self.env.install_root)
            .map_err(|error| format!("FENCE_CURRENT: {error}"))?;
        say!("FENCE root files and current -> install root");
        Ok(())
    }

    /// SEAL (§6 step 8a): (i) the root files are the new ones, (ii) no old service or lease holder
    /// is alive, (iii) `current` points at the install root — re-established every round.
    fn seal(&self, txn: &Transaction) -> Step {
        for (from, relative) in env::stable_sources(&self.env.app_dir(&txn.to)) {
            let root = self.env.install_root.join(relative);
            if fsx::sha256_file(&root).ok() != fsx::sha256_file(&from).ok() {
                return Err(format!("(i) {relative} is not the new file"));
            }
        }
        if let Some((proc, _)) = quiesce::service(&self.env) {
            return Err(format!("(ii) lease still held by pid {}", proc.pid));
        }
        if ipc::primary_alive(&self.env.data_dir) {
            return Err("(ii) a host still holds the single-instance lock".into());
        }
        fsx::retarget_junction(&self.env.current_link(), &self.env.install_root)
            .map_err(|error| format!("(iii) {error}"))?;
        match fsx::link_state(&self.env.current_link()) {
            fsx::LinkState::Link(target) if fsx::same_path(&target, &self.env.install_root) => {
                Ok(())
            }
            other => Err(format!("(iii) current is {other:?}")),
        }
    }

    /// ROLLBACK_START (§6 UNDO_RESTART, with the dual-process witness): how an undo (step 3)
    /// brings `from` back (Codex r2 P1-1).
    ///
    /// A replay first takes over the host an earlier attempt started (`txn.started`) and
    /// waits for its witness; a host that never serves is stopped by identity and replaced.
    /// Whatever else serves now was not started by this transaction — a live lease or primary
    /// proves nothing about it — so it is stopped and ours started, under ROLLBACK_START
    /// with `target`/`step` as the undo progress a successor resumes from.
    fn rollback_start(&self, txn: &mut Transaction, from: &str, target: Outcome, step: u8) -> Step {
        if let Some(started) = self.started_host(txn, from) {
            let waited = if started_us(&started) {
                // It is blocked on this very recovery: it cannot serve before we finish.
                Err("it started this recovery and waits for it".to_owned())
            } else {
                say!(
                    "ROLLBACK_START: taking over host {} started earlier",
                    started.pid
                );
                let policy = WaitPolicy {
                    first_progress: TAKEOVER_TIMEOUT,
                    ..WaitPolicy::default()
                };
                self.await_healthy(txn, from, &started, policy)
            };
            match waited {
                Ok(()) => return Ok(()),
                Err(error) => {
                    say!(
                        "ROLLBACK_START: host {} never served ({error}); replacing it",
                        started.pid
                    );
                    procs::terminate(&started);
                    if !procs::wait_all_gone(
                        std::slice::from_ref(&started),
                        Duration::from_secs(10),
                    ) {
                        return Err(format!(
                            "ROLLBACK_START_TAKEOVER: host {} did not exit",
                            started.pid
                        ));
                    }
                }
            }
        }
        quiesce::stop_new_style(&self.env, true, Duration::from_secs(30))?;
        store::enter_undo(&self.store, txn, TxnState::RollbackStart, target, step).map_err(io)?;
        self.start(txn, from)
    }

    fn start(&self, txn: &mut Transaction, version: &str) -> Step {
        let host = self.env.app_dir(version).join(env::LAUNCHER);
        let _ = fs::remove_file(
            self.env
                .health_dir()
                .join(format!("service-{}.json", txn.id)),
        );
        let args: &[&str] = if self.options.show {
            &["--txn-start", &txn.id]
        } else {
            &["--txn-start", &txn.id, "--background"]
        };
        let (_child, identity) = procs::spawn(&host, args).map_err(io)?;
        txn.started = Some(identity.clone());
        self.store.save(txn).map_err(io)?;
        fault::after_spawn(txn.state, &self.env, &identity);
        self.await_healthy(txn, version, &identity, fault::wait_policy())
    }

    /// The host this transaction started for `version`, if a replay finds it still alive:
    /// take it over instead of starting a second one, which would only hand off to the
    /// first through the single-instance pipe and exit (Codex P1-7).
    fn started_host(
        &self,
        txn: &Transaction,
        version: &str,
    ) -> Option<atm_install_state::ProcessIdentity> {
        let started = txn.started.clone()?;
        let dir = self.env.app_dir(version);
        (procs::alive(&started) && fsx::is_within(std::path::Path::new(&started.image), &dir))
            .then_some(started)
    }

    /// Wait for SERVICE_HEALTHY (07 §8): only the witness counts as health. Progress that this
    /// transaction's own process writes into `N\runtime\startup-progress.json` (a 3.0–3.5 host an
    /// undo brings back may; this version writes none) keeps the wait
    /// going past `first_progress` (up to `cap`) while it moves; `stall` without movement is
    /// STUCK. Progress from another txn or process — a recycled pid included — is ignored, so a
    /// setup restarted mid-conversion takes the wait over from the same process (F15–F18).
    fn await_healthy(
        &self,
        txn: &Transaction,
        version: &str,
        identity: &atm_install_state::ProcessIdentity,
        policy: WaitPolicy,
    ) -> Step {
        let health_dir = self.env.health_dir();
        let ledger = self.env.txn_dir(&txn.id).join(handoff::LEDGER_FILE);
        handoff::await_healthy(
            &handoff::Await {
                health_dir: &health_dir,
                v3_root: &self.env.v3_root,
                ledger: &ledger,
                txn: &txn.id,
                version,
                identity,
                policy,
                poll: Duration::from_millis(250),
            },
            &mut |line| say!("{line}"),
        )
    }

    /// COMMIT never rolls back: the service is healthy. Registration failures leave
    /// `commitPending` for the launcher/setup to finish later (§6 step 11).
    fn commit(&self, txn: &mut Transaction, snap: &Snapshot) {
        let first_install = txn.from.is_none();
        let repair = register::chosen_repair_name(&self.env, Some(txn));
        let mut result = register::commit(&self.env, &txn.to, snap, first_install, repair);
        if let Err(error) = &result {
            say!("COMMIT registration failed once: {error}; retrying");
            result = register::commit(&self.env, &txn.to, snap, first_install, repair);
        }
        txn.commit_pending = result.is_err();
        if let Err(error) = result {
            say!("COMMIT pending: {error}");
        }
        let _ = store::finish(&self.store, txn, Outcome::Committed);
        say!(
            "COMMITTED {} -> {}",
            txn.from.as_deref().unwrap_or("(none)"),
            txn.to
        );
    }

    // ---- failure: early abort or the undo path ----

    fn fail(&mut self, txn: &mut Transaction) -> Result<Outcome, String> {
        let early = !txn.snapshot_complete
            || matches!(
                txn.state,
                TxnState::Lock | TxnState::Stage | TxnState::Probe | TxnState::Snapshot
            );
        if early {
            return self.early_abort(txn);
        }
        self.undo(txn, failure_outcome(txn), 1)
    }

    /// Undo step 0 (§6): nothing outside this transaction's own staging was touched.
    fn early_abort(&mut self, txn: &mut Transaction) -> Result<Outcome, String> {
        let target = self.env.app_dir(&txn.to);
        for proc in procs::under(&target) {
            if proc.started_at_ms() >= txn.started_at_ms {
                procs::terminate(&proc.identity());
            }
        }
        let staging = self.env.txn_dir(&txn.id).join("staging");
        let _ = fsx::remove_tree_within(&staging, &self.env.install_root);
        if txn.staged {
            fsx::remove_tree_within(&target, &self.env.install_root).map_err(io)?;
        }
        store::finish(&self.store, txn, Outcome::Aborted).map_err(io)?;
        say!("ABORTED early: {}", txn.error.as_deref().unwrap_or("?"));
        Ok(Outcome::Aborted)
    }

    pub fn undo(
        &mut self,
        txn: &mut Transaction,
        target: Outcome,
        from_step: u8,
    ) -> Result<Outcome, String> {
        let snap = snapshot::load(&self.env, &txn.id)?;
        let mut step = from_step.max(1);
        while step <= 3 {
            store::enter_undo(&self.store, txn, TxnState::Undo, target, step).map_err(io)?;
            let attempt = |setup: &mut Self, txn: &mut Transaction| {
                if fault::fail_undo(step) {
                    return Err(format!("DRILL_FAIL_UNDO: {step}"));
                }
                setup.undo_step(txn, &snap, step)
            };
            let mut result = attempt(self, txn);
            if let Err(error) = &result {
                say!("UNDO step {step} failed once: {error}; retrying");
                result = attempt(self, txn);
            }
            if let Err(error) = result {
                say!("RECOVERY_FAILED at undo step {step}: {error}");
                txn.error = Some(code(&error));
                store::recovery_failed(&self.store, txn).map_err(io)?;
                return Ok(Outcome::RecoveryFailed);
            }
            step += 1;
        }
        store::finish(&self.store, txn, target).map_err(io)?;
        say!(
            "{target:?}: back to {}",
            txn.from.as_deref().unwrap_or("(nothing installed)")
        );
        Ok(target)
    }

    fn undo_step(&mut self, txn: &mut Transaction, snap: &Snapshot, step: u8) -> Step {
        let to_dir = self.env.app_dir(&txn.to);
        match step {
            // UNDO_STOP
            1 => quiesce::stop_started(&self.env, txn.started.as_ref(), &to_dir),
            // UNDO_RESTORE
            2 => {
                match &snap.pointer {
                    Some(pointer) => self.store.set_pointer(pointer).map_err(io)?,
                    None => self.store.remove_pointer().map_err(io)?,
                }
                snapshot::restore_root_files(&self.env, snap)?;
                snapshot::restore_current_link(&self.env, snap)?;
                snapshot::restore_registrations(&self.env, snap)?;
                let keep = snap.pointer.as_ref().is_some_and(|pointer| {
                    pointer.current == txn.to
                        || pointer.previous.as_deref() == Some(txn.to.as_str())
                });
                if txn.staged && !keep {
                    fsx::remove_tree_within(&to_dir, &self.env.install_root).map_err(io)?;
                }
                Ok(())
            }
            // UNDO_RESTART (ROLLBACK_START, with the dual-process witness; a live lease alone
            // proves nothing).
            3 => {
                if !txn.from_running {
                    return Ok(());
                }
                let Some(from) = txn.from.clone() else {
                    return Ok(());
                };
                let target = txn.undo.map(|undo| undo.target).unwrap_or(Outcome::Aborted);
                self.rollback_start(txn, &from, target, 3)
            }
            _ => Ok(()),
        }
    }

    // ---- recovery dispatch (§6 table) ----

    pub fn recover(&mut self) -> Result<Outcome, String> {
        let Some(mut txn) = self.store.load(&self.env).map_err(io)? else {
            return Ok(Outcome::Committed);
        };
        say!(
            "recover {} at {:?} (undo {:?})",
            txn.id,
            txn.state,
            txn.undo
        );
        if let Some(why) = legacy::older_transaction(&txn) {
            return Err(why);
        }
        // Only "ATM 修复" retries a failed recovery (it clears the outcome first).
        if txn.outcome == Some(Outcome::RecoveryFailed) {
            return Ok(Outcome::RecoveryFailed);
        }
        if txn.state == TxnState::Done {
            if txn.commit_pending && txn.outcome == Some(Outcome::Committed) {
                self.finish_commit(&mut txn);
            }
            return Ok(txn.outcome.unwrap_or(Outcome::Committed));
        }
        match txn.state {
            _ if !txn.snapshot_complete => self.early_abort(&mut txn),
            TxnState::Lock | TxnState::Stage | TxnState::Probe | TxnState::Snapshot => {
                self.early_abort(&mut txn)
            }
            TxnState::Fence | TxnState::Quiesce | TxnState::Seal => {
                self.undo(&mut txn, Outcome::Aborted, 1)
            }
            // If the process this transaction started is still alive, take the wait over instead
            // of killing it (07 §8, F18).
            TxnState::Start
                if self
                    .started_host(&txn, &txn.to.clone())
                    .is_some_and(|started| !started_us(&started)) =>
            {
                let to = txn.to.clone();
                let started = self.started_host(&txn, &to).ok_or("START_TAKEOVER_LOST")?;
                say!("START {to}: taking over the wait for host {}", started.pid);
                match self.await_healthy(&txn, &to, &started, fault::wait_policy()) {
                    Ok(()) => {
                        self.enter(&mut txn, TxnState::Commit)?;
                        let snap = snapshot::load(&self.env, &txn.id)?;
                        self.commit(&mut txn, &snap);
                        Ok(Outcome::Committed)
                    }
                    Err(error) => {
                        say!("START {to} failed after takeover: {error}");
                        txn.error = Some(code(&error));
                        let target = failure_outcome(&txn);
                        self.undo(&mut txn, target, 1)
                    }
                }
            }
            TxnState::Switch | TxnState::Start => {
                let target = failure_outcome(&txn);
                self.undo(&mut txn, target, 1)
            }
            // A killed uninstall: only an uninstall run resumes it (it must run from a copy
            // outside the root it deletes); every start stays behind the barrier until then.
            TxnState::Uninstall => Err(crate::i18n::UNINSTALL_IN_PROGRESS.get().into()),
            TxnState::Commit => {
                let snap = snapshot::load(&self.env, &txn.id)?;
                self.commit(&mut txn, &snap);
                Ok(Outcome::Committed)
            }
            TxnState::Undo | TxnState::RollbackStart => {
                let progress = txn.undo.ok_or("UNDO_WITHOUT_PROGRESS")?;
                self.undo(&mut txn, progress.target, progress.step)
            }
            // `legacy::older_transaction` refused these above.
            TxnState::Isolate
            | TxnState::ReverseQuiesce
            | TxnState::ReverseRestoreLegacy
            | TxnState::ReverseIsolateNew
            | TxnState::ReversePointer
            | TxnState::ReverseStartLegacy
            | TxnState::UndoLegacy => unreachable!(),
            TxnState::Done => unreachable!(),
        }
    }

    /// `commitPending` left by a COMMIT whose registrations failed: finish them now.
    pub fn finish_commit(&self, txn: &mut Transaction) {
        let Ok(snap) = snapshot::load(&self.env, &txn.id) else {
            return;
        };
        let repair = register::chosen_repair_name(&self.env, Some(txn));
        if register::commit(&self.env, &txn.to, &snap, txn.from.is_none(), repair).is_ok() {
            txn.commit_pending = false;
            let _ = self.store.save(txn);
            say!("commitPending finished for {}", txn.id);
        }
    }

    // ---- CLEANUP (§6 step 13): in the next transaction, only behind UI_CONFIRMED ----

    fn cleanup_before(&self, txn: &Transaction) {
        let Ok(Some(pointer)) = self.store.pointer(&self.env) else {
            return;
        };
        let confirmed = self
            .env
            .health_dir()
            .join(format!("ui-{}.json", pointer.current))
            .is_file();
        if !confirmed {
            return;
        }
        let keep = [
            Some(pointer.current.as_str()),
            pointer.previous.as_deref(),
            Some(txn.to.as_str()),
        ];
        for dir in fsx::list_dir(&self.env.install_root) {
            let Some(version) = atm_install_state::app_dir_version(&dir) else {
                continue;
            };
            if legacy::is_new_style_dir(&dir) && !keep.contains(&Some(version.as_str())) {
                match fsx::remove_tree_within(&dir, &self.env.install_root) {
                    Ok(()) => say!("CLEANUP removed app-{version}"),
                    Err(error) => say!("CLEANUP deferred app-{version}: {error}"),
                }
            }
        }
        // What an earlier migration kept for a way back to Electron stays while
        // app.json.previous still names it (the setups up to 3.5.0 can use it).
        let previous_is_legacy = pointer
            .previous
            .as_deref()
            .is_some_and(|previous| previous.starts_with(atm_install_state::LEGACY_PREFIX));
        if !previous_is_legacy {
            let rollback = self.env.rollback_dir();
            for path in legacy::leftovers(&rollback) {
                if path.exists() {
                    match fsx::remove_tree_within(&path, &self.env.install_root) {
                        Ok(()) => say!("CLEANUP removed {}", path.display()),
                        Err(error) => say!("CLEANUP deferred {}: {error}", path.display()),
                    }
                }
            }
        }
        for dir in fsx::list_dir(&self.env.state_dir().join("txn")) {
            if dir.file_name().is_some_and(|name| name != txn.id.as_str()) {
                let _ = fsx::remove_tree_within(&dir, &self.env.install_root);
            }
        }
        fsx::sweep_aside(&self.env.install_root);
        fsx::sweep_aside(&self.env.install_root.join("resources"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// W8b：只有真正拉起本进程的那个宿主（pid 与创建时间都对得上）算「卡在准入、等我们」的 START 宿主。
    #[test]
    fn only_the_process_that_started_us_is_waiting_on_us() {
        let me = std::process::id();
        let parent_pid = procs::snapshot()
            .into_iter()
            .find(|proc| proc.pid == me)
            .unwrap()
            .parent;
        let parent = procs::find(parent_pid).unwrap().identity();
        assert!(started_us(&parent));
        let reused = atm_install_state::ProcessIdentity {
            started_at_ms: parent.started_at_ms + 1,
            ..parent.clone()
        };
        assert!(!started_us(&reused));
        assert!(!started_us(&procs::find(me).unwrap().identity()));
    }
}
