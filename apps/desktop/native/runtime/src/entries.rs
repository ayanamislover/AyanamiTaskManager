//! 发布 Agent 入口（07 §2 第 3 条之后、§6 判定放行之后）：lease 记录 → HTTP → daemon.json → 见证 → 调度器
//! → 观察器、维护、指标 → 手机同步与派单（W7e）。撤下按相反的顺序：
//! 先停手机同步与派单，再停调度器与 HTTP，再撤 daemon.json；撤下之后不会再有任何业务写入。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use atm_http::agent::Surface;
use atm_http::mcp::routes;
use atm_http::tools::PROFILES;
use atm_http::{AppState, Calls, Token, app, bind, serve};
use atm_install_state::durable;
use atm_service::write::Service;
use atm_store::publication::Layout;
use atm_store::{Config, Store};
use serde_json::{Value, json};

use crate::{Event, Handoff, Me};

pub const DESCRIPTOR: &str = "daemon.json";
pub const LEASE: &str = "daemon.lock";
/// 没有写入时观察器也读一轮的间隔（兜底；正常靠写线程的作业计数唤醒）。
const NOTIFY_FALLBACK: Duration = Duration::from_secs(5 * 60);

/// 手机同步与 Claude 派单要的宿主资源（W7e）。
#[derive(Clone)]
pub struct Mobile {
    /// 找本机的 claude（宿主按 Agent 环境找；smoke 构建换成沙箱）。
    pub resolve_claude: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    /// 连中继（正式是 WinHTTP）。
    pub transport: Arc<dyn atm_sync::transport::Transport>,
    pub log: Arc<dyn atm_sync::host::Log>,
    /// 派单会话继承的宿主环境（派单器再剥掉宿主会话变量）。
    pub base_env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    /// `%ComSpec%`：npm 装的 claude.cmd 经它起。
    pub comspec: Option<PathBuf>,
    /// 默认设备名（缺省取主机名）。
    pub device_name: Option<String>,
    /// 路由等功能起来的上限（正式 [`atm_dispatch::mobile::FEATURE_WAIT`]）。
    pub feature_wait: Duration,
    /// 派单跟踪的间隔（正式 [`atm_dispatch::dispatcher::TRACK_INTERVAL`]）。
    pub track_every: Duration,
    /// 找评审派单用的评审方（ATM-T-1286）。`None`：不起评审派单（演练与用例）。
    pub resolve_reviewer:
        Option<Arc<dyn Fn(atm_dispatch::reviewer::Engine) -> Option<PathBuf> + Send + Sync>>,
}

/// 多台电脑同步要的宿主资源（ADR-019、ADR-021）。不依赖手机同步与派单：只当局域网主机的那台可以只给这一份。
#[derive(Clone)]
pub struct Desk {
    /// 连中继或局域网里的主机（Windows 上是 WinHTTP；只当主机的给 `atm_sync::transport::NoNetwork`）。
    pub transport: Arc<dyn atm_sync::transport::Transport>,
    pub log: Arc<dyn atm_sync::host::Log>,
    /// 本机在名册里的名字（缺省取主机名）。
    pub device_name: Option<String>,
    /// 当局域网主机时听哪个地址（缺省是全部网卡）。
    pub listen: Option<std::net::IpAddr>,
}

pub struct Publish<'a> {
    pub layout: &'a Layout,
    /// 旧根 `L`：只读（转换时还在运行的 2.x 派单会话，日志在它的 `dispatch\logs\` 里）。
    pub legacy: &'a std::path::Path,
    pub version: &'a str,
    /// 发布物的 generation（`M.generation`），给 `/api/v1/system/status`。
    pub generation: &'a str,
    pub handoff: Option<&'a Handoff>,
    pub me: &'a Me,
    pub sweep_every: Duration,
    pub observe: &'a (dyn Fn(Event) + Send + Sync),
    pub notify: Option<atm_jobs::notify::Sink>,
    pub maintenance: bool,
    pub metrics_capture: bool,
    pub mobile: Option<&'a Mobile>,
    pub desk: Option<&'a Desk>,
    pub may_open: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
}

/// 开着的入口。丢弃时与 [`Entries::withdraw`] 一样撤下（只是不报 `Withdrawn`）：发布到一半出错或 panic
/// 时，已经开起来的 HTTP 与写下的 daemon.json 不会留给下一个实例（W4i peer r2 补查）。
pub struct Entries {
    /// 已经撤下：`withdraw` 之后的丢弃什么也不做。
    closed: bool,
    rt: tokio::runtime::Runtime,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    server: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
    scheduler: Option<atm_jobs::Scheduler>,
    notifier: Option<atm_jobs::notify::Notifier>,
    maintenance: Option<atm_jobs::maintenance::Maintenance>,
    vault_cleanup: Option<atm_jobs::vault::VaultCleanup>,
    metrics: Option<atm_jobs::metrics::MetricsCapture>,
    mobile: Option<Arc<atm_dispatch::mobile::Features>>,
    /// 多台电脑同步（WI-09 宿主接线）：开着同步就在轮询，本机是局域网主机时还开着中继；退出时停。
    desk: Option<Arc<atm_sync::desk_admin::DeskAdmin>>,
    reviews: Option<atm_dispatch::review_dispatch::ReviewDispatcher>,
    runtime_dir: PathBuf,
    instance_id: String,
    lease_generation: u64,
    port: u16,
    /// Agent 入口的令牌：只在内存里交给设置页的「复制配置」（getMcpConfigs），不进日志。
    token: String,
    svc: Arc<Service>,
}

/// 入口开着时的转换状态（07 §7）：开得起入口就是已发布。别的情形入口不开，答不到这里。
pub fn conversion_status(generation: &str) -> Value {
    json!({"phase": "PUBLISHED", "generation": generation})
}

fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    durable::write_atomic(path, value.to_string().as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))
}

/// 这一次 lease 的序号：上一次记录的加一。setup 核对 lease、daemon.json、见证与 `/health` 是同一个。
fn next_lease_generation(runtime_dir: &Path) -> u64 {
    let previous: Option<Value> =
        atm_install_state::read_json_limited(&runtime_dir.join(LEASE), 64 * 1024)
            .ok()
            .flatten();
    previous
        .as_ref()
        .and_then(|v| v.get("generation"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .saturating_add(1)
}

pub fn publish(p: &Publish<'_>) -> Result<Entries, String> {
    let runtime_dir = p.layout.runtime();
    std::fs::create_dir_all(&runtime_dir).map_err(|e| e.to_string())?;
    // 库要套用新迁移时先做 PRE_MIGRATION 备份（ADR-009、ADR-019 §12）；做不成就不迁移、不开入口。
    let at = atm_install_state::startup::iso_utc(atm_install_state::startup::now_ms());
    atm_store::backup_before_migration(&p.layout.database(), &p.layout.root.join("backups"), &at)
        .map_err(|e| {
        format!(
            "back up {} before migrating: {e}",
            p.layout.database().display()
        )
    })?;
    let store = Store::open(&p.layout.database(), Config::default())
        .map_err(|e| format!("open {}: {e}", p.layout.database().display()))?;
    // 离线恢复之后的第一次启动（R4）：推进各范围的 scope generation，记 `database.recovered`，删标记。
    let at = atm_install_state::startup::iso_utc(atm_install_state::startup::now_ms());
    atm_store::recover::settle(&store, p.layout, &at)
        .map_err(|e| format!("settle the offline recovery: {e}"))?;
    // A previous permanent deletion may have committed while its marker/attachment cleanup was
    // interrupted. Finish or roll it back before Agent, HTTP or the UI can observe this store.
    match atm_store::purge::finish_pending(&store) {
        // A committed deletion whose files an AV/file handle still holds is only retried at the
        // next startup; it does not belong to any live project, so the service stays available.
        Ok(settled) => {
            for (id, reason) in &settled.pending {
                atm_domain::diag::emit(&format!(
                    "ATM project deletion cleanup pending for {id}: {reason}"
                ));
            }
        }
        // Before commit, restoring staged attachments is essential: exposing the project now
        // would let Agent reads see a database whose external files are temporarily elsewhere.
        Err(e) => return Err(format!("settle pending project deletion: {e}")),
    }
    let svc = Service::new(store)
        .with_backups_root(p.layout.root.join("backups"))
        .with_exchange(atm_service::exchange::ExchangeConfig {
            exports: p.layout.root.join("exports"),
            app_version: p.version.to_string(),
        })
        .with_liveness(Arc::new(atm_jobs::liveness::alive));
    // 加密密钥库（ADR-020）：DPAPI 自检与 keyring 在这里读；不可用时密钥库整体不可用，别的功能照常。
    // macOS 上不接（ADR-021）。
    #[cfg(windows)]
    let svc = svc.with_vault(crate::vault_keys::open(&p.layout.data()));
    let svc = Arc::new(svc);
    // 密钥库运行器的启动回收（规格 §6.7）：上一个宿主留下的运行改成 INTERRUPTED（其中的进程已随它的 Job 句柄关闭而
    // 结束），删掉私有目录。持有 service.lock 的只有本进程，入口还没开放，不会有本宿主的运行。
    if let Err(code) = atm_jobs::vault::recover_runs(&svc) {
        atm_domain::diag::emit(&format!("atm-runtime: vault run recovery failed: {code}"));
    }
    let token = crate::rng::hex(32);
    let instance_id = crate::rng::hex(16);
    let lease_generation = next_lease_generation(&runtime_dir);

    // 开放入口之前问一次：宿主正在退出就不开（之后的每一步都对外可见）。
    if p.may_open.is_some_and(|may| !may()) {
        return Err("the host is exiting: the entries were not opened".into());
    }
    // 1. lease 记录：持有 `service.lock` 的就是本进程（单进程布局，没有 core 子进程）。
    write_json(
        &runtime_dir.join(LEASE),
        &json!({
            "pid": p.me.pid,
            "processIdentity": {"createdAtTicks": p.me.created_ticks.to_string()},
            "layout": "single",
            "nonce": instance_id,
            "generation": lease_generation,
        }),
    )?;
    (p.observe)(Event::Lease);

    // 2. HTTP。
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("atm-http")
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let surface = Surface::new(svc.clone());
    let (pid, version, generation) = (p.me.pid, p.version.to_string(), p.generation.to_string());
    // 不要令牌的 `/health` 只答 setup 交叉核对用的三项：pid、实例 id、lease 序号（peer W4 r1 P2-01）。
    // 版本与别的运行状态在要令牌的 `/api/v1/system/status`。
    let health = {
        let instance_id = instance_id.clone();
        move || {
            json!({
                "pid": pid,
                "instanceId": instance_id,
                "generation": lease_generation,
            })
        }
    };
    let status: atm_http::rest::RuntimeStatus = Arc::new(move || {
        json!({
            "version": version,
            "impl": "rust",
            "conversion": conversion_status(&generation),
        })
    });
    let token = Token::new(token.clone()).map(|t| (t, token))?;
    let (listener, port) = rt
        .block_on(async {
            let listener = bind().await?;
            let port = listener.local_addr()?.port();
            Ok::<_, std::io::Error>((listener, port))
        })
        .map_err(|e| format!("bind 127.0.0.1: {e}"))?;
    let state = AppState::new(
        &listener,
        token.0,
        Calls::new(8, Duration::from_secs(5)),
        health,
    )
    .map_err(|e| e.to_string())?;
    let router = app(
        state,
        routes(&PROFILES, surface.handler())
            .merge(surface.resolve_routes())
            .merge(surface.rest_routes(surface.handler(), status)),
    );
    let (shutdown, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = rt.spawn(serve(listener, router, async move {
        let _ = stopped.await;
    }));
    // 从这里起入口归 `entries` 管：后面任何一步出错（`?`）或 panic，丢弃它就撤下 HTTP 与 daemon.json。
    let mut entries = Entries {
        closed: false,
        rt,
        shutdown: Some(shutdown),
        server: Some(server),
        scheduler: None,
        notifier: None,
        maintenance: None,
        vault_cleanup: None,
        metrics: None,
        mobile: None,
        desk: None,
        reviews: None,
        runtime_dir,
        instance_id,
        lease_generation,
        port,
        token: token.1.clone(),
        svc,
    };
    (p.observe)(Event::Http);

    // 3. daemon.json：atm-mcp 桥从这里找到端口与令牌。
    write_json(
        &entries.runtime_dir.join(DESCRIPTOR),
        &json!({
            "endpoint": format!("http://127.0.0.1:{port}"),
            "token": token.1,
            "pid": p.me.pid,
            "instanceId": entries.instance_id,
            "version": p.version,
            "startedAt": atm_install_state::startup::iso_utc(p.me.started_at_ms),
            "layout": "single",
            "generation": lease_generation,
        }),
    )?;
    (p.observe)(Event::Descriptor);

    // 4. 见证（setup 拉起时）：SERVICE_HEALTHY 只认它与 lease、daemon.json、`/health` 的交叉核对。
    if let Some(h) = p.handoff {
        let dir = h
            .install_root
            .join(atm_install_state::STATE_DIR)
            .join("health");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        write_json(
            &dir.join(format!("service-{}.json", h.txn)),
            &json!({
                "txnId": h.txn,
                "version": p.version,
                "host": {"pid": p.me.pid, "startedAtMs": p.me.started_at_ms, "runId": entries.instance_id},
                "core": {"pid": p.me.pid, "startedAtMs": p.me.started_at_ms, "instanceId": entries.instance_id},
                "layout": "single",
                "generation": lease_generation,
            }),
        )?;
        (p.observe)(Event::Witness);
    }

    // 5. 调度器。
    entries.scheduler = Some(atm_jobs::Scheduler::start(
        entries.svc.clone(),
        p.sweep_every,
    ));
    (p.observe)(Event::Scheduler);
    // 6. 托盘与通知的观察器（W5f）：与调度器一起归入口管，撤下入口时先停。
    if let Some(sink) = &p.notify {
        entries.notifier = Some(atm_jobs::notify::Notifier::start(
            entries.svc.clone(),
            sink.clone(),
            NOTIFY_FALLBACK,
        ));
    }
    // 7. 维护（W5h）：开放后 2.5 s 第一轮，之后每小时。
    if p.maintenance {
        entries.maintenance = Some(atm_jobs::maintenance::Maintenance::start(
            entries.svc.clone(),
            atm_jobs::maintenance::FIRST_RUN,
            atm_jobs::maintenance::EVERY,
        ));
        // 密钥库的保留与清理（ADR-020 §7.4、规格 §6.13）：同一个开关，启动后一轮、之后每小时。
        entries.vault_cleanup = Some(atm_jobs::vault::VaultCleanup::start(
            entries.svc.clone(),
            atm_jobs::vault::FIRST_RUN,
            atm_jobs::vault::EVERY,
        ));
    }
    // 8. 工程指标采集（W5h2）：任务操作提交之后由服务把信号交过来。
    if p.metrics_capture {
        entries.metrics = Some(atm_jobs::metrics::MetricsCapture::start(
            entries.svc.clone(),
        ));
    }
    // 9. 手机同步与 Claude 派单（W7e）：后台起，慢了不耽误入口；起好之前界面拿到的是 503 STARTING。
    if let Some(m) = p.mobile {
        entries.mobile = Some(start_mobile(m, &entries.svc, p.layout, p.legacy, p.version));
        // 评审派单（ATM-T-1286）：默认关着，打开之后才会拉起评审方。
        if let Some(resolve) = &m.resolve_reviewer {
            let reviews = atm_dispatch::review_dispatch::ReviewDispatcher::new(
                atm_dispatch::review_dispatch::ReviewOptions {
                    service: entries.svc.clone(),
                    principal: atm_http::review_dispatch_agent(),
                    dir: p.layout.data().join("dispatch").join("reviews"),
                    resolve: resolve.clone(),
                    spawner: Arc::new(atm_dispatch::process::Native),
                    probe: Arc::new(atm_dispatch::process::Native),
                    base_env: m.base_env.clone(),
                    comspec: m.comspec.clone(),
                    now: Arc::new(atm_sync::time::now_ms),
                    log: m.log.clone(),
                    poll: atm_dispatch::review_dispatch::POLL,
                },
            );
            reviews.start();
            entries.reviews = Some(reviews);
        }
    }
    // 10. 多台电脑同步（ADR-019 WI-09 最小、ADR-021）：开着同步就起轮询，本机是局域网主机就先起中继；没开就只建出管理
    // 入口。
    if let Some(d) = p.desk {
        let features = entries.mobile.clone();
        entries.desk = Some(start_desk(d, &entries.svc, p.layout, p.version, features));
    }

    Ok(entries)
}

fn start_mobile(
    m: &Mobile,
    svc: &Arc<Service>,
    layout: &Layout,
    legacy: &Path,
    version: &str,
) -> Arc<atm_dispatch::mobile::Features> {
    use atm_dispatch::mobile::{self, MakeSync, SyncSettings};
    use atm_dispatch::process::Native;
    let features = mobile::Features::new(m.feature_wait);
    // 从 2.x 转换来的数据根：转换把 `sync\` 与非运行中会话的 `dispatch\logs\` 复制到了库旁边，当时运行中的会话写在旧根。
    let data = layout.data();
    let dispatch = atm_dispatch::Options {
        service: svc.clone(),
        logs: data.join("dispatch").join("logs"),
        legacy_logs: Some(legacy.join("dispatch").join("logs")),
        resolve_claude: m.resolve_claude.clone(),
        spawner: Arc::new(Native),
        probe: Arc::new(Native),
        runner: Arc::new(atm_dispatch::probe::ProcessRunner {
            comspec: m.comspec.clone(),
            probe: Arc::new(Native),
        }),
        base_env: m.base_env.clone(),
        comspec: m.comspec.clone(),
        now: Arc::new(atm_sync::time::now_ms),
        log: m.log.clone(),
        poll: m.track_every,
        auth_timeout: atm_dispatch::probe::AUTH_PROBE_TIMEOUT,
    };
    let (svc, version, transport, log, device_name) = (
        svc.clone(),
        version.to_string(),
        m.transport.clone(),
        m.log.clone(),
        m.device_name.clone(),
    );
    let make_sync: MakeSync = Box::new(move |port| {
        let connector =
            atm_sync::connector::Connector::new(atm_sync::connector::ConnectorOptions {
                service: svc,
                secrets: atm_sync::connector::default_secrets(&data),
                app_version: version,
                dispatch: port,
                transport,
                log: Some(log),
                now: None,
                device_name,
                timings: atm_sync::connector::Timings {
                    stop_timeout: mobile::SYNC_STOP_BUDGET,
                    ..Default::default()
                },
                sleep: None,
            })
            .map_err(|e| e.message)?;
        if let Err(e) = connector.start() {
            // 起到一半（例如已开始观察任务变化）也要停干净。
            connector.stop();
            return Err(format!("{e:?}"));
        }
        Ok(Arc::new(connector) as Arc<dyn SyncSettings>)
    });
    mobile::start(&features, dispatch, make_sync, m.log.clone());
    features
}

fn start_desk(
    d: &Desk,
    svc: &Arc<Service>,
    layout: &Layout,
    version: &str,
    mobile: Option<Arc<atm_dispatch::mobile::Features>>,
) -> Arc<atm_sync::desk_admin::DeskAdmin> {
    let desk = Arc::new(atm_sync::desk_admin::DeskAdmin::new(
        atm_sync::desk_admin::DeskAdminOptions {
            service: svc.clone(),
            secrets: atm_sync::connector::default_secrets(&layout.data()),
            transport: d.transport.clone(),
            app_version: version.to_string(),
            device_name: d.device_name.clone(),
            poll: None,
            listen: d.listen,
        },
    ));
    // 同步改了哪个项目，手机快照就重建哪个（远端事务不一定带事件，手机同步的观察线程看不到，评审 min-r1 R1-13）。
    if let Some(features) = mobile {
        desk.on_change(Arc::new(move |code: &str| {
            if let Some(sync) = features.sync_if_ready() {
                sync.mark_dirty(Some(code));
            }
        }));
    }
    if let Err(e) = desk.start() {
        d.log
            .warn("多台电脑同步没有起来", &json!({ "error": e.to_string() }));
    }
    desk
}

impl Entries {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn lease_generation(&self) -> u64 {
        self.lease_generation
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn service(&self) -> &Arc<Service> {
        &self.svc
    }

    /// 手机同步与派单的状态槽（起了这两个功能时）。
    pub fn mobile(&self) -> Option<Arc<atm_dispatch::mobile::Features>> {
        self.mobile.clone()
    }

    /// 多台电脑同步的管理入口（开启、加入、直连、退出、立即同步、状态；宿主给了它要的资源时）。
    pub fn desk(&self) -> Option<Arc<atm_sync::desk_admin::DeskAdmin>> {
        self.desk.clone()
    }

    /// 评审派单（起了时）：设置页读写它的配置。
    pub fn reviews(&self) -> Option<atm_dispatch::review_dispatch::ReviewDispatcher> {
        self.reviews.clone()
    }

    /// 入口所在的 tokio 运行时：同进程的界面派发（W5）在它上面跑，与 Agent 入口共用同一组工作线程。
    pub fn handle(&self) -> tokio::runtime::Handle {
        self.rt.handle().clone()
    }

    /// 撤下全部入口：停调度器（等当前一轮结束）→ 停 HTTP（等进行中的请求结束）→ 撤 daemon.json。
    /// lease 记录留着：进程还活着、还持有准入，setup 要能找到它。
    pub fn withdraw(mut self, observe: &(dyn Fn(Event) + Send + Sync)) {
        self.close();
        observe(Event::Withdrawn);
    }

    fn close(&mut self) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        // 评审派单先停：正在跑的评审结束进程树并记下中断（写记录要在关库之前）。
        if let Some(r) = self.reviews.take() {
            r.close();
        }
        // 手机同步先停（写离线状态要在关库之前），派单器随后关。
        if let Some(f) = self.mobile.take() {
            f.close();
        }
        if let Some(d) = self.desk.take() {
            d.stop();
        }
        if let Some(m) = self.metrics.take() {
            m.stop();
        }
        if let Some(m) = self.maintenance.take() {
            m.stop();
        }
        if let Some(c) = self.vault_cleanup.take() {
            c.stop();
        }
        if let Some(n) = self.notifier.take() {
            n.stop();
        }
        if let Some(s) = self.scheduler.take() {
            s.stop();
        }
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(server) = self.server.take() {
            let _ = self
                .rt
                .block_on(async { tokio::time::timeout(Duration::from_secs(30), server).await });
        }
        let descriptor = self.runtime_dir.join(DESCRIPTOR);
        let ours = atm_install_state::read_json_limited::<Value>(&descriptor, 64 * 1024)
            .ok()
            .flatten()
            .and_then(|v| {
                v.get("instanceId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .is_some_and(|id| id == self.instance_id);
        if ours {
            let _ = std::fs::remove_file(&descriptor);
        }
    }
}

impl Drop for Entries {
    fn drop(&mut self) {
        self.close();
    }
}
