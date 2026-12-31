//! ATM 3 的无头运行时（W4i）：准入 → 启动判定 → 发布入口 → 调度。
//!
//! 顺序是硬约束（07 §2–§4）：
//! - 拿到准入（`N\runtime\service.lock` + 旧版已静止）之前什么都不做；
//! - 走到 PUBLISHED 之前不起任何入口：不起 HTTP、不写 daemon.json、不起调度器；
//! - 只有 2.x 的数据、没有转换过的 3.x 数据时停下（[`BootError::LegacyData`]）：这个版本不带转换（ATM-D-806），
//!   不建空库、不动旧根。
//!
//! 健康只认 SERVICE_HEALTHY 见证（[`entries`]）。

pub mod entries;
pub mod guard;
pub mod rng;
#[cfg(windows)]
pub mod vault_keys;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atm_install_state::procs;
use atm_store::publication::{
    self as cv, Admission, AdmitError, Layout, ManifestState, Quiesce, Startup,
};

/// setup 拉起本进程时给的交接信息（`--txn-start`）。
#[derive(Clone, Debug)]
pub struct Handoff {
    pub txn: String,
    /// 安装根：见证写在 `<installRoot>\state\health\service-<txn>.json`。
    pub install_root: PathBuf,
}

/// 本进程的身份，按 setup 读回来的同一口径。
#[derive(Clone, Debug)]
pub struct Me {
    pub pid: u32,
    /// .NET 刻度（lease 的 `createdAtTicks`）。
    pub created_ticks: u64,
    /// Unix 毫秒（见证的 `startedAtMs`）。
    pub started_at_ms: u64,
}

impl Me {
    pub fn current() -> Me {
        let me = procs::find(std::process::id()).expect("this process is visible to itself");
        Me {
            pid: me.pid,
            created_ticks: procs::filetime_to_dotnet_ticks(me.created),
            started_at_ms: me.started_at_ms(),
        }
    }
}

/// 启动过程中可观察的节点，按发生顺序报给 [`Options::observe`]。用例用它核对顺序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Admitted,
    /// 一次发布走到了 PUBLISHED（全新安装或补写 PUBLISHED）。
    Published,
    Lease,
    Http,
    Descriptor,
    Witness,
    Scheduler,
    /// 入口全部撤下。
    Withdrawn,
}

pub struct Options {
    /// 新根 `N`。
    pub n: PathBuf,
    /// 旧根 `L`。
    pub legacy: PathBuf,
    pub version: String,
    pub handoff: Option<Handoff>,
    /// 旧版是否静止（07 §2 第 2 条）。
    pub quiesce: Box<dyn Fn() -> Quiesce + Send + Sync>,
    pub sweep_every: Duration,
    pub observe: Arc<dyn Fn(Event) + Send + Sync>,
    /// 托盘计数与系统通知的去处（宿主给；W5f）。`None` 不起观察器（e2e、独立运行时）。
    pub notify: Option<atm_jobs::notify::Sink>,
    /// 起 job `maintenance`（W5h：DAILY / WEEKLY 备份与保留策略）。宿主起；e2e、独立运行时不起。
    pub maintenance: bool,
    /// 起 job `metrics.capture`（W5h2：任务操作之后的工程指标采集）。宿主起；e2e、独立运行时不起。
    pub metrics_capture: bool,
    /// 手机同步与 Claude 派单（W7e）：入口发布之后在后台起。`None` 不起（独立运行时）。
    pub mobile: Option<entries::Mobile>,
    /// 多台电脑同步（ADR-019、ADR-021）；与 `mobile` 互不依赖。`None` 不起（独立运行时）。
    pub desk: Option<entries::Desk>,
    /// 开放入口之前问一次（写 lease 之前）：返回 false 就不开、启动以失败结束。宿主用它让「退出」与「开始开放入口」
    /// 互斥（peer W6 r9 P2-01）。`None` 一律开。
    pub may_open: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

#[derive(Debug)]
pub enum BootError {
    /// 另一个实例持有准入（F7）。
    AlreadyRunning,
    /// 旧版还没静止：不启动。
    WaitLegacyQuiesce(String),
    /// 已发布的这一代库缺失或读不出（[`Startup::Damaged`]）：不服务、不动文件，等用户 `atm recover --offline`。
    /// 重试没有用，宿主不自动重试。
    Damaged {
        generation: String,
        reason: String,
    },
    /// 只有 2.x 的数据（[`Startup::LegacyOnly`]）：先装 [`cv::LAST_CONVERTING_VERSION`] 转换一次。重试没有用。
    LegacyData {
        reason: String,
    },
    Failed(String),
}

impl std::fmt::Display for BootError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BootError::AlreadyRunning => write!(f, "another instance holds the admission"),
            BootError::WaitLegacyQuiesce(why) => write!(f, "WAIT_LEGACY_QUIESCE: {why}"),
            BootError::Damaged { generation, reason } => {
                write!(f, "DATABASE_DAMAGED: generation {generation}: {reason}")
            }
            BootError::LegacyData { reason } => write!(
                f,
                "LEGACY_DATA_ONLY: {reason}; install ATM {} once to convert it, then upgrade",
                cv::LAST_CONVERTING_VERSION
            ),
            BootError::Failed(why) => write!(f, "{why}"),
        }
    }
}

fn failed(e: impl std::fmt::Display) -> BootError {
    BootError::Failed(e.to_string())
}

/// 手机同步与 Claude 派单（W7e）：宿主与界面拿状态槽、常量用。
pub use atm_dispatch as dispatch;
/// 托盘计数与系统通知（W5f）：观察器交给宿主的东西。
pub use atm_jobs::notify::{Notice, Observation, Sink, TrayCounts};
/// 本地更新的协调（W5g）：宿主持有，与服务的入口无关（不可用时也能查更新）。
pub use atm_jobs::update;
pub use atm_sync as sync;

/// 入口开着。持有准入直到被丢弃。
///
/// 丢弃与 [`Serving::stop`] 走同一个有序关闭：先撤入口，最后才释放准入（W4i peer r1 P1-02）。
pub struct Serving {
    // 字段按声明顺序在 `drop` 体之后释放：准入放在最后一个。
    entries: Mutex<Option<entries::Entries>>,
    observe: Arc<dyn Fn(Event) + Send + Sync>,
    port: u16,
    instance_id: String,
    lease_generation: u64,
    generation: String,
    _admission: Admission,
}

impl Serving {
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }
    pub fn lease_generation(&self) -> u64 {
        self.lease_generation
    }
    /// 发布物的 generation（`M.generation`）。
    pub fn generation(&self) -> &str {
        &self.generation
    }

    /// `/system/status` 的发布状态（07 §7）：Agent 入口与界面答同一份。
    pub fn conversion(&self) -> serde_json::Value {
        entries::conversion_status(&self.generation)
    }

    /// 入口开着时的服务与入口的 tokio 运行时：同进程的界面派发用（W5）。入口撤下之后是 `None`。
    pub fn service(&self) -> Option<(Arc<atm_service::write::Service>, tokio::runtime::Handle)> {
        let guard = match self.entries.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.as_ref().map(|e| (e.service().clone(), e.handle()))
    }

    /// 评审派单（入口开着、且起了时）：设置页读写评审方配置（ATM-T-1286）。
    pub fn reviews(&self) -> Option<atm_dispatch::review_dispatch::ReviewDispatcher> {
        let guard = match self.entries.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.as_ref().and_then(|e| e.reviews())
    }

    /// 手机同步与派单的状态槽（入口开着、且起了这两个功能时）：设置页与任务抽屉经它拿功能（W7e）。
    pub fn mobile(&self) -> Option<Arc<atm_dispatch::mobile::Features>> {
        let guard = match self.entries.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.as_ref().and_then(|e| e.mobile())
    }

    /// 多台电脑同步的管理入口（入口开着、且起了它时）：设置页「多台电脑」经它开启、加入、退出（WI-11）。
    pub fn desk(&self) -> Option<Arc<atm_sync::desk_admin::DeskAdmin>> {
        let guard = match self.entries.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.as_ref().and_then(|e| e.desk())
    }

    /// Agent 入口的地址与令牌（入口开着时）：设置页「复制配置」里的 HTTP 配置要它们。只在内存里传，不进日志。
    pub fn agent_endpoint(&self) -> Option<(String, String)> {
        let guard = match self.entries.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.as_ref().map(|e| {
            (
                format!("http://127.0.0.1:{}", e.port()),
                e.token().to_owned(),
            )
        })
    }

    /// 撤下入口（测试与正常退出用）。与丢弃一样，只是事件交给 `observe`。
    pub fn stop(mut self, observe: &(dyn Fn(Event) + Send + Sync)) {
        self.shut_down(observe);
    }

    /// 撤入口。做过一次之后再调什么也不做。
    fn shut_down(&mut self, observe: &(dyn Fn(Event) + Send + Sync)) {
        let taken = match self.entries.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(e) = taken {
            e.withdraw(observe);
        }
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        let observe = self.observe.clone();
        self.shut_down(&*observe);
        // 之后字段依次释放，准入最后。
    }
}

/// 正式宿主的旧版静止判定（07 §2 第 2 条）：`L\runtime\daemon.lock` 的持有者还活着（pid 与创建时间都对得上，
/// 与 setup 的 `service_lease` 同一口径）就不静止。旧版的宿主与 3.0 宿主共用同一把单实例互斥，
/// 两者不会同时是主实例；这里拦的是没有宿主、单独跑着的 2.x 服务（以及 1.x 主进程，它也持有这份 lease）。
#[cfg(windows)]
pub fn legacy_quiesce(legacy: &std::path::Path) -> Quiesce {
    match atm_install_state::service::lease_holder(&legacy.join("runtime")) {
        Some(pid) => Quiesce::Wait(format!("the 2.x service (pid {pid}) still holds its lease")),
        None => Quiesce::Quiet,
    }
}

/// 1.x、2.x 只有 Windows 版：没有要等的。
#[cfg(not(windows))]
pub fn legacy_quiesce(_legacy: &std::path::Path) -> Quiesce {
    Quiesce::Quiet
}

fn now_iso() -> String {
    atm_install_state::startup::iso_utc(atm_install_state::startup::now_ms())
}

/// 启动到「入口开着」为止。判定最多绕 8 圈（丢弃没做完的安装 → 重建 → 再判定），绕不完就是有缺陷，报失败。
pub fn start(o: &Options) -> Result<Serving, BootError> {
    // txn 拼进见证的文件名（`service-<txn>.json`）：在任何写入之前核对它是单独一层（W4i peer r3 P1-01）。
    if let Some(h) = &o.handoff
        && !atm_install_state::is_path_name(&h.txn)
    {
        return Err(failed(format!("{:?} is not a transaction id", h.txn)));
    }
    let layout = Layout::new(&o.n);
    let admission = cv::admit(&layout, || (o.quiesce)()).map_err(|e| match e {
        AdmitError::AlreadyRunning => BootError::AlreadyRunning,
        AdmitError::WaitLegacyQuiesce(why) => BootError::WaitLegacyQuiesce(why),
        AdmitError::Io(e) => failed(e),
    })?;
    (o.observe)(Event::Admitted);
    // 离线恢复做到一半（03 §2.5 R3）：库可能已经移走、暂存的还没换进来。不启动，等用户再跑一次 recover 续做。
    if let Some(backup) = atm_store::recover::interrupted(&layout) {
        return Err(failed(format!(
            "an offline recovery to backup {backup} is unfinished; run `atm recover --offline` again to complete it"
        )));
    }
    // 拿到准入就没有别的实例在服务：上一个进程被杀时留下的 daemon.json 是过期的，先撤掉，
    // 免得桥连向一个不存在的服务。
    match std::fs::remove_file(layout.runtime().join(entries::DESCRIPTOR)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(failed(format!("remove the stale daemon.json: {e}")));
        }
        _ => {}
    }
    let me = Me::current();
    for _ in 0..8 {
        let at = now_iso();
        // 读不了 `L` 就当它在：不会当成全新安装建空库。
        let legacy_exists = cv::legacy_present(&o.legacy).unwrap_or(true);
        let generation = match cv::decide(&layout, legacy_exists) {
            Startup::Damaged { generation, reason } => {
                // 不移动、不重建：3.0 里的写入只能从这一代的备份找回（W8f-3）。
                atm_domain::diag::emit(&format!(
                    "atm-runtime: generation {generation} cannot be served: {reason}"
                ));
                // 「只有 2.x 数据」的记录不再成立；CLI 与桥先读它，留着会盖住损坏状态。
                cv::clear_legacy_data(&layout).map_err(failed)?;
                return Err(BootError::Damaged { generation, reason });
            }
            Startup::FreshInstall => {
                let g = rng::ulid();
                cv::fresh_install(&layout, &g, &at).map_err(failed)?;
                (o.observe)(Event::Published);
                continue;
            }
            Startup::FinishPublishing { generation } => {
                let was = match cv::read_manifest(&layout) {
                    ManifestState::Missing => "missing".to_owned(),
                    ManifestState::Corrupt => "unreadable".to_owned(),
                    ManifestState::Present(m) => {
                        format!("{} for generation {}", m.phase.as_str(), m.generation)
                    }
                };
                atm_domain::diag::emit(&format!(
                    "atm-runtime: the manifest was {was}; serving generation {generation} from the database"
                ));
                // 库读得出就服务。清单写不成（被别的程序占着）不挡：下次启动再写。
                match cv::finish_publishing(&layout, &generation, &at) {
                    Ok(()) => (o.observe)(Event::Published),
                    Err(e) => atm_domain::diag::emit(&format!(
                        "atm-runtime: the manifest could not be written: {e}"
                    )),
                }
                generation
            }
            Startup::Restart { generation } => {
                cv::discard_attempt(&layout, &generation).map_err(failed)?;
                continue;
            }
            Startup::LegacyOnly { reason } => {
                // 桥与 CLI 据此告诉 Agent 要用户处理，而不是一直等。
                cv::clear_damaged(&layout).map_err(failed)?;
                cv::enter_legacy_data(&layout, &reason, &at).map_err(failed)?;
                return Err(BootError::LegacyData { reason });
            }
            Startup::Published(m) => m.generation,
        };
        // 这一代能服务：之前留下的状态不再成立（W8h）。
        cv::clear_damaged(&layout).map_err(failed)?;
        cv::clear_legacy_data(&layout).map_err(failed)?;
        return serve(o, layout, admission, me, generation);
    }
    Err(failed("the startup decision did not settle after 8 rounds"))
}

/// 开放入口。
fn serve(
    o: &Options,
    layout: Layout,
    admission: Admission,
    me: Me,
    generation: String,
) -> Result<Serving, BootError> {
    let opened = entries::publish(&entries::Publish {
        layout: &layout,
        legacy: &o.legacy,
        version: &o.version,
        generation: &generation,
        handoff: o.handoff.as_ref(),
        me: &me,
        sweep_every: o.sweep_every,
        observe: &*o.observe,
        notify: o.notify.clone(),
        maintenance: o.maintenance,
        metrics_capture: o.metrics_capture,
        mobile: o.mobile.as_ref(),
        desk: o.desk.as_ref(),
        may_open: o.may_open.as_deref(),
    })
    .map_err(BootError::Failed)?;
    let (port, instance_id, lease_generation) = (
        opened.port(),
        opened.instance_id().to_string(),
        opened.lease_generation(),
    );
    Ok(Serving {
        entries: Mutex::new(Some(opened)),
        observe: o.observe.clone(),
        port,
        instance_id,
        lease_generation,
        generation,
        _admission: admission,
    })
}
