//! setup 等一个 START 的循环（07 §8），setup 与运行时的端到端用例共用这一份（W4i，W3 peer r1 P2-02）：
//! 健康只认 SERVICE_HEALTHY 见证。

use std::path::Path;
use std::time::{Duration, Instant};

use crate::ProcessIdentity;
use crate::procs;
use crate::service;
pub use crate::startup::now_ms;

/// 新拉起的宿主多久还不健康就算启动失败。
pub const START_BUDGET: Duration = Duration::from_secs(60);

/// 一次等待的全部输入。
pub struct Await<'a> {
    /// `<installRoot>\state\health`：见证所在。
    pub health_dir: &'a Path,
    /// 数据根 `N`：lease 与 daemon.json（与 atm-mcp 桥读的是同一份）在它的 `runtime` 下。
    pub v3_root: &'a Path,
    pub txn: &'a str,
    pub version: &'a str,
    pub identity: &'a ProcessIdentity,
    pub budget: Duration,
    /// 两次查看之间睡多久（setup 用 250 ms）。
    pub poll: Duration,
}

/// 等到 SERVICE_HEALTHY，或者判定失败：`START_HOST_EXITED`、`START_TIMEOUT`，后面跟最后一次健康核对没过的理由。
pub fn await_healthy(a: &Await<'_>) -> Result<(), String> {
    let runtime_dir = a.v3_root.join("runtime");
    let deadline = Instant::now() + a.budget;
    loop {
        let healthy = service::service_healthy(
            a.health_dir,
            &runtime_dir,
            a.txn,
            a.version,
            a.identity,
            Instant::now() + Duration::from_secs(10),
        );
        let Err(why) = healthy else {
            return Ok(());
        };
        if !procs::alive(a.identity) {
            return Err(format!("START_HOST_EXITED: {why}"));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "START_TIMEOUT: not healthy within {} s; {why}",
                a.budget.as_secs()
            ));
        }
        std::thread::sleep(a.poll);
    }
}
