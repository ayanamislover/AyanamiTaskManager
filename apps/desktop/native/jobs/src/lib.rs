//! 调度器（W4i 的最小集合）：每分钟按客户端存活扫一次过期 session（S-012、R11 P1-3）。
//! 只在入口开放之后起，撤入口时先停下（由 `atm-runtime` 起停）。
//!
//! System 主体只在这个 crate 里构造（`domain/tests/principal_guard.rs`）。

pub mod agents;
mod i18n;
pub mod liveness;
pub mod maintenance;
pub mod metrics;
pub mod notify;
pub mod update;
pub mod vault;

use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::Duration;

use atm_domain::principal::{JobId, Principal};
use atm_service::session::SweepReport;
use atm_service::write::Service;

/// 扫一次。客户端是否存活按 [`crate::liveness::alive`]：活着的客户端只在 120 min 没心跳时才收，
/// 退出了的立刻收，没有身份的按存着的超时（`recovery.sessionTimeoutMinutes`，00 C-08 沿用 2.0）。
pub fn sweep_once(svc: &Service) -> Result<SweepReport, String> {
    let policy = svc.stored_sweep_policy().map_err(|e| e.to_string())?;
    svc.sweep_sessions(
        &Principal::system_job(JobId::StartupRecover),
        policy,
        &crate::liveness::alive,
    )
    .map_err(|e| e.to_string())
}

/// 自动搁置长期没动的任务（ATM-T-1336）。
pub fn shelve_once(svc: &Service) -> Result<usize, String> {
    svc.shelve_idle(&Principal::system_job(JobId::StartupRecover))
        .map(|done| done.values().sum())
        .map_err(|e| e.to_string())
}

/// 搁置到日子的拿回来（ATM-T-1348）。
pub fn wake_once(svc: &Service) -> Result<usize, String> {
    svc.wake_due(&Principal::system_job(JobId::StartupRecover))
        .map(|done| done.values().sum())
        .map_err(|e| e.to_string())
}

/// 多久看一次有没有该自动搁置的。
const SHELVE_EVERY: Duration = Duration::from_secs(3600);

pub struct Scheduler {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}

impl Scheduler {
    /// 立刻扫一次（启动恢复），之后每 `every` 一次。
    pub fn start(svc: Arc<Service>, every: Duration) -> Scheduler {
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("atm-jobs".into())
            .spawn(move || {
                // 每分钟一轮：同一个原因只记一次，换了原因或好过之后再坏才再记。
                let mut reported = None;
                let mut wake_failed = None;
                let mut first = true;
                let mut shelved_at: Option<std::time::Instant> = None;
                loop {
                    let failed = sweep_once(&svc).err();
                    if let Some(e) = &failed
                        && failed != reported
                    {
                        atm_domain::diag::emit(&format!("atm-runtime: sweep_sessions failed: {e}"));
                    }
                    reported = failed;
                    // 第一轮不看：通知的观察器比调度器晚启动，这时拿回来的，提醒就丢了。
                    if !std::mem::take(&mut first) {
                        let failed = wake_once(&svc).err();
                        if let Some(e) = &failed
                            && failed != wake_failed
                        {
                            atm_domain::diag::emit(&format!("atm-runtime: wake_due failed: {e}"));
                        }
                        wake_failed = failed;
                    }
                    if shelved_at.is_none_or(|t| t.elapsed() >= SHELVE_EVERY) {
                        shelved_at = Some(std::time::Instant::now());
                        match shelve_once(&svc) {
                            Ok(0) => {}
                            Ok(n) => atm_domain::diag::emit(&format!(
                                "atm-runtime: shelved {n} idle tasks"
                            )),
                            Err(e) => atm_domain::diag::emit(&format!(
                                "atm-runtime: shelve_idle failed: {e}"
                            )),
                        }
                    }
                    match stopped.recv_timeout(every) {
                        Err(RecvTimeoutError::Timeout) => continue,
                        _ => break,
                    }
                }
            })
            .expect("spawn the job thread");
        Scheduler { stop, thread }
    }

    /// 停下并等正在跑的那一轮结束：返回之后调度器不会再写任何东西。
    pub fn stop(self) {
        let _ = self.stop.send(());
        let _ = self.thread.join();
    }
}
