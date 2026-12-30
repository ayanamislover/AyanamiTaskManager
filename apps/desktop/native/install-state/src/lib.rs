//! Install state and admission rules (de-electron plan §3.0, §6).
//!
//! Every host process, the root launcher and the setup read the same two files under the
//! install root:
//!
//! * `app.json` — the only version selector, `{current, previous}`, replaced atomically by
//!   setup and never written by a running host;
//! * `state\install.json` — the transaction journal; a transaction that has not reached a
//!   terminal outcome is a barrier for normal starts.
//!
//! Admission is decided here once so that the launcher, a host started from a physical
//! path, a host woken by the MCP shim and a host started by setup cannot disagree.

pub mod durable;
#[cfg(windows)]
pub mod handoff;
#[cfg(windows)]
pub mod ipc;
pub mod keepalive;
pub mod procs;
pub mod repair;
#[cfg(windows)]
pub mod service;
pub mod startup;

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const APP_POINTER: &str = "app.json";
pub const STATE_DIR: &str = "state";
pub const JOURNAL: &str = "install.json";
pub const LOCK: &str = "install.lock";
pub const PORTABLE_MARKER: &str = "portable";
const APP_DIR_PREFIX: &str = "app-";
/// Journal and pointer files are tiny; anything larger is corrupt, not data.
const MAX_STATE_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPointer {
    pub current: String,
    #[serde(default)]
    pub previous: Option<String>,
}

/// What a transaction does. The state list is shared; the kind picks the path through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TxnKind {
    /// First install or an update between new-style versions.
    #[default]
    Install,
    /// From a Squirrel/Electron 1.x install to the new layout. Only the setups up to 3.5.0 write
    /// it (ATM-D-806); like `Legacy` and the states of both, it stays readable so an unfinished
    /// one is recognised and refused instead of read as a corrupt journal.
    Migrate,
    /// Active rollback to `app.json.previous`: an ordinary activation (§6).
    Activate,
    /// Back to Electron, the reverse of `Migrate`.
    Legacy,
    /// Removing the install (user data stays). Its journal entry is the barrier that keeps
    /// every start out while files are deleted, and what a re-run resumes from.
    Uninstall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TxnState {
    Lock,
    Stage,
    Probe,
    Snapshot,
    Fence,
    Quiesce,
    Isolate,
    Seal,
    Switch,
    Start,
    Commit,
    /// The generic undo path; progress in `undo.step`.
    Undo,
    RollbackStart,
    #[serde(rename = "R_QUIESCE")]
    ReverseQuiesce,
    #[serde(rename = "R_RESTORE_LEGACY")]
    ReverseRestoreLegacy,
    #[serde(rename = "R_ISOLATE_NEW")]
    ReverseIsolateNew,
    #[serde(rename = "R_POINTER")]
    ReversePointer,
    #[serde(rename = "R_START_LEGACY")]
    ReverseStartLegacy,
    /// Failure branch of the reverse migration; progress in `undo.step`.
    UndoLegacy,
    Uninstall,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Outcome {
    Committed,
    Aborted,
    RolledBack,
    RecoveryFailed,
}

/// Where an undo stands: the outcome it is heading for and the next step to run. A dead
/// setup's successor resumes from `step`, so every step is idempotent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoProgress {
    pub target: Outcome,
    pub step: u8,
}

/// A process pinned by pid and creation time (and the image it was started from), so a
/// recycled pid is never mistaken for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessIdentity {
    pub pid: u32,
    pub started_at_ms: u64,
    #[serde(default)]
    pub image: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transaction {
    pub id: String,
    /// The version before: `app.json.current` at LOCK (`legacy:<1.x>` for a migration),
    /// `None` for a first install.
    #[serde(default)]
    pub from: Option<String>,
    pub to: String,
    pub state: TxnState,
    #[serde(default)]
    pub outcome: Option<Outcome>,
    #[serde(default)]
    pub commit_pending: bool,
    #[serde(default)]
    pub snapshot_complete: bool,
    #[serde(default)]
    pub kind: TxnKind,
    /// Whether `from`'s service was running when the transaction began (UNDO_RESTART).
    #[serde(default)]
    pub from_running: bool,
    #[serde(default)]
    pub undo: Option<UndoProgress>,
    /// This transaction created `app-<to>` (STAGE). Undo deletes only what it created:
    /// an activation's target, or `app.json.previous`, is never removed.
    #[serde(default)]
    pub staged: bool,
    /// FENCE→QUIESCE→ISOLATE→SEAL rounds used (at most 3).
    #[serde(default)]
    pub seal_rounds: u8,
    /// The Electron process a reverse migration started (R_START_LEGACY).
    #[serde(default)]
    pub legacy: Option<ProcessIdentity>,
    /// The host setup started for START / ROLLBACK_START.
    #[serde(default)]
    pub started: Option<ProcessIdentity>,
    #[serde(default)]
    pub started_at_ms: u64,
    /// Short failure code of the step that sent the transaction into undo.
    #[serde(default)]
    pub error: Option<String>,
    /// The repair entry's file name this transaction writes (ADR-018): chosen once at LOCK
    /// ([`repair::repair_entry`]), so a resume, `--recover` or an undo never switches names
    /// mid-way. Older journals read as `None` (look it up again).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_shortcut: Option<String>,
}

impl Transaction {
    pub fn new(id: String, from: Option<String>, to: String, kind: TxnKind) -> Self {
        Transaction {
            id,
            from,
            to,
            state: TxnState::Lock,
            outcome: None,
            commit_pending: false,
            snapshot_complete: false,
            kind,
            from_running: false,
            undo: None,
            staged: false,
            seal_rounds: 0,
            legacy: None,
            started: None,
            started_at_ms: 0,
            error: None,
            repair_shortcut: None,
        }
    }

    /// A transaction with an outcome no longer blocks anybody, except RECOVERY_FAILED,
    /// which must stop every start until a repair runs. A failed recovery keeps the state it
    /// failed in (with its undo step), so the repair can retry exactly that step.
    pub fn is_terminal(&self) -> bool {
        self.state == TxnState::Done && self.outcome.is_some()
    }
}

#[derive(Debug)]
pub enum StateError {
    Io(io::Error),
    TooLarge(PathBuf),
    Invalid(PathBuf, String),
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StateError::Io(error) => write!(f, "install state unreadable: {error}"),
            StateError::TooLarge(path) => write!(f, "install state too large: {}", path.display()),
            StateError::Invalid(path, detail) => {
                write!(f, "install state invalid: {}: {detail}", path.display())
            }
        }
    }
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, StateError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(StateError::Io(error)),
    };
    if metadata.len() > MAX_STATE_BYTES {
        return Err(StateError::TooLarge(path.to_path_buf()));
    }
    let bytes = fs::read(path).map_err(StateError::Io)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| StateError::Invalid(path.to_path_buf(), error.to_string()))
}

/// A small JSON file, `None` when it does not exist; larger than `limit` is an error.
pub fn read_json_limited<T: for<'de> Deserialize<'de>>(
    path: &Path,
    limit: u64,
) -> io::Result<Option<T>> {
    use std::io::Read;
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other(format!("{} too large", path.display())));
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(io::Error::other)
}

/// Same rule as 2.x (`resolveDaemonDataDirectory` in apps/daemon/src/runtime-discovery.ts, last
/// in tag v3.8.1). Host, launcher and setup must agree on it: the second-instance pipe name
/// hashes it.
pub fn data_dir() -> Result<PathBuf, String> {
    for key in ["ATM_DATA_DIR", "AYANAMI_TASK_DATA_DIR"] {
        if let Some(value) = std::env::var_os(key).filter(|value| !value.is_empty()) {
            return std::path::absolute(PathBuf::from(value)).map_err(|error| error.to_string());
        }
    }
    Ok(app_data()?.join("AyanamiTaskManager"))
}

/// 各程序放数据的目录：`%LOCALAPPDATA%`；macOS 是 `~/Library/Application Support`。
pub fn app_data() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let found = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let found = std::env::home_dir()
        .filter(|home| home.is_absolute())
        .map(|home| home.join("Library").join("Application Support"));
    found.ok_or_else(|| "ATM_DATA_DIRECTORY_UNAVAILABLE".into())
}

/// 会拼进路径的名字（txn、generation、封存目录名）：1–128 个 ASCII 字母、数字或 `-`，也不是 Windows 的保留设备名。
/// 没有分隔符、盘符、`.` 与 `..`，所以 `join` 之后一定恰好是基目录下的一层。从磁盘、参数读来的名字在拼路径之前都要过它：
/// 持久状态里写着 `..\..\x` 或绝对路径时，`join` 会让写入、移动、删除离开它的根（W4i peer r3 P1-01）。
pub fn is_path_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit());
    !name.is_empty()
        && name.len() <= 128
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !device
}

/// 版本号（`app-<version>` 的后半，[`app_dir_version`] 的同一套字符）：拼上前缀之后是单独一层。
fn is_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 64
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// setup 记下的 Electron 1.x 安装：`legacy:<1.x 版本>`（迁移前的 `from`、迁移后的 `previous`、
/// 反向迁移的 `to` 与之后的 `current`）。3.5.0 之后的 setup 只认得、不再写。
pub const LEGACY_PREFIX: &str = "legacy:";

/// 版本引用：普通版本号，或恰好一个 [`LEGACY_PREFIX`] 加普通版本号（W4i peer r4 P1-01：setup 自己写出的
/// `legacy:` 引用是合法状态）。前缀只认一次，剩下的仍按单层版本号核对：`legacy:legacy:1.4.0`、
/// `legacy:..\x`、`legacy:` 都不算。
pub fn is_version_ref(version: &str) -> bool {
    is_version(version.strip_prefix(LEGACY_PREFIX).unwrap_or(version))
}

/// 读出来的名字有一个不能安全拼进路径，整份状态就按损坏处理。
fn plain_names(path: &Path, ok: bool) -> Result<(), StateError> {
    if ok {
        Ok(())
    } else {
        Err(StateError::Invalid(
            path.to_path_buf(),
            "a transaction id or version is not a plain name".into(),
        ))
    }
}

pub fn read_pointer(install_root: &Path) -> Result<Option<AppPointer>, StateError> {
    let path = install_root.join(APP_POINTER);
    let pointer: Option<AppPointer> = read_json(&path)?;
    if let Some(p) = &pointer {
        plain_names(
            &path,
            is_version_ref(&p.current) && p.previous.as_deref().is_none_or(is_version_ref),
        )?;
    }
    Ok(pointer)
}

pub fn read_journal(install_root: &Path) -> Result<Option<Transaction>, StateError> {
    let path = install_root.join(STATE_DIR).join(JOURNAL);
    let txn: Option<Transaction> = read_json(&path)?;
    if let Some(t) = &txn {
        plain_names(
            &path,
            is_path_name(&t.id)
                && is_version_ref(&t.to)
                && t.from.as_deref().is_none_or(is_version_ref),
        )?;
    }
    Ok(txn)
}

/// `app-2.0.0` → `2.0.0`. The directory name is the version identity of a layout.
pub fn app_dir_version(app_dir: &Path) -> Option<String> {
    let name = app_dir.file_name()?.to_str()?;
    let version = name.strip_prefix(APP_DIR_PREFIX)?;
    version_text(version).then(|| version.to_owned())
}

fn version_text(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 64
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// The version this layout runs as. Installed: the `app-<version>` directory name. Portable:
/// the version packaging wrote into the `portable` marker — the user may unpack or rename the
/// folder to anything, so its name says nothing. `None` is a source run (or a marker without a
/// valid version), which reports itself as `dev`.
pub fn product_version(app_dir: &Path) -> Option<String> {
    if let Some(version) = app_dir_version(app_dir) {
        return Some(version);
    }
    let marker = fs::read(app_dir.join(PORTABLE_MARKER)).ok()?;
    if marker.len() > 64 {
        return None;
    }
    let text = std::str::from_utf8(&marker).ok()?.trim();
    version_text(text).then(|| text.to_owned())
}

pub fn app_dir_for(install_root: &Path, version: &str) -> PathBuf {
    install_root.join(format!("{APP_DIR_PREFIX}{version}"))
}

/// Whether a live setup holds the install lock. The lock is an exclusively opened file:
/// the OS releases it when the holder dies, so a stale journal never blocks forever.
#[cfg(windows)]
pub fn lock_held(install_root: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let path = install_root.join(STATE_DIR).join(LOCK);
    match fs::OpenOptions::new().read(true).share_mode(0).open(&path) {
        Ok(_) => false,
        Err(error) => error.raw_os_error() == Some(ERROR_SHARING_VIOLATION),
    }
}

#[cfg(not(windows))]
pub fn lock_held(_install_root: &Path) -> bool {
    false
}

/// 不让本进程带着的句柄再漏给它起的进程。只在 `main` 的第一步调用，在起任何线程和子进程之前。
///
/// std 的 `Command` 建子进程总是 `bInheritHandles = TRUE`，给了 `Stdio::null()` 的子进程照样继承所有可继承的句柄，
/// 包括调用方用来捕获输出的管道。启动器 → setup → 宿主一层层传下去，常驻的宿主就一直握着它：捕获输出的脚本
/// 永远等不到 EOF。只清自己的三个标准句柄不够：`atm.exe`、`atm-mcp.exe` 用 `Stdio::null()` 叫醒 ATM 时，标准句柄
/// 是 NUL，管道是另一个没有名字的句柄。所以把句柄表里可继承的全部清掉。
///
/// `Stdio::inherit()` 会为那一个子进程另复制一份可继承的，`--cli` 这类要继承标准流的路径不受影响。
/// 有别的线程在起子进程时不能调用：std 会在那一刻让句柄暂时可继承，扫到就把它清掉了。
#[cfg(windows)]
pub fn stop_handle_inheritance() {
    use windows_sys::Win32::Foundation::{
        GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
    };
    // 句柄值是 4 的倍数，从小往大发；刚起的进程只有几百个，扫到 0x10000 约 2 毫秒。
    for value in (4..0x1_0000usize).step_by(4) {
        let handle = value as HANDLE;
        let mut flags = 0;
        unsafe {
            if GetHandleInformation(handle, &mut flags) != 0 && flags & HANDLE_FLAG_INHERIT != 0 {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn stop_handle_inheritance() {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchIntent {
    Normal,
    /// `--health-probe --txn <id>`
    Probe(String),
    /// `--txn-start <id>`
    TxnStart(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Context {
    InstalledNormal {
        install_root: PathBuf,
        version: String,
    },
    SetupProbe {
        install_root: PathBuf,
        version: String,
        txn: String,
    },
    TxnStart {
        install_root: PathBuf,
        version: String,
        txn: String,
    },
    Portable,
    Unknown,
}

/// Classify the process from its own verified location. Transaction intents only apply
/// when the journal, the lock and the version agree; otherwise the process is treated as
/// an ordinary installed start and goes through the barrier.
pub fn detect_context(
    app_dir: &Path,
    intent: &LaunchIntent,
    read_journal_at: impl Fn(&Path) -> Result<Option<Transaction>, StateError>,
    lock_held_at: impl Fn(&Path) -> bool,
) -> Context {
    let Some(install_root) = app_dir.parent() else {
        return Context::Unknown;
    };
    let version = app_dir_version(app_dir);
    let installed = install_root.join(APP_POINTER).is_file()
        || install_root.join(STATE_DIR).join(JOURNAL).is_file();
    if !installed {
        return if app_dir.join(PORTABLE_MARKER).is_file() {
            Context::Portable
        } else {
            Context::Unknown
        };
    }
    let Some(version) = version else {
        return Context::Unknown;
    };
    let root = install_root.to_path_buf();
    let journal = read_journal_at(install_root).ok().flatten();
    let bound = |txn: &str, allowed: &[TxnState]| {
        journal.as_ref().is_some_and(|journal| {
            journal.id == txn
                && allowed.contains(&journal.state)
                && journal_target(journal) == Some(version.as_str())
        }) && lock_held_at(install_root)
    };
    match intent {
        LaunchIntent::Probe(txn) if bound(txn, &[TxnState::Probe]) => Context::SetupProbe {
            install_root: root,
            version,
            txn: txn.clone(),
        },
        LaunchIntent::TxnStart(txn) if bound(txn, &[TxnState::Start, TxnState::RollbackStart]) => {
            Context::TxnStart {
                install_root: root,
                version,
                txn: txn.clone(),
            }
        }
        _ => Context::InstalledNormal {
            install_root: root,
            version,
        },
    }
}

/// The version a START / ROLLBACK_START / PROBE transaction is allowed to run.
fn journal_target(journal: &Transaction) -> Option<&str> {
    match journal.state {
        TxnState::RollbackStart => journal.from.as_deref(),
        _ => Some(journal.to.as_str()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Proceed,
    /// This installed version is not `app.json.current`: hand the same arguments to the
    /// root launcher and exit, so old physical paths always land on the current version.
    RedirectToLauncher(PathBuf),
    /// A live setup is mid-transaction; wait (bounded) and ask again.
    WaitForInstaller,
    /// The journal is not terminal and nobody holds the lock: run `atm-setup --recover`.
    NeedsRecovery,
    /// A previous recovery failed; only a manual repair may continue.
    RecoveryFailed,
    Reject(&'static str),
}

pub fn admit(
    context: &Context,
    read_pointer_at: impl Fn(&Path) -> Result<Option<AppPointer>, StateError>,
    read_journal_at: impl Fn(&Path) -> Result<Option<Transaction>, StateError>,
    lock_held_at: impl Fn(&Path) -> bool,
) -> Admission {
    let (install_root, version) = match context {
        Context::Portable | Context::SetupProbe { .. } | Context::TxnStart { .. } => {
            return Admission::Proceed;
        }
        Context::Unknown => return Admission::Reject("LAYOUT_UNKNOWN"),
        Context::InstalledNormal {
            install_root,
            version,
        } => (install_root, version),
    };
    match read_journal_at(install_root) {
        Err(_) => return Admission::NeedsRecovery,
        Ok(Some(journal)) if journal.outcome == Some(Outcome::RecoveryFailed) => {
            return Admission::RecoveryFailed;
        }
        Ok(Some(journal)) if !journal.is_terminal() => {
            return if lock_held_at(install_root) {
                Admission::WaitForInstaller
            } else {
                Admission::NeedsRecovery
            };
        }
        Ok(_) => {}
    }
    match read_pointer_at(install_root) {
        Ok(Some(pointer)) if pointer.current == *version => Admission::Proceed,
        Ok(Some(_)) => Admission::RedirectToLauncher(install_root.clone()),
        Ok(None) | Err(_) => Admission::NeedsRecovery,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn txn(state: TxnState, outcome: Option<Outcome>) -> Transaction {
        let mut txn = Transaction::new(
            "t1".into(),
            Some("1.0.0".into()),
            "2.0.0".into(),
            TxnKind::Install,
        );
        txn.state = state;
        txn.outcome = outcome;
        txn.snapshot_complete = true;
        txn
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn scratch(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("atm-install-state-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("app-2.0.0")).unwrap();
        Scratch(dir)
    }

    #[test]
    fn version_comes_from_the_directory_name_only() {
        assert_eq!(
            app_dir_version(Path::new("C:/x/app-2.0.0")).as_deref(),
            Some("2.0.0")
        );
        assert_eq!(
            app_dir_version(Path::new("C:/x/app-2.0.0-rc.1")).as_deref(),
            Some("2.0.0-rc.1")
        );
        assert_eq!(app_dir_version(Path::new("C:/x/app-")), None);
        assert_eq!(app_dir_version(Path::new("C:/x/app-1 2")), None);
        assert_eq!(app_dir_version(Path::new("C:/x/current")), None);
    }

    /// 便携版的目录名随用户解压、改名，不能当版本：版本在打包写进的 portable 标记里。
    #[test]
    fn a_portable_layout_runs_as_the_version_in_its_marker() {
        let root = scratch("portable-version");
        let app = root.0.join("AyanamiTaskManager-whatever");
        fs::create_dir_all(&app).unwrap();
        assert_eq!(product_version(&app), None, "no marker: a source run");
        fs::write(app.join(PORTABLE_MARKER), b"3.0.1\r\n").unwrap();
        assert_eq!(product_version(&app).as_deref(), Some("3.0.1"));
        fs::write(app.join(PORTABLE_MARKER), b"").unwrap();
        assert_eq!(product_version(&app), None, "an empty marker");
        fs::write(app.join(PORTABLE_MARKER), b"3.0 1").unwrap();
        assert_eq!(product_version(&app), None, "not a version");
        fs::write(app.join(PORTABLE_MARKER), vec![b'1'; 65]).unwrap();
        assert_eq!(product_version(&app), None, "too long");
        // 安装布局以目录名为准，标记里写什么都不看。
        let installed = root.0.join("app-2.0.0");
        fs::write(installed.join(PORTABLE_MARKER), b"9.9.9").unwrap();
        assert_eq!(product_version(&installed).as_deref(), Some("2.0.0"));
    }

    #[test]
    fn portable_and_unknown_layouts() {
        let root = scratch("portable");
        let app = root.0.join("app-2.0.0");
        let none = |_: &Path| Ok(None);
        assert_eq!(
            detect_context(&app, &LaunchIntent::Normal, none, |_| false),
            Context::Unknown
        );
        fs::write(app.join(PORTABLE_MARKER), b"").unwrap();
        assert_eq!(
            detect_context(&app, &LaunchIntent::Normal, none, |_| false),
            Context::Portable
        );
    }

    #[test]
    fn txn_intents_need_journal_lock_and_version_to_agree() {
        let root = scratch("intents");
        fs::write(root.0.join(APP_POINTER), br#"{"current":"1.0.0"}"#).unwrap();
        let app = root.0.join("app-2.0.0");
        let journal = RefCell::new(txn(TxnState::Start, None));
        let read = |_: &Path| Ok(Some(journal.borrow().clone()));
        let start = LaunchIntent::TxnStart("t1".into());
        assert!(matches!(
            detect_context(&app, &start, read, |_| true),
            Context::TxnStart { .. }
        ));
        // Lock released (setup died): the parameter grants nothing.
        assert!(matches!(
            detect_context(&app, &start, read, |_| false),
            Context::InstalledNormal { .. }
        ));
        // Wrong id, wrong state.
        assert!(matches!(
            detect_context(&app, &LaunchIntent::TxnStart("t2".into()), read, |_| true),
            Context::InstalledNormal { .. }
        ));
        journal.replace(txn(TxnState::Probe, None));
        assert!(matches!(
            detect_context(&app, &start, read, |_| true),
            Context::InstalledNormal { .. }
        ));
        assert!(matches!(
            detect_context(&app, &LaunchIntent::Probe("t1".into()), read, |_| true),
            Context::SetupProbe { .. }
        ));
        // ROLLBACK_START runs `from`, never `to`.
        journal.replace(txn(TxnState::RollbackStart, None));
        assert!(matches!(
            detect_context(&app, &start, read, |_| true),
            Context::InstalledNormal { .. }
        ));
    }

    #[test]
    fn barrier_redirect_and_recovery() {
        let root = PathBuf::from("C:/atm");
        let installed = Context::InstalledNormal {
            install_root: root.clone(),
            version: "2.0.0".into(),
        };
        let pointer = |current: &'static str| {
            move |_: &Path| {
                Ok(Some(AppPointer {
                    current: current.into(),
                    previous: None,
                }))
            }
        };
        let no_journal = |_: &Path| Ok(None);
        assert_eq!(
            admit(&installed, pointer("2.0.0"), no_journal, |_| false),
            Admission::Proceed
        );
        assert_eq!(
            admit(&installed, pointer("1.0.0"), no_journal, |_| false),
            Admission::RedirectToLauncher(root.clone())
        );
        let running = |_: &Path| Ok(Some(txn(TxnState::Quiesce, None)));
        assert_eq!(
            admit(&installed, pointer("2.0.0"), running, |_| true),
            Admission::WaitForInstaller
        );
        assert_eq!(
            admit(&installed, pointer("2.0.0"), running, |_| false),
            Admission::NeedsRecovery
        );
        let failed = |_: &Path| Ok(Some(txn(TxnState::Done, Some(Outcome::RecoveryFailed))));
        assert_eq!(
            admit(&installed, pointer("2.0.0"), failed, |_| false),
            Admission::RecoveryFailed
        );
        let committed = |_: &Path| {
            let mut done = txn(TxnState::Done, Some(Outcome::Committed));
            done.commit_pending = true;
            Ok(Some(done))
        };
        // commitPending never blocks a start.
        assert_eq!(
            admit(&installed, pointer("2.0.0"), committed, |_| false),
            Admission::Proceed
        );
        assert_eq!(
            admit(&installed, |_| Ok(None), no_journal, |_| false),
            Admission::NeedsRecovery
        );
        assert_eq!(
            admit(&Context::Unknown, pointer("2.0.0"), no_journal, |_| false),
            Admission::Reject("LAYOUT_UNKNOWN")
        );
    }

    #[test]
    fn oversized_or_corrupt_state_is_an_error_not_data() {
        let root = scratch("corrupt");
        fs::create_dir_all(root.0.join(STATE_DIR)).unwrap();
        fs::write(root.0.join(STATE_DIR).join(JOURNAL), b"{nope").unwrap();
        assert!(matches!(
            read_journal(&root.0),
            Err(StateError::Invalid(..))
        ));
        fs::write(
            root.0.join(APP_POINTER),
            vec![b' '; (MAX_STATE_BYTES + 1) as usize],
        )
        .unwrap();
        assert!(matches!(
            read_pointer(&root.0),
            Err(StateError::TooLarge(..))
        ));
    }

    /// W4i peer r3 P1-01：拼进路径的名字只能是单独一层。
    #[test]
    fn path_names_are_one_plain_component() {
        for ok in [
            "T1",
            "t18f3a2b4c5d6e7f8",
            "01J000000000000000000GEN01",
            "GEN-FROM-X",
            "COM10",
            "CONX",
        ] {
            assert!(is_path_name(ok), "{ok}");
        }
        let long = "a".repeat(129);
        for bad in [
            "",
            ".",
            "..",
            "a.b",
            "a/b",
            r"a\b",
            r"..\..\x",
            r"C:\x",
            "C:x",
            r"\\?\C:\x",
            "a b",
            "CON",
            "nul",
            "Com1",
            "LPT9",
            "ü",
            long.as_str(),
        ] {
            assert!(!is_path_name(bad), "{bad:?}");
        }
    }

    /// W4i peer r3 P1-01：journal 与 app.json 里拼进路径的 id、版本号不是单独一层时，整份状态按损坏处理，
    /// 不会让 `app_dir_for`、`service-<txn>.json` 指到安装根外面去。
    #[test]
    fn state_whose_names_are_not_plain_is_invalid() {
        let root = scratch("plain-names");
        fs::create_dir_all(root.0.join(STATE_DIR)).unwrap();
        let journal = |id: &str, from: Option<&str>, to: &str| {
            let mut t = Transaction::new(
                id.into(),
                from.map(str::to_string),
                to.into(),
                TxnKind::Install,
            );
            t.state = TxnState::Start;
            fs::write(
                root.0.join(STATE_DIR).join(JOURNAL),
                serde_json::to_vec(&t).unwrap(),
            )
            .unwrap();
            read_journal(&root.0)
        };
        assert!(
            journal("T1", Some("legacy:1.4.0"), "3.0.0")
                .unwrap()
                .is_some()
        );
        // 反向迁移的事务：`to` 是 1.x（W4i peer r4 P1-01）。
        assert!(
            journal("T1", Some("3.0.0"), "legacy:1.4.0")
                .unwrap()
                .is_some()
        );
        assert!(
            journal("T1", Some("2.0.0"), "3.0.0-beta.1+x")
                .unwrap()
                .is_some()
        );
        for (id, from, to) in [
            (r"..\..\x", None, "3.0.0"),
            ("T1", None, r"..\..\x"),
            ("T1", None, r"C:\x"),
            ("T1", Some(r"legacy:..\x"), "3.0.0"),
            ("T1", Some("legacy:legacy:1.4.0"), "3.0.0"),
            ("T1", None, "legacy:"),
            ("T1", None, r"legacy:C:\x"),
            ("T1", Some("a/b"), "3.0.0"),
        ] {
            assert!(
                matches!(journal(id, from, to), Err(StateError::Invalid(..))),
                "{id} {from:?} {to}"
            );
        }
        let pointer = |current: &str, previous: Option<&str>| {
            let p = AppPointer {
                current: current.into(),
                previous: previous.map(str::to_string),
            };
            fs::write(root.0.join(APP_POINTER), serde_json::to_vec(&p).unwrap()).unwrap();
            read_pointer(&root.0)
        };
        assert!(pointer("3.0.0", Some("2.0.0")).unwrap().is_some());
        // 迁移之后与反向迁移之后（W4i peer r4 P1-01）。
        assert!(pointer("3.0.0", Some("legacy:1.4.0")).unwrap().is_some());
        assert!(pointer("legacy:1.4.0", Some("3.0.0")).unwrap().is_some());
        for (current, previous) in [
            (r"..\x", None),
            ("3.0.0", Some(r"C:\x")),
            ("legacy:legacy:1.4.0", None),
            ("3.0.0", Some(r"legacy:..\x")),
        ] {
            assert!(
                matches!(pointer(current, previous), Err(StateError::Invalid(..))),
                "{current} {previous:?}"
            );
        }
    }
}
