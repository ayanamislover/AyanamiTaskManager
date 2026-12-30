//! Processes by pid *and* creation time, so a recycled pid is never taken for the process
//! the journal recorded (§6 QUIESCE/SEAL, witness checks).
//!
//! 创建时间在每个系统上都是 FILETIME 刻度（1601 年起、每刻 100 ns）：daemon.lock 与 `X-ATM-Client` 因此只有一种格式。

use std::path::PathBuf;

use crate::ProcessIdentity;

#[cfg(windows)]
#[path = "procs_windows.rs"]
mod imp;
#[cfg(not(windows))]
#[path = "procs_macos.rs"]
mod imp;

#[cfg(not(windows))]
pub use imp::pid_alive;
#[cfg(windows)]
pub use imp::{find, parent_of, snapshot, spawn, start_retrying, terminate, wait_all_gone};

/// FILETIME (100 ns since 1601) → .NET ticks (100 ns since 0001), the unit the daemon lock
/// records as `createdAtTicks`.
const FILETIME_TO_DOTNET_TICKS: u64 = 504_911_232_000_000_000;

#[derive(Debug, Clone)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub image: Option<PathBuf>,
    /// FILETIME of creation.
    pub created: u64,
}

impl Proc {
    pub fn started_at_ms(&self) -> u64 {
        filetime_to_unix_ms(self.created)
    }
    pub fn identity(&self) -> ProcessIdentity {
        ProcessIdentity {
            pid: self.pid,
            started_at_ms: self.started_at_ms(),
            image: self
                .image
                .as_ref()
                .map(|image| image.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }
}

pub fn filetime_to_unix_ms(filetime: u64) -> u64 {
    (filetime / 10_000).saturating_sub(11_644_473_600_000)
}

pub fn filetime_to_dotnet_ticks(filetime: u64) -> u64 {
    filetime + FILETIME_TO_DOTNET_TICKS
}

pub fn alive(identity: &ProcessIdentity) -> bool {
    find(identity.pid).is_some_and(|proc| proc.started_at_ms() == identity.started_at_ms)
}

/// 还活着的那个进程。
#[cfg(not(windows))]
pub fn find(pid: u32) -> Option<Proc> {
    let raw = imp::look(pid)?;
    Some(Proc {
        pid,
        parent: raw.parent,
        image: imp::image(pid),
        created: raw.created,
    })
}

#[cfg(not(windows))]
pub fn parent_of(pid: u32) -> Option<u32> {
    imp::look(pid).map(|raw| raw.parent)
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_found_with_a_stable_identity() {
        let me = find(std::process::id()).unwrap();
        assert_eq!(
            me.image
                .as_deref()
                .map(|image| image.canonicalize().unwrap()),
            Some(std::env::current_exe().unwrap().canonicalize().unwrap())
        );
        assert_eq!(parent_of(me.pid), Some(me.parent));
        let identity = me.identity();
        assert!(alive(&identity));
        let recycled = ProcessIdentity {
            started_at_ms: identity.started_at_ms + 1,
            ..identity
        };
        assert!(!alive(&recycled));
    }
}
