//! Installs from before 3.0 — Electron 1.x and the native 2.x — under the same install root.
//! This setup does not convert their data and cannot go back to them (ATM-D-806): it names
//! them, refuses before changing anything, and points at the last version that can.

use std::path::{Path, PathBuf};

use atm_install_state::startup::is_v3;
use atm_install_state::{LEGACY_PREFIX, Outcome, Transaction, TxnKind, TxnState};

use crate::env::Env;
use crate::fsx;
use crate::package::compare_versions;

/// The last release that converts 2.x data and updates those installs. The same version as
/// the store's `LAST_CONVERTING_VERSION`; setup does not link the store (a test compares them).
pub const LAST_CONVERTING_VERSION: &str = "3.5.0";

pub fn is_electron_dir(dir: &Path) -> bool {
    dir.join("resources").join("app.asar").is_file()
}

/// One of our own version directories (not Electron's): 2.x carries the Node core
/// (`runtime\core.mjs`), 3.x the command line that marks the packaged layout
/// (`resources\atm.exe`, the host's `paths::PACKAGED_MARKER`). Rollback, repair and cleanup
/// ask this; knowing only the 2.x shape made a 3.x previous "missing", a 3.x repair fail, and
/// left old 3.x directories behind (W8b drill). The 2.x shape is still what CLEANUP removes.
pub fn is_new_style_dir(dir: &Path) -> bool {
    dir.join("runtime").join("core.mjs").is_file()
        || dir.join("resources").join("atm.exe").is_file()
}

/// The highest Electron version of a Squirrel install: Update.exe in the root next to at
/// least one Electron version directory.
pub fn detect(root: &Path) -> Option<String> {
    if !root.join("Update.exe").is_file() {
        return None;
    }
    fsx::list_dir(root)
        .into_iter()
        .filter(|path| path.is_dir() && is_electron_dir(path))
        .filter_map(|path| atm_install_state::app_dir_version(&path))
        .max_by(|left, right| compare_versions(left, right))
}

fn is_older(version: &str) -> bool {
    !is_v3(version)
}

/// The version to show a person: `legacy:1.4.0` is how 3.5.0 and earlier wrote Electron 1.4.0.
fn shown(version: &str) -> &str {
    version.strip_prefix(LEGACY_PREFIX).unwrap_or(version)
}

/// An unfinished (or failed) transaction into or out of a version before 3.0: undoing it needs
/// steps only the setups up to [`LAST_CONVERTING_VERSION`] have. An uninstall is not one of
/// them — it goes forward whatever version it started from.
pub fn older_transaction(txn: &Transaction) -> Option<String> {
    let settled = txn.is_terminal() && txn.outcome != Some(Outcome::RecoveryFailed);
    if settled || txn.kind == TxnKind::Uninstall {
        return None;
    }
    let state_of_theirs = matches!(
        txn.state,
        TxnState::Isolate
            | TxnState::ReverseQuiesce
            | TxnState::ReverseRestoreLegacy
            | TxnState::ReverseIsolateNew
            | TxnState::ReversePointer
            | TxnState::ReverseStartLegacy
            | TxnState::UndoLegacy
    );
    let older = txn.from.as_deref().is_some_and(is_older) || is_older(&txn.to);
    (older || state_of_theirs || matches!(txn.kind, TxnKind::Migrate | TxnKind::Legacy))
        .then(|| crate::i18n::older_unfinished(LAST_CONVERTING_VERSION))
}

/// Why this setup must not touch what is installed here: the installed version is older than
/// 3.0, or a transaction around one is unfinished. Reads only. A state that cannot be read is
/// not this check's business; the normal path reports it.
pub fn refuse(env: &Env) -> Option<String> {
    let root = &env.install_root;
    if let Ok(Some(txn)) = atm_install_state::read_journal(root)
        && let Some(why) = older_transaction(&txn)
    {
        return Some(why);
    }
    let installed = match atm_install_state::read_pointer(root) {
        Ok(Some(pointer)) => is_older(&pointer.current).then_some(pointer.current),
        Ok(None) => detect(root),
        Err(_) => None,
    }?;
    Some(crate::i18n::older_install(
        shown(&installed),
        LAST_CONVERTING_VERSION,
    ))
}

/// The same refusal for `--rollback` to a version this setup does not go back to.
pub fn refuse_rollback(previous: &str) -> Option<String> {
    is_older(previous).then(|| crate::i18n::rollback_to_older(shown(previous)))
}

/// `--rollback` asked from `main`, before the log, the lock or a pending commit is touched. Reads
/// only; [`crate::txn::Setup::rollback`] asks again under the lock.
pub fn refuse_rollback_here(env: &Env) -> Option<String> {
    let pointer = atm_install_state::read_pointer(&env.install_root).ok()??;
    refuse_rollback(&pointer.previous?)
}

/// What an earlier migration kept under `state\rollback\` for a way back to Electron.
pub fn leftovers(rollback: &Path) -> [PathBuf; 4] {
    ["legacy", "newstyle", "legacy-stub", "migration.json"].map(|name| rollback.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use atm_install_state::{APP_POINTER, AppPointer, JOURNAL, STATE_DIR, UndoProgress};
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("target")
            .join("setup-tests")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        std::path::absolute(dir).unwrap()
    }

    fn env_in(dir: &Path) -> Env {
        Env {
            install_root: dir.join("install"),
            data_dir: dir.join("data"),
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

    fn put(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn point(env: &Env, current: &str, previous: Option<&str>) {
        let pointer = AppPointer {
            current: current.into(),
            previous: previous.map(str::to_owned),
        };
        put(
            &env.install_root.join(APP_POINTER),
            &serde_json::to_vec(&pointer).unwrap(),
        );
    }

    fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            out.push((dir.clone(), Vec::new()));
            for path in fsx::list_dir(&dir) {
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let bytes = fs::read(&path).unwrap();
                    out.push((path, bytes));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn the_converting_version_is_the_one_the_store_names() {
        let source = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../store/src/publication.rs"),
        )
        .unwrap();
        assert!(
            source.contains(&format!(
                "pub const LAST_CONVERTING_VERSION: &str = \"{LAST_CONVERTING_VERSION}\";"
            )),
            "setup and the store name different versions"
        );
    }

    #[test]
    fn both_our_layouts_are_new_style_and_electron_is_not() {
        let dir = scratch("new-style");
        put(&dir.join(r"app-2.0.0\runtime\core.mjs"), b"");
        put(&dir.join(r"app-3.0.0\resources\atm.exe"), b"");
        put(&dir.join(r"app-1.4.0\resources\app.asar"), b"");
        fs::create_dir_all(dir.join("app-9.9.9")).unwrap();
        assert!(is_new_style_dir(&dir.join("app-2.0.0")));
        assert!(is_new_style_dir(&dir.join("app-3.0.0")));
        assert!(!is_new_style_dir(&dir.join("app-1.4.0")));
        assert!(!is_new_style_dir(&dir.join("app-9.9.9")));
    }

    /// Electron 1.x, native 2.x, and Electron put back by an earlier setup: refused with the
    /// version to install first, and the check writes nothing.
    #[test]
    fn an_install_before_3_is_refused_and_left_alone() {
        let dir = scratch("older-install");
        let electron = env_in(&dir.join("electron"));
        for version in ["1.2.0", "1.10.0"] {
            put(
                &electron
                    .install_root
                    .join(format!(r"app-{version}\resources\app.asar")),
                b"asar",
            );
        }
        put(&electron.install_root.join("Update.exe"), b"squirrel");
        let native = env_in(&dir.join("native"));
        point(&native, "2.0.0", None);
        put(
            &native.install_root.join(r"app-2.0.0\runtime\core.mjs"),
            b"core",
        );
        let back = env_in(&dir.join("back"));
        point(&back, "legacy:1.4.0", Some("3.0.0"));
        let before = tree(&dir);
        for (env, version) in [(&electron, "1.10.0"), (&native, "2.0.0"), (&back, "1.4.0")] {
            let why = refuse(env).expect(version);
            assert!(why.starts_with("OLDER_INSTALL:"), "{why}");
            assert!(
                why.contains(version) && why.contains(LAST_CONVERTING_VERSION),
                "{why}"
            );
        }
        assert!(tree(&dir) == before, "the check changed something");
    }

    /// Nothing installed, 3.x installed, and 3.x beside what an earlier migration left: go on.
    #[test]
    fn a_first_install_and_a_3x_install_go_on() {
        let dir = scratch("current-install");
        assert_eq!(refuse(&env_in(&dir.join("none"))), None);
        let env = env_in(&dir.join("v3"));
        point(&env, "3.5.0", Some("2.0.0"));
        put(&env.install_root.join(r"app-2.0.0\runtime\core.mjs"), b"");
        put(&env.install_root.join(r"app-1.4.0\resources\app.asar"), b"");
        put(&env.install_root.join("Update.exe"), b"");
        assert_eq!(refuse(&env), None);
        assert!(refuse_rollback("2.0.0").is_some_and(|why| why.contains("2.0.0")));
        assert!(refuse_rollback("legacy:1.4.0").is_some_and(|why| why.contains(" 1.4.0")));
        assert_eq!(refuse_rollback("3.4.0"), None);
        // As `main` asks for `--rollback`, before anything is written.
        let before = tree(&env.install_root);
        assert!(refuse_rollback_here(&env).is_some_and(|why| why.contains("2.0.0")));
        assert!(tree(&env.install_root) == before);
        point(&env, "3.5.0", Some("3.4.0"));
        assert_eq!(refuse_rollback_here(&env), None);
        point(&env, "3.5.0", None);
        assert_eq!(refuse_rollback_here(&env), None);
        assert_eq!(refuse_rollback_here(&env_in(&dir.join("none"))), None);
    }

    /// Only an unfinished transaction around an older version is refused; the same record once
    /// settled, an uninstall, and 3.x transactions are not.
    #[test]
    fn an_unfinished_transaction_around_an_older_version_is_refused() {
        let txn = |kind, from: Option<&str>, to: &str, state| {
            let mut txn = Transaction::new("t1".into(), from.map(str::to_owned), to.into(), kind);
            txn.state = state;
            txn
        };
        use TxnKind::*;
        for txn in [
            txn(Migrate, Some("legacy:1.4.0"), "3.5.0", TxnState::Isolate),
            txn(Install, Some("2.0.0"), "3.5.0", TxnState::Start),
            txn(Activate, Some("3.5.0"), "2.0.0", TxnState::Switch),
            txn(Legacy, Some("3.5.0"), "legacy:1.4.0", TxnState::UndoLegacy),
        ] {
            let why = older_transaction(&txn).expect("refused");
            assert!(why.starts_with("OLDER_INSTALL_UNFINISHED:"), "{why}");
            assert!(why.contains(LAST_CONVERTING_VERSION), "{why}");
            let mut failed = txn.clone();
            failed.state = TxnState::Done;
            failed.outcome = Some(Outcome::RecoveryFailed);
            failed.undo = Some(UndoProgress {
                target: Outcome::RolledBack,
                step: 2,
            });
            assert!(older_transaction(&failed).is_some(), "{failed:?}");
            let mut settled = txn.clone();
            settled.state = TxnState::Done;
            settled.outcome = Some(Outcome::Committed);
            assert_eq!(older_transaction(&settled), None, "{settled:?}");
        }
        for txn in [
            txn(Install, Some("3.4.0"), "3.5.0", TxnState::Start),
            txn(Install, None, "3.5.0", TxnState::Start),
            txn(Uninstall, Some("2.0.0"), "uninstall", TxnState::Uninstall),
        ] {
            assert_eq!(older_transaction(&txn), None, "{txn:?}");
        }
        // Through the install root, as `main` asks: the pointer alone would let it pass.
        let env = env_in(&scratch("older-unfinished"));
        point(&env, "3.5.0", Some("2.0.0"));
        assert_eq!(refuse(&env), None);
        put(
            &env.install_root.join(STATE_DIR).join(JOURNAL),
            &serde_json::to_vec(&txn(Install, Some("2.0.0"), "3.5.0", TxnState::Start)).unwrap(),
        );
        assert!(refuse(&env).is_some_and(|why| why.starts_with("OLDER_INSTALL_UNFINISHED:")));
    }
}
