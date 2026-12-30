//! setup 与真实 3.x 进程的交接（W4i，07 §8，W3 peer r1 P2-02）：拉起开发用的无头二进制，用 setup 自己的等待循环
//! （`atm_install_state::handoff::await_healthy`，含 SERVICE_HEALTHY 的交叉核对）等它，覆盖 START、死亡，以及只有 2.x 数据时
//! 不开任何入口。接管、卡住与预算的规则在 `install-state/src/startup.rs` 的用例。

#![cfg(windows)]

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use atm_install_state::ProcessIdentity;
use atm_install_state::handoff::{self, Await};
use atm_install_state::procs;
use atm_install_state::startup::{self, WaitPolicy};
use support::*;

const VERSION: &str = "3.0.0-dev";

/// 一次交接的场地：新根 `N`、旧根 `L`、安装根（见证与记账在这里）。
struct Site {
    dir: PathBuf,
    n: PathBuf,
    legacy: PathBuf,
    install: PathBuf,
}

impl Site {
    fn new(name: &str, with_legacy: bool) -> Site {
        let dir = dir(name);
        let legacy = if with_legacy {
            legacy_root(&dir)
        } else {
            dir.join("L-missing")
        };
        Site {
            n: dir.join("N"),
            install: dir.join("install"),
            legacy,
            dir,
        }
    }

    fn launch(&self, txn: &str, legacy: &Path) -> Running {
        let (n, l, i) = (
            self.n.to_string_lossy().into_owned(),
            legacy.to_string_lossy().into_owned(),
            self.install.to_string_lossy().into_owned(),
        );
        let args = vec![
            "--n",
            &n,
            "--legacy",
            &l,
            "--version",
            VERSION,
            "--txn-start",
            txn,
            "--install-root",
            &i,
            "--background",
        ];
        let (_child, identity) =
            procs::spawn(Path::new(env!("CARGO_BIN_EXE_atm-runtime")), &args).unwrap();
        Running(identity)
    }

    fn wait(&self, txn: &str, who: &ProcessIdentity, policy: WaitPolicy) -> Result<(), String> {
        let health = self.install.join("state").join("health");
        let ledger = self
            .install
            .join("state")
            .join("txn")
            .join(txn)
            .join(handoff::LEDGER_FILE);
        handoff::await_healthy(
            &Await {
                health_dir: &health,
                v3_root: &self.n,
                ledger: &ledger,
                txn,
                version: VERSION,
                identity: who,
                policy,
                poll: Duration::from_millis(100),
            },
            &mut |line| eprintln!("{line}"),
        )
    }
}

/// 用例拉起的进程；用例结束（含失败）时按身份结束它。
struct Running(ProcessIdentity);

impl Running {
    fn kill(&self) {
        procs::terminate(&self.0);
        assert!(
            procs::wait_all_gone(std::slice::from_ref(&self.0), Duration::from_secs(20)),
            "the runtime did not exit"
        );
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        procs::terminate(&self.0);
        let _ = procs::wait_all_gone(std::slice::from_ref(&self.0), Duration::from_secs(20));
    }
}

fn policy(first: u64, stall: u64, cap: u64) -> WaitPolicy {
    WaitPolicy {
        first_progress: Duration::from_secs(first),
        stall: Duration::from_secs(stall),
        cap: Duration::from_secs(cap),
    }
}

/// START：全新安装，SERVICE_HEALTHY 成立（见证、lease、daemon.json、`/health`、端口归属逐项对上）。
/// 见证只认本事务：用别的 txn 去等，同一个健康的进程也永远不算成功。
#[test]
fn a_start_is_healthy_only_through_its_own_witness() {
    let s = Site::new("handoff-start", false);
    let p = s.launch("T1", &s.legacy);
    s.wait("T1", &p.0, policy(60, 600, 600)).unwrap();
    let descriptor: serde_json::Value =
        serde_json::from_slice(&std::fs::read(s.n.join("runtime/daemon.json")).unwrap()).unwrap();
    assert_eq!(descriptor["pid"], p.0.pid);
    assert_eq!(descriptor["layout"], "single");
    let other = s.wait("T-OTHER", &p.0, policy(2, 600, 600)).unwrap_err();
    assert!(other.starts_with("START_TIMEOUT"), "{other}");
}

/// F17：进程死了立刻判失败，不等满预算；准入随之放掉。已经健康过的安装再启动、旁边留着旧的 2.x 目录也照常。
#[test]
fn a_dead_start_fails_at_once_and_the_next_one_is_healthy() {
    let s = Site::new("handoff-death", false);
    let p = s.launch("T1", &s.legacy);
    s.wait("T1", &p.0, policy(60, 600, 600)).unwrap();
    p.kill();
    let dead = s.wait("T1", &p.0, policy(60, 600, 600)).unwrap_err();
    assert!(dead.starts_with("START_HOST_EXITED"), "{dead}");
    assert!(startup::await_admission_released(
        &s.n,
        startup::ADMISSION_GRACE
    ));
    let again = s.launch("T2", &legacy_root(&s.dir));
    s.wait("T2", &again.0, policy(60, 600, 600)).unwrap();
}

/// 只有 2.x 的数据（ATM-D-806）：进程报出原因后退出（退出码 7），setup 的等待立刻失败；没有 daemon.json、
/// 没有见证、没有空库，旧数据不动。
#[test]
fn a_start_with_only_2x_data_never_publishes_an_entry() {
    let s = Site::new("handoff-legacy", true);
    let before = tree(&s.legacy);
    let p = s.launch("T1", &s.legacy);
    let failed = s.wait("T1", &p.0, policy(60, 600, 600)).unwrap_err();
    assert!(failed.starts_with("START_HOST_EXITED"), "{failed}");
    assert!(!s.n.join("runtime/daemon.json").exists());
    assert!(s.n.join("runtime/legacy-data.json").exists());
    assert!(!s.n.join("data").exists());
    assert!(!s.install.join("state/health/service-T1.json").exists());
    assert!(tree(&s.legacy) == before, "L was touched");
}
