//! job `vault.cleanup`（ADR-020 §7.4；规格 §6.13）：入口开放后先跑一轮（宿主启动时），之后每小时一轮。一轮做什么见
//! [`atm_service::vault::cleanup`]；同一时刻只有这一个线程在跑。

use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use atm_domain::principal::{JobId, Principal};
use atm_domain::time::Timestamp;
use atm_service::vault::cleanup::CleanupReport;
use atm_service::write::Service;

/// 第一轮在开放后多久跑（与维护错开，不抢同一个写入口）。
pub const FIRST_RUN: Duration = Duration::from_millis(3500);
/// 之后每轮的间隔。
pub const EVERY: Duration = Duration::from_secs(60 * 60);

fn now() -> Timestamp {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    Timestamp::from_millis(i64::try_from(ms).unwrap_or(i64::MAX))
}

/// 跑一轮（以 job `vault.cleanup` 的身份）。
pub fn run_once(svc: &Service, at: Timestamp) -> Result<CleanupReport, String> {
    svc.vault_cleanup(&Principal::system_job(JobId::VaultCleanup), at)
        .map_err(|e| e.code.as_str().to_owned())
}

/// 宿主启动时的运行回收（规格 §6.7「宿主启动时的回收」；以 job `vault.cleanup` 的身份）：上一个宿主留下的运行改成
/// `INTERRUPTED`、删掉私有目录。只在入口开放之前调用一次。
pub fn recover_runs(svc: &Service) -> Result<atm_service::vault::run_views::RecoverReport, String> {
    svc.vault_recover_runs(&Principal::system_job(JobId::VaultCleanup))
        .map_err(|e| e.code.as_str().to_owned())
}

pub struct VaultCleanup {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}

impl VaultCleanup {
    /// 过 `first` 跑第一轮，之后每 `every` 一轮。
    pub fn start(svc: Arc<Service>, first: Duration, every: Duration) -> VaultCleanup {
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("atm-vault-cleanup".into())
            .spawn(move || {
                let mut wait = first;
                loop {
                    match stopped.recv_timeout(wait) {
                        Err(RecvTimeoutError::Timeout) => {}
                        _ => return,
                    }
                    if let Err(code) = run_once(&svc, now()) {
                        atm_domain::diag::emit(&format!(
                            "atm-runtime: vault cleanup failed: {code}"
                        ));
                    }
                    wait = every;
                }
            })
            .expect("spawn the vault cleanup thread");
        VaultCleanup { stop, thread }
    }

    /// 停下并等正在跑的那一轮结束。
    pub fn stop(self) {
        let _ = self.stop.send(());
        let _ = self.thread.join();
    }
}
