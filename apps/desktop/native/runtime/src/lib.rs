//! ATM 3 的无头运行时（W4i）：准入 → 启动判定 / 转换 → 权威判定 → 发布入口 → 调度。
//!
//! 顺序是硬约束（07 §2–§7）：
//! - 拿到准入（`N\runtime\service.lock` + 旧版已静止）之前什么都不做；
//! - 走到 PUBLISHED、并且权威判定放行之前不起任何入口：不起 HTTP、不写 daemon.json、不起调度器；
//! - `A` 不是与 `M` 对得上的 v3，或这次的 `L` 不是 `M` 记下的转换源，先阻塞比较，再决定开不开入口；
//! - 数据源冲突时只写 `N\runtime\startup-state.json`，入口一个都不开；后台比较发现冲突时先撤下入口，再写它。
//!
//! 转换与阻塞比较期间把进度写给 setup（[`progress::Reporter`]）；健康只认 SERVICE_HEALTHY 见证（[`entries`]）。

pub mod entries;
pub mod guard;
pub mod progress;
pub mod rng;
pub mod secrets;
pub mod vault_keys;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atm_install_state::procs;
use atm_store::conversion::{
    self as cv, Admission, AdmitError, AuthorityState, CompareOptions, Comparison, Layout,
    Manifest, Quiesce, RunOptions, Seal, Startup, StartupState, Verdict,
};

pub use progress::Drill;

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
    /// Unix 毫秒（见证与进度的 `startedAtMs` / `process_created_at`）。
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
    /// 一次转换走到了 PUBLISHED（含全新安装与补写 PUBLISHED）。
    Published,
    /// 开放入口之前的阻塞比较开始。
    BlockingCompare,
    /// 入口开放之后的后台比较开始。
    BackgroundCompare,
    Lease,
    Http,
    Descriptor,
    Witness,
    Scheduler,
    /// 入口全部撤下（后台比较发现冲突）。
    Withdrawn,
    /// 写下了数据源冲突的启动状态。
    Conflict,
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
    pub allow_real_data_root: bool,
    pub real_data_root: Option<PathBuf>,
    pub secrets_check: Option<fn(&[u8]) -> bool>,
    pub sweep_every: Duration,
    pub drill: Drill,
    pub observe: Arc<dyn Fn(Event) + Send + Sync>,
    /// 托盘计数与系统通知的去处（宿主给；W5f）。`None` 不起观察器（e2e、独立运行时）。
    pub notify: Option<atm_jobs::notify::Sink>,
    /// 起 job `maintenance`（W5h：DAILY / WEEKLY 备份与保留策略）。宿主起；e2e、独立运行时不起。
    pub maintenance: bool,
    /// 起 job `metrics.capture`（W5h2：任务操作之后的工程指标采集）。宿主起；e2e、独立运行时不起。
    pub metrics_capture: bool,
    /// 手机同步与 Claude 派单（W7e）：入口发布之后在后台起。`None` 不起（独立运行时）。
    pub mobile: Option<entries::Mobile>,
    /// 开放入口之前问一次（写 lease 之前）：返回 false 就不开、启动以失败结束。宿主用它让「退出」与「开始开放入口」
    /// 互斥（peer W6 r9 P2-01）。`None` 一律开。
    pub may_open: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

#[derive(Debug)]
pub enum BootError {
    /// 另一个实例持有准入（F7）。
    AlreadyRunning,
    /// 旧版还没静止：不转换、不发布。
    WaitLegacyQuiesce(String),
    /// 已发布的这一代库缺失或读不出（[`Startup::Damaged`]）：不服务、不动文件，等用户 `atm recover --offline`。
    /// 重试没有用，宿主不自动重试。
    Damaged {
        generation: String,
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
/// 本地更新的协调（W5g）：宿主持有，与服务的入口无关（冲突、不可用时也能查更新）。
pub use atm_jobs::update;
pub use atm_sync as sync;

/// 后台比较的结论。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Background {
    /// 不变（或 `L` 不在了）：照常服务。
    Unchanged,
    /// 变了或 UNKNOWN：入口已撤下，启动状态已写。
    Conflict(StartupState),
    /// 撤下入口之后写启动状态失败。
    Failed(String),
}

/// 入口开着。持有准入直到被丢弃。
///
/// 丢弃与 [`Serving::stop`] 走同一个有序关闭：先让后台比较不再动手并等它结束，再撤入口，最后才释放准入。
/// 后台线程持有入口的引用，只丢掉 `JoinHandle` 不会让它停下（W4i peer r1 P1-02）。
pub struct Serving {
    // 字段按声明顺序在 `drop` 体之后释放：准入放在最后一个。
    entries: Arc<Mutex<Option<entries::Entries>>>,
    observe: Arc<dyn Fn(Event) + Send + Sync>,
    background: Option<mpsc::Receiver<Background>>,
    /// 后台比较线程与它的取消标志：停下时先让它不再动手，等它结束，再撤入口。
    compare: Option<(std::thread::JoinHandle<()>, Arc<AtomicBool>)>,
    port: u16,
    instance_id: String,
    lease_generation: u64,
    generation: String,
    _admission: Admission,
}

/// 数据源冲突：入口一个都没开，持有准入，等用户在窗口里选（[`Conflicted::choose`]，B2）。
pub struct Conflicted {
    _admission: Admission,
    pub state: StartupState,
}

/// 用户在窗口里对数据源冲突的选择（07 §7）。只认 User（B2）：宿主只从可信的 WebView 收它。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceChoice {
    /// 「沿用 3.0（忽略 2.x 期间的修改）」。
    KeepV3,
    /// 「从 2.x 重新转换（当前 3.0 数据封存）」。
    Reconvert,
}

impl Conflicted {
    /// 落下用户的选择，放掉准入，再按选择启动一次（同一个 handoff：setup 等的还是这个进程）。
    ///
    /// - 沿用 3.0：重新比较一次，把这次的 business_digest' 绑进 `A=v3 by user-choice`；比较不了时只放行这一次
    ///   （见 `choose_v3`）。3.0 的数据是从另一个数据根转换来的（B3）时拒绝：这里的比较绑不到那个根，下一次启动还会冲突。
    /// - 重新转换：封存当前 generation（Superseded），下一次启动走 S2。
    ///
    /// 这一次启动不做后台比较：用户刚刚就是看着这次比较做的决定。2.x 比较不了时（UNKNOWN），后台比较会立刻
    /// 得出同样的 UNKNOWN、当场推翻这个决定；下一次正常启动照旧比较，仍比较不了就再问（07 §6）。
    ///
    /// 选择本身不写任何业务数据。做到一半被杀，下一次启动还是冲突，再问一次（`choose_v3` 先写 `A` 再清启动状态）。
    pub fn choose(self, o: &Options, choice: SourceChoice) -> Result<Started, BootError> {
        let layout = Layout::new(&o.n);
        let at = now_iso();
        match choice {
            SourceChoice::KeepV3 => {
                let cv::ManifestState::Present(m) = cv::read_manifest(&layout) else {
                    return Err(failed(
                        "SOURCE_KEEP_UNAVAILABLE: there is no 3.0 publication to keep",
                    ));
                };
                if !cv::converted_from(&m, &o.legacy) {
                    return Err(failed(format!(
                        "SOURCE_KEEP_UNAVAILABLE: the 3.0 data was converted from {}, not from {}",
                        m.source_root.as_deref().unwrap_or("?"),
                        o.legacy.display()
                    )));
                }
                let a = cv::read_authority(&layout);
                let cmp = compare(&layout, &m, &a, o, None);
                cv::choose_v3(&layout, &m, &cmp, &at).map_err(failed)?;
            }
            SourceChoice::Reconvert => {
                cv::choose_legacy(&layout, &at).map_err(failed)?;
            }
        }
        drop(self);
        boot(o, Compare::NotThisTime)
    }
}

/// 入口开放之后要不要在后台再比较一次 2.x（07 §6 末行）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Compare {
    InBackground,
    /// 刚按用户的选择落下决定（[`Conflicted::choose`]）。
    NotThisTime,
}

pub enum Started {
    Serving(Serving),
    Conflict(Conflicted),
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

    /// `/system/status` 的转换状态（07 §7）：Agent 入口与界面答同一份。
    pub fn conversion(&self) -> serde_json::Value {
        entries::conversion_status(&self.generation)
    }

    /// 后台比较的结论；没有后台比较（启动时已经阻塞比较过）或等不到时 `None`。
    pub fn background(&self, timeout: Duration) -> Option<Background> {
        self.background.as_ref()?.recv_timeout(timeout).ok()
    }

    /// 交出后台比较的结论通道（宿主在自己的线程上等它，不阻塞事件循环）。之后 [`Serving::background`] 返回 `None`。
    pub fn take_background(&mut self) -> Option<mpsc::Receiver<Background>> {
        self.background.take()
    }

    /// 入口开着时的服务与入口的 tokio 运行时：同进程的界面派发用（W5）。后台比较撤下入口之后是 `None`，
    /// 界面这时也不许再写（与 Agent 入口同一个开关）。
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

    /// 后台比较不再动手、等它结束，再撤入口。做过一次之后再调什么也不做。
    fn shut_down(&mut self, observe: &(dyn Fn(Event) + Send + Sync)) {
        if let Some((thread, cancel)) = self.compare.take() {
            cancel.store(true, Ordering::SeqCst);
            let _ = thread.join();
        }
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
pub fn legacy_quiesce(legacy: &std::path::Path) -> Quiesce {
    match atm_install_state::service::lease_holder(&legacy.join("runtime")) {
        Some(pid) => Quiesce::Wait(format!("the 2.x service (pid {pid}) still holds its lease")),
        None => Quiesce::Quiet,
    }
}

fn now_iso() -> String {
    atm_install_state::startup::iso_utc(atm_install_state::handoff::now_ms())
}

/// 启动到「入口开着」或「数据源冲突」为止。判定最多绕 8 圈（封存 → 重转 → 再判定），绕不完就是有缺陷，报失败。
pub fn start(o: &Options) -> Result<Started, BootError> {
    boot(o, Compare::InBackground)
}

fn boot(o: &Options, background: Compare) -> Result<Started, BootError> {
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
    // 免得桥在冲突或转换期间连向一个不存在的服务。
    match std::fs::remove_file(layout.runtime().join(entries::DESCRIPTOR)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(failed(format!("remove the stale daemon.json: {e}")));
        }
        _ => {}
    }
    let me = Me::current();
    let txn = o.handoff.as_ref().map_or("", |h| h.txn.as_str());
    let reporter = progress::Reporter::new(o.n.clone(), txn, me.started_at_ms, o.drill.clone());
    let report = |phase: &str, done: usize, total: usize, work: u64| {
        reporter.report(phase, done, total, work)
    };
    for _ in 0..8 {
        let at = now_iso();
        // 读不了 `L` 就当它在：转换会报出具体原因，不会当成全新安装建空库。
        let legacy_exists = cv::legacy_present(&o.legacy).unwrap_or(true);
        let m = match cv::decide(&layout, legacy_exists) {
            Startup::ResumeSeal => {
                // 续做时以意图文件里记下的种类为准，这里给的种类不用。
                cv::seal(&layout, Seal::Quarantine, &at).map_err(failed)?;
                continue;
            }
            Startup::Quarantine { reason } => {
                eprintln!("atm-runtime: quarantining the publication: {reason}");
                cv::seal(&layout, Seal::Quarantine, &at).map_err(failed)?;
                continue;
            }
            Startup::Damaged { generation, reason } => {
                // 不封存、不隔离、不重建：3.0 里的写入只能从这一代的备份找回（W8f-3）。
                eprintln!("atm-runtime: generation {generation} cannot be served: {reason}");
                return Err(BootError::Damaged { generation, reason });
            }
            Startup::FreshInstall => {
                let g = rng::ulid();
                reporter.set_generation(Some(&g));
                cv::fresh_install(&layout, &g, &at).map_err(failed)?;
                (o.observe)(Event::Published);
                continue;
            }
            Startup::FinishPublishing { generation } => {
                reporter.set_generation(Some(&generation));
                cv::finish_publishing(&layout, &at).map_err(failed)?;
                (o.observe)(Event::Published);
                continue;
            }
            step @ (Startup::FirstConversion | Startup::Restart { .. }) => {
                if let Startup::Restart { generation } = step {
                    let fresh = cv::restarting_fresh_install(&layout);
                    cv::discard_attempt(&layout, &generation).map_err(failed)?;
                    if fresh {
                        // 新装停在 PUBLISHING、尚未改名：丢弃后 `N` 回到什么都没发布的样子，重新判定走 S1 建空库，
                        // 不当成 2.x 转换（ATM-T-1239）。
                        continue;
                    }
                }
                let g = rng::ulid();
                reporter.set_generation(Some(&g));
                cv::run(
                    &layout,
                    RunOptions {
                        at: &at,
                        generation: &g,
                        legacy_root: &o.legacy,
                        allow_real_data_root: o.allow_real_data_root,
                        real_data_root: o.real_data_root.as_deref(),
                        secrets_check: o.secrets_check,
                        accept_unconvertible: &[],
                        hook: &mut |_| true,
                        progress: Some(&report),
                    },
                )
                .map_err(failed)?;
                (o.observe)(Event::Published);
                continue;
            }
            Startup::SourceConflict(state) => {
                // 走到冲突说明这一代读得出：之前留下的损坏状态不再成立（W8h）。
                cv::clear_damaged(&layout).map_err(failed)?;
                reporter.awaiting_user();
                (o.observe)(Event::Conflict);
                return Ok(Started::Conflict(Conflicted {
                    _admission: admission,
                    state,
                }));
            }
            Startup::Published(m) => m,
        };
        // 这一代又能服务了：之前留下的损坏状态不再成立（W8h）。
        cv::clear_damaged(&layout).map_err(failed)?;
        reporter.set_generation(Some(&m.generation));
        let a = cv::read_authority(&layout);
        if !cv::must_compare_before_serving(&a, &m, &o.legacy) {
            let background = (background == Compare::InBackground).then_some(a);
            return serve(o, layout, admission, me, m, background);
        }
        (o.observe)(Event::BlockingCompare);
        let cmp = compare(&layout, &m, &a, o, Some(&report));
        match cv::judge(&a, &m, &o.legacy, &cmp) {
            Verdict::Serve => {}
            Verdict::ResumeAfterRollback => {
                let AuthorityState::Present(prev) = &a else {
                    return Err(failed("resume after rollback without an authority record"));
                };
                cv::resume_after_rollback(&layout, prev, &at).map_err(failed)?;
            }
            Verdict::Reconvert => {
                cv::choose_legacy(&layout, &at).map_err(failed)?;
                continue;
            }
            Verdict::Conflict(why) => {
                let state = cv::enter_conflict(&layout, &m, &why, &at).map_err(failed)?;
                reporter.awaiting_user();
                (o.observe)(Event::Conflict);
                return Ok(Started::Conflict(Conflicted {
                    _admission: admission,
                    state,
                }));
            }
        }
        return serve(o, layout, admission, me, m, None);
    }
    Err(failed("the startup decision did not settle after 8 rounds"))
}

fn compare(
    layout: &Layout,
    m: &Manifest,
    a: &AuthorityState,
    o: &Options,
    progress: Option<cv::ProgressFn<'_>>,
) -> Comparison {
    let prev = match a {
        AuthorityState::Present(a) => Some(a),
        _ => None,
    };
    cv::compare(
        layout,
        m,
        cv::baseline(m, prev),
        &CompareOptions {
            legacy_root: &o.legacy,
            allow_real_data_root: o.allow_real_data_root,
            real_data_root: o.real_data_root.as_deref(),
            secrets_check: o.secrets_check,
            progress,
        },
    )
}

/// 开放入口。`background` 是要在后台比较时用的 `A`（启动时已经阻塞比较过就是 `None`）。
fn serve(
    o: &Options,
    layout: Layout,
    admission: Admission,
    me: Me,
    m: Manifest,
    background: Option<AuthorityState>,
) -> Result<Started, BootError> {
    let opened = entries::publish(&entries::Publish {
        layout: &layout,
        legacy: &o.legacy,
        version: &o.version,
        generation: &m.generation,
        handoff: o.handoff.as_ref(),
        me: &me,
        sweep_every: o.sweep_every,
        observe: &*o.observe,
        notify: o.notify.clone(),
        maintenance: o.maintenance,
        metrics_capture: o.metrics_capture,
        mobile: o.mobile.as_ref(),
        may_open: o.may_open.as_deref(),
    })
    .map_err(BootError::Failed)?;
    let (port, instance_id, lease_generation) = (
        opened.port(),
        opened.instance_id().to_string(),
        opened.lease_generation(),
    );
    let entries = Arc::new(Mutex::new(Some(opened)));
    let mut compare_thread = None;
    let receiver = background.map(|a| {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        let entries = entries.clone();
        let observe = o.observe.clone();
        let opts = Options {
            n: o.n.clone(),
            legacy: o.legacy.clone(),
            version: o.version.clone(),
            handoff: None,
            quiesce: Box::new(|| Quiesce::Quiet),
            allow_real_data_root: o.allow_real_data_root,
            real_data_root: o.real_data_root.clone(),
            secrets_check: o.secrets_check,
            sweep_every: o.sweep_every,
            drill: Drill::default(),
            observe: o.observe.clone(),
            notify: o.notify.clone(),
            maintenance: o.maintenance,
            metrics_capture: o.metrics_capture,
            // 比较线程不发布入口。
            mobile: None,
            may_open: None,
        };
        let m = m.clone();
        let thread = std::thread::Builder::new()
            .name("atm-compare".into())
            .spawn(move || {
                observe(Event::BackgroundCompare);
                let layout = Layout::new(&opts.n);
                let cmp = compare(&layout, &m, &a, &opts, None);
                if cancelled.load(Ordering::SeqCst) {
                    return;
                }
                let outcome = match cv::judge(&a, &m, &opts.legacy, &cmp) {
                    Verdict::Conflict(why) => {
                        // 先撤下入口（之后不再有业务写入），再写启动状态；发现之前写进 3.0 的数据留在 3.0 这一边。
                        if let Some(e) = entries.lock().unwrap().take() {
                            e.withdraw(&*observe);
                        }
                        match cv::enter_conflict(&layout, &m, &why, &now_iso()) {
                            Ok(state) => {
                                observe(Event::Conflict);
                                Background::Conflict(state)
                            }
                            Err(e) => Background::Failed(e.to_string()),
                        }
                    }
                    _ => Background::Unchanged,
                };
                let _ = tx.send(outcome);
            })
            .expect("spawn the compare thread");
        compare_thread = Some((thread, cancel));
        rx
    });
    Ok(Started::Serving(Serving {
        entries,
        observe: o.observe.clone(),
        background: receiver,
        compare: compare_thread,
        port,
        instance_id,
        lease_generation,
        generation: m.generation,
        _admission: admission,
    }))
}
