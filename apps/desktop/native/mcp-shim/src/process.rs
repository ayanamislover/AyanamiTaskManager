//! Liveness of the daemon's recorded PID, and waking the desktop.

use std::path::{Path, PathBuf};

/// `process.kill(pid, 0)` with EPERM counted as alive, as in the old bridge.
///
/// libuv opens the process and reports ESRCH only for ERROR_INVALID_PARAMETER (no such
/// PID) or an exited process; access denied becomes EPERM, which the bridge treats as a
/// live process it merely cannot signal. Any other failure counts as not alive.
#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    use std::ffi::c_void;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const STILL_ACTIVE: u32 = 259;
    const WAIT_OBJECT_0: u32 = 0;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetExitCodeProcess(handle: *mut c_void, code: *mut u32) -> i32;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }
    // SAFETY: plain Win32 calls; the handle is closed on every path that opened it.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code = 0;
        let running = GetExitCodeProcess(handle, &mut code) != 0
            && code == STILL_ACTIVE
            && WaitForSingleObject(handle, 0) != WAIT_OBJECT_0;
        CloseHandle(handle);
        running
    }
}

/// The service compares the birth time this bridge reports with the one it reads itself, so
/// both compile the same file.
#[cfg(not(windows))]
#[path = "../../install-state/src/procs_macos.rs"]
pub mod macos;
#[cfg(not(windows))]
pub use macos::pid_alive;

/// Where the desktop executable sits relative to this shim:
/// `<install>\resources\atm-mcp.exe` next to `<install>\AyanamiTaskManager.exe`.
/// Started through the data root's `current` junction, both paths stay on the junction,
/// so the woken desktop is always the currently installed version.
#[cfg(windows)]
pub fn desktop_executable(shim: &Path) -> Option<PathBuf> {
    let install = shim.parent()?.parent()?;
    let desktop = install.join("AyanamiTaskManager.exe");
    desktop.is_file().then_some(desktop)
}

/// On macOS both are inside `<name>.app/Contents`: the desktop is `MacOS/AyanamiTaskManager`,
/// this bridge is in any folder of it. A symbolic link on PATH leads back into the app.
#[cfg(not(windows))]
pub fn desktop_executable(shim: &Path) -> Option<PathBuf> {
    let shim = shim.canonicalize().ok()?;
    let contents = shim.parent()?.parent()?;
    let desktop = contents.join("MacOS").join("AyanamiTaskManager");
    (contents.ends_with("Contents") && desktop.is_file()).then_some(desktop)
}

/// Whether this bridge has asked the desktop to start yet, and whether one was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Wake {
    #[default]
    NotYet,
    Started,
    /// No desktop next to this shim (a development build), or it could not be started:
    /// what the data root says now is all there is to report.
    Impossible,
}

impl Wake {
    /// Wakes the desktop the first time it is called.
    pub fn once(&mut self) {
        if *self == Wake::NotYet {
            *self = if wake_desktop() {
                Wake::Started
            } else {
                Wake::Impossible
            };
        }
    }
}

/// Start the desktop hidden, in its own process group, without the Node-mode switch.
/// Returns whether a desktop was started.
///
/// This is a plain launch, not Job isolation: a desktop woken by an Agent host can still
/// end with that host (see docs/troubleshooting.md). After a spawn failure the caller
/// keeps waiting and reports ATM_RUNTIME_UNAVAILABLE.
pub fn wake_desktop() -> bool {
    let Some(desktop) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(desktop_executable)
    else {
        return false;
    };
    let mut command = std::process::Command::new(desktop);
    command
        .args(["--background", "--agent-wake"])
        .env_remove("ELECTRON_RUN_AS_NODE")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // Node's `windowsHide` additionally passes SW_HIDE in STARTUPINFO. That is not
    // reproduced (Rust's `show_window` is still unstable): for a GUI executable it only
    // overrides the first ShowWindow call, and a desktop started with --background never
    // shows a window by itself, so there is nothing for it to hide.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Not DETACHED_PROCESS: a detached console program opens a window for each console child (W8k).
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    // Its own group: Ctrl-C in the Agent's terminal must not reach it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    // Dropping the Child neither waits for nor kills it.
    command.spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_alive_and_an_absurd_pid_is_not() {
        assert!(pid_alive(std::process::id()));
        // PIDs are multiples of 4 on Windows; this one cannot exist.
        assert!(!pid_alive(0xFFFF_FFF1));
    }

    #[test]
    fn an_exited_process_is_not_alive() {
        let (shell, run) = if cfg!(windows) {
            ("cmd", "/c")
        } else {
            ("/bin/sh", "-c")
        };
        let mut child = std::process::Command::new(shell)
            .args([run, "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        // On Windows the handle is still held by `child`, so the PID cannot be reused yet.
        assert!(!pid_alive(pid));
    }

    /// Kept under the crate's own target directory, never %TEMP%, and removed even when
    /// an assertion fails.
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn desktop_is_looked_up_in_the_same_app() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-app-{}", std::process::id()));
        let scratch = Scratch(root);
        let contents = scratch.0.join("ATM.app").join("Contents");
        for folder in ["MacOS", "Resources"] {
            std::fs::create_dir_all(contents.join(folder)).unwrap();
        }
        let shim = contents.join("Resources").join("atm-mcp");
        std::fs::write(&shim, b"").unwrap();
        assert_eq!(desktop_executable(&shim), None);
        let desktop = contents.join("MacOS").join("AyanamiTaskManager");
        std::fs::write(&desktop, b"").unwrap();
        let desktop = desktop.canonicalize().unwrap();
        assert_eq!(desktop_executable(&shim), Some(desktop.clone()));
        let link = scratch.0.join("atm-mcp");
        std::os::unix::fs::symlink(&shim, &link).unwrap();
        assert_eq!(desktop_executable(&link), Some(desktop));
        // A development build next to a folder of that name is not an app.
        let loose = scratch.0.join("target");
        std::fs::create_dir_all(loose.join("debug")).unwrap();
        std::fs::create_dir_all(loose.join("MacOS")).unwrap();
        std::fs::write(loose.join("debug").join("atm-mcp"), b"").unwrap();
        std::fs::write(loose.join("MacOS").join("AyanamiTaskManager"), b"").unwrap();
        assert_eq!(
            desktop_executable(&loose.join("debug").join("atm-mcp")),
            None
        );
    }

    #[test]
    #[cfg(windows)]
    fn desktop_is_looked_up_one_level_above_resources() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("test-layout-{}", std::process::id()));
        let scratch = Scratch(root);
        let resources = scratch.0.join("resources");
        std::fs::create_dir_all(&resources).unwrap();
        let shim = resources.join("atm-mcp.exe");
        assert_eq!(desktop_executable(&shim), None);
        std::fs::write(scratch.0.join("AyanamiTaskManager.exe"), b"").unwrap();
        assert_eq!(
            desktop_executable(&shim),
            Some(scratch.0.join("AyanamiTaskManager.exe"))
        );
    }
}
