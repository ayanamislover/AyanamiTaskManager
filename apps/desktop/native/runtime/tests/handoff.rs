//! setup 与真实进程的交接（W4i，07 §8，W3 peer r1 P2-02）：拉起开发用的无头二进制，用 setup 自己的等待循环
//! （`atm_install_state::handoff::await_healthy`，含 SERVICE_HEALTHY 的交叉核对）等它，覆盖 START、超时与死亡。

#![cfg(windows)]

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use atm_install_state::ProcessIdentity;
use atm_install_state::handoff::{self, Await, START_BUDGET};
use atm_install_state::procs;
use support::*;

const VERSION: &str = "3.0.0-dev";

/// 一次交接的场地：数据根 `N`、安装根（见证在这里）。
struct Site {
    n: PathBuf,
    install: PathBuf,
}

impl Site {
    fn new(name: &str) -> Site {
        let dir = dir(name);
        Site {
            n: dir.join("N"),
            install: dir.join("install"),
        }
    }

    fn launch(&self, txn: &str) -> Running {
        let (n, i) = (
            self.n.to_string_lossy().into_owned(),
            self.install.to_string_lossy().into_owned(),
        );
        let args = vec![
            "--n",
            &n,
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

    fn wait(&self, txn: &str, who: &ProcessIdentity, budget: Duration) -> Result<(), String> {
        handoff::await_healthy(&Await {
            health_dir: &self.install.join("state").join("health"),
            v3_root: &self.n,
            txn,
            version: VERSION,
            identity: who,
            budget,
            poll: Duration::from_millis(100),
        })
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

/// START：全新安装，SERVICE_HEALTHY 成立（见证、lease、daemon.json、`/health`、端口归属逐项对上）。
/// 见证只认本事务：用别的 txn 去等，同一个健康的进程也永远不算成功。
#[test]
fn a_start_is_healthy_only_through_its_own_witness() {
    let s = Site::new("handoff-start");
    let p = s.launch("T1");
    s.wait("T1", &p.0, START_BUDGET).unwrap();
    let descriptor: serde_json::Value =
        serde_json::from_slice(&std::fs::read(s.n.join("runtime/daemon.json")).unwrap()).unwrap();
    assert_eq!(descriptor["pid"], p.0.pid);
    assert_eq!(descriptor["layout"], "single");
    let other = s.wait("T-OTHER", &p.0, Duration::from_secs(2)).unwrap_err();
    assert!(other.starts_with("START_TIMEOUT"), "{other}");
}

/// F17：进程死了立刻判失败，不等满预算；准入随之放掉，再启动照常。
#[test]
fn a_dead_start_fails_at_once_and_the_next_one_is_healthy() {
    let s = Site::new("handoff-death");
    let p = s.launch("T1");
    s.wait("T1", &p.0, START_BUDGET).unwrap();
    p.kill();
    let dead = s.wait("T1", &p.0, START_BUDGET).unwrap_err();
    assert!(dead.starts_with("START_HOST_EXITED"), "{dead}");
    // 进程结束之后，系统释放它持有的文件锁是异步的（`LockFileEx` 的文档如此）。
    let released = (0..200).any(|_| {
        admission_released(&s.n) || {
            std::thread::sleep(Duration::from_millis(50));
            false
        }
    });
    assert!(released, "the admission is still held");
    let again = s.launch("T2");
    s.wait("T2", &again.0, START_BUDGET).unwrap();
}
