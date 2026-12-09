//! Where things are. One place, so a drill can move all of it into a sandbox at once.

use std::path::{Path, PathBuf};

/// Squirrel's identity for this app. Kept as-is: the Run value name, the AUMID on the
/// shortcuts and in the host (toasts), and the Uninstall key all carry it (§ plan v9).
pub const APP_USER_MODEL_ID: &str = "com.squirrel.AyanamiTaskManagerDesktop.AyanamiTaskManager";
pub const RUN_VALUE: &str = APP_USER_MODEL_ID;
/// The ToastActivatorCLSID Squirrel derived from that AUMID (name-based UUID). A first
/// install writes the same one, so a fresh and a migrated install have identical shortcuts.
pub const TOAST_ACTIVATOR_CLSID: &str = "{69f12b18-2bbb-5b7a-98b5-b8f0246b08a6}";
pub const UNINSTALL_NAME: &str = "AyanamiTaskManagerDesktop";
pub const INSTALL_DIR_NAME: &str = "AyanamiTaskManagerDesktop";
pub const DISPLAY_NAME: &str = "AyanamiTaskManager";
pub const PUBLISHER: &str = "ayanami";
/// In the Start-menu folder Squirrel used (`Programs\ayanami\AyanamiTaskManager.lnk`,
/// `atm_install_state::repair::START_MENU_FOLDER`).
pub const SHORTCUT_NAME: &str = "AyanamiTaskManager.lnk";
/// The repair entry has two names (ADR-018): new installs follow the installer's language,
/// an existing entry keeps its name. See `register::chosen_repair_name`.
pub use atm_install_state::repair::REPAIR_CANDIDATES;

pub const LAUNCHER: &str = "AyanamiTaskManager.exe";
pub const SETUP: &str = "atm-setup.exe";
pub const SHIM: &str = "atm-mcp.exe";

#[derive(Debug, Clone)]
pub struct Env {
    pub install_root: PathBuf,
    pub data_dir: PathBuf,
    /// ATM 3 的新根 `N`（07 §1）：启动进度、转换清单、权威记录都在这里（07 §8）。
    pub v3_root: PathBuf,
    /// `...\Start Menu\Programs\ayanami`
    pub start_menu_dir: PathBuf,
    pub desktop_dir: PathBuf,
    /// HKCU-relative.
    pub uninstall_key: String,
    pub run_key: String,
    /// The keepalive task's scheduler: `None` is the Windows Task Scheduler; a drill and the
    /// unit tests give a folder, so they never register a real task.
    pub scheduler_dir: Option<PathBuf>,
    pub sandbox: bool,
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Neither root may contain the other: uninstall deletes the whole install root, and
/// the data root (ATM_DATA_DIR / AYANAMI_TASK_DATA_DIR can put it anywhere) must survive it.
pub fn check_roots_apart(install_root: &Path, data_dir: &Path) -> Result<(), String> {
    let canonical = |path: &Path| {
        std::fs::canonicalize(path)
            .map(|path| crate::fsx::strip_verbatim(&path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    for (install, data) in [
        (install_root.to_path_buf(), data_dir.to_path_buf()),
        (canonical(install_root), canonical(data_dir)),
    ] {
        if crate::fsx::same_path(&install, &data)
            || crate::fsx::is_within(&data, &install)
            || crate::fsx::is_within(&install, &data)
        {
            return Err(crate::i18n::roots_overlap(
                &data_dir.display().to_string(),
                &install_root.display().to_string(),
            ));
        }
    }
    Ok(())
}

/// 演练沙箱没有显式给 N 时，把沙箱里的 `v3-data` 写进本进程环境：setup 拉起的宿主、探针与
/// 转换都继承同一个根，不会退回真实的 `%LOCALAPPDATA%\AyanamiTaskManager3`。
#[cfg(feature = "drill")]
pub fn pin_sandbox_v3_root() {
    let Some(sandbox) = env_path("ATM_SETUP_SANDBOX") else {
        return;
    };
    if env_path("ATM3_DATA_DIR").is_none() {
        // SAFETY: main 的第一件事，此时还没有别的线程读环境。
        unsafe { std::env::set_var("ATM3_DATA_DIR", sandbox.join("v3-data")) };
    }
}

impl Env {
    pub fn detect() -> Result<Env, String> {
        let env = Env::locate()?;
        check_roots_apart(&env.install_root, &env.data_dir)?;
        crate::fsx::protect(vec![env.data_dir.clone()]);
        Ok(env)
    }

    fn locate() -> Result<Env, String> {
        let data_dir = atm_install_state::data_dir()?;
        #[cfg(feature = "drill")]
        if let Some(sandbox) = env_path("ATM_SETUP_SANDBOX") {
            return Ok(Env::sandboxed(&sandbox, data_dir));
        }
        let local = env_path("LOCALAPPDATA").ok_or("LOCALAPPDATA_MISSING")?;
        let appdata = env_path("APPDATA").ok_or("APPDATA_MISSING")?;
        let profile = env_path("USERPROFILE").ok_or("USERPROFILE_MISSING")?;
        Ok(Env {
            install_root: local.join(INSTALL_DIR_NAME),
            data_dir,
            v3_root: atm_install_state::startup::v3_root()?,
            start_menu_dir: atm_install_state::repair::start_menu_dir_in(&appdata),
            desktop_dir: profile.join("Desktop"),
            uninstall_key: format!(
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{UNINSTALL_NAME}"
            ),
            run_key: r"Software\Microsoft\Windows\CurrentVersion\Run".into(),
            scheduler_dir: None,
            sandbox: false,
        })
    }

    /// Everything under one directory and one private registry subtree, so a drill can
    /// install, migrate, roll back and uninstall without touching the real install.
    #[cfg(feature = "drill")]
    pub fn sandboxed(sandbox: &Path, data_dir: PathBuf) -> Env {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in sandbox.to_string_lossy().to_lowercase().bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        let registry = format!(r"Software\AyanamiTaskManagerDrill\{hash:016x}");
        Env {
            install_root: sandbox.join("install"),
            data_dir,
            // 演练绝不碰真实的新根：没有显式指定就放在沙箱里。
            v3_root: std::env::var_os("ATM3_DATA_DIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| sandbox.join("v3-data")),
            start_menu_dir: sandbox
                .join("start-menu")
                .join(atm_install_state::repair::START_MENU_FOLDER),
            desktop_dir: sandbox.join("desktop"),
            uninstall_key: format!(r"{registry}\Uninstall\{UNINSTALL_NAME}"),
            run_key: format!(r"{registry}\Run"),
            scheduler_dir: Some(sandbox.join("scheduler")),
            sandbox: true,
        }
    }

    pub fn state_dir(&self) -> PathBuf {
        self.install_root.join(atm_install_state::STATE_DIR)
    }
    pub fn txn_dir(&self, txn: &str) -> PathBuf {
        self.state_dir().join("txn").join(txn)
    }
    pub fn health_dir(&self) -> PathBuf {
        self.state_dir().join("health")
    }
    pub fn rollback_dir(&self) -> PathBuf {
        self.state_dir().join("rollback")
    }
    pub fn app_dir(&self, version: &str) -> PathBuf {
        atm_install_state::app_dir_for(&self.install_root, version)
    }
    pub fn launcher(&self) -> PathBuf {
        self.install_root.join(LAUNCHER)
    }
    pub fn setup(&self) -> PathBuf {
        self.install_root.join(SETUP)
    }
    /// `<dataDir>\current`: the junction every external entry goes through.
    pub fn current_link(&self) -> PathBuf {
        self.data_dir.join("current")
    }
    pub fn runtime_dir(&self) -> PathBuf {
        self.data_dir.join("runtime")
    }
    /// `N\runtime`: where a 3.x service keeps its lease and daemon.json (the bridge reads the
    /// same descriptor there).
    pub fn v3_runtime_dir(&self) -> PathBuf {
        self.v3_root.join("runtime")
    }
    /// The service lease wherever a new-style service keeps it: the 2.x data root, else a 3.x
    /// single-process lease under `N\runtime`.
    pub fn service_lease(&self) -> Option<(u32, crate::runtime::Layout)> {
        crate::runtime::lease(&self.runtime_dir()).or_else(|| {
            crate::runtime::lease(&self.v3_runtime_dir())
                .filter(|(_, layout)| *layout == crate::runtime::Layout::Single)
        })
    }
    pub fn start_menu_shortcut(&self) -> PathBuf {
        self.start_menu_dir.join(SHORTCUT_NAME)
    }
    /// The repair entry under one of its names ([`REPAIR_CANDIDATES`]).
    pub fn repair_shortcut(&self, name: &str) -> PathBuf {
        self.start_menu_dir.join(name)
    }
    /// Both names: snapshots, rollback and uninstall cover each, so neither is left behind.
    pub fn repair_shortcuts(&self) -> [PathBuf; 2] {
        REPAIR_CANDIDATES.map(|name| self.repair_shortcut(name))
    }
    pub fn desktop_shortcut(&self) -> PathBuf {
        self.desktop_dir.join(SHORTCUT_NAME)
    }
}

/// Files the payload carries for the install root (§3): copied there at FENCE.
pub fn stable_sources(app_dir: &Path) -> [(PathBuf, &'static str); 3] {
    [
        (app_dir.join("launcher").join(LAUNCHER), LAUNCHER),
        (app_dir.join(SETUP), SETUP),
        (
            app_dir.join("resources").join(SHIM),
            r"resources\atm-mcp.exe",
        ),
    ]
}
