//! 事件循环：窗口与 WebView、界面桥、菜单、进程内的服务。
//!
//! 与 Windows 宿主（host/src/app.rs）同一套约定，少掉 Mac 上没有的部分（更新、手机同步、自动评审、自绘外框）。
//! 窗口第一次要用时才建；关窗只是藏起来，服务和菜单栏图标照常，再打开还是原来那一页。

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use atm_agents::env::{AgentEnv, SHIM};
use atm_agents::integrations::Agents;
use atm_install_state::startup::{iso_utc, now_ms};
use atm_runtime::{BootError, Me, Observation, Options, Serving, entries};
use atm_store::publication::{self, Writer};
use atm_store::recover::{self, Candidate};
use atm_ui_bridge::{Reply, Ui};
use atm_vault::clipboard::SystemClipboard;
use serde_json::{Value, json};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder};
use tray_icon::TrayIcon;
use tray_icon::menu::{Menu, MenuEvent};
use wry::{NewWindowResponse, PageLoadEvent, WebView, WebViewBuilder};

use crate::bridge::{self, Call, Local, Method};
use crate::instance::{self, Primary, Signal};
use crate::language::{self, Language};
use crate::lifecycle::{self as life, Event as Life};
use crate::paths::Layout;
use crate::start::{Args, VERSION};
use crate::status::{Phase, damaged_backups, damaged_retry, unavailable_in};
use crate::{agents, assets, i18n, login_item, mac, menu, notify, ui_api};

/// 页面迟迟不报到（加载失败）时，等这么久就照样把窗口显示出来：看得见、关得掉，好过点了没反应。
const READY_WAIT: Duration = Duration::from_secs(10);
/// 服务起不来时隔 2、4、8、16、16 秒再试，之后停下，等用户重开。
const BOOT_RETRIES: u32 = 5;
/// 退出时等一次还没做完的启动。launchd 在注销时最多给 20 秒。
const BOOT_WAIT: Duration = Duration::from_secs(15);
/// 退出全屏的动画。
const LEAVE_FULLSCREEN: Duration = Duration::from_millis(1200);
const MAX_QUEUED_CALLS: usize = 256;
/// 同时在途的界面请求，与 Windows 宿主相同。
const MAX_IN_FLIGHT: usize = 64;

#[derive(Debug)]
pub enum UserEvent {
    /// 启动线程做完了，结果在 [`Service::Booting`] 的通道里。
    Booted,
    RetryService,
    ShowWindow,
    HideWindow,
    Quit,
    ReadyTimeout,
    Menu(MenuEvent),
    /// 观察器要弹的通知、菜单栏图标旁的数字。
    Observed(Observation),
    /// 点了通知：把窗口叫出来，说的是某个任务就打开它。
    Clicked(Option<String>),
    Ipc {
        source: String,
        body: bridge::Message,
    },
    PageLoad {
        started: bool,
    },
    PageGone,
    DamagedBackups(Result<Vec<Candidate>, String>),
    /// Agent 接入的方法在工作线程上做完了。
    HostReply {
        epoch: u64,
        id: u64,
        result: Result<Value, agents::Failure>,
    },
    /// 一次界面请求分发完了；没能执行（服务正在撤下）是 `None`。
    UiReply {
        epoch: u64,
        id: u64,
        reply: Option<Reply>,
    },
}

type Target = EventLoopWindowTarget<UserEvent>;

struct QueuedCall {
    epoch: u64,
    id: u64,
    method: Method,
    args: bridge::Args,
}

enum Service {
    Booting(Receiver<Result<Serving, BootError>>),
    Retrying,
    Serving(Box<Serving>),
    /// 试过几次都起不来，等用户重开。
    Unavailable,
    /// 库读不出：不服务、不动文件，等用户退出后运行 `atm recover --offline`。
    Damaged {
        generation: String,
        reason: String,
    },
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    layout: Layout,
    _primary: Primary,
    language: Language,

    service: Service,
    boot_failures: u32,
    damaged_attempts: usize,
    damaged_backups: Option<Result<Vec<Candidate>, String>>,
    ui: Option<Arc<Ui>>,
    clipboard: Arc<SystemClipboard>,
    agents: Option<Arc<Agents>>,
    queued: Vec<QueuedCall>,
    in_flight: usize,

    window: Option<Window>,
    webview: Option<WebView>,
    /// 页面每加载一次加一：应答只交给发出请求的那一次加载。
    epoch: u64,
    ready: bool,
    show_pending: bool,
    /// 窗口出来以后要打开的地方。
    route: Option<String>,
    /// 这一次加载的页面已经从服务拿到过回答（只为日志）。
    talking: bool,

    menu: Option<Menu>,
    tray: Option<TrayIcon>,
    quitting: bool,
}

pub fn run(layout: Layout, args: Args, primary: Primary, language: Language) -> i32 {
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    mac::prepare(&mut event_loop, args.background);
    let proxy = event_loop.create_proxy();
    {
        let proxy = proxy.clone();
        instance::watch_signals(move |signal| {
            let _ = proxy.send_event(match signal {
                Signal::ShowWindow => UserEvent::ShowWindow,
                Signal::Quit => UserEvent::Quit,
            });
        });
    }
    {
        let proxy = proxy.clone();
        MenuEvent::set_event_handler(Some(move |event| {
            let _ = proxy.send_event(UserEvent::Menu(event));
        }));
    }
    let mut app = App {
        proxy,
        layout,
        _primary: primary,
        language,
        service: Service::Retrying,
        boot_failures: 0,
        damaged_attempts: 0,
        damaged_backups: None,
        ui: None,
        clipboard: Arc::default(),
        agents: None,
        queued: Vec::new(),
        in_flight: 0,
        window: None,
        webview: None,
        epoch: 0,
        ready: false,
        show_pending: false,
        route: None,
        talking: false,
        menu: None,
        tray: None,
        quitting: false,
    };
    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                app.on_init();
                if !args.background {
                    app.show(target);
                }
            }
            Event::UserEvent(event) => app.on_user_event(event, target),
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => app.close(target),
            // 点 Dock 图标、再次打开程序。
            Event::Reopen { .. } => app.show(target),
            // 注销、Dock 菜单里的退出：系统不经菜单直接结束事件循环。
            Event::LoopDestroyed => app.quit(),
            _ => {}
        }
        if app.quitting {
            *control_flow = ControlFlow::ExitWithCode(0);
        }
    })
}

fn after(delay: Duration, proxy: &EventLoopProxy<UserEvent>, event: UserEvent) {
    let proxy = proxy.clone();
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        let _ = proxy.send_event(event);
    });
}

fn record(event: Life, detail: &[(&str, Value)]) {
    if let Some(lifecycle) = life::global() {
        lifecycle.record(event, detail);
    }
}

/// 恢复页上给「终端」用的命令：单引号里除了单引号本身都是字面。
fn recover_command(cli: &std::path::Path) -> String {
    format!(
        "'{}' recover --offline",
        cli.display().to_string().replace('\'', r"'\''")
    )
}

/// 链接不在窗口里打开：只许停在入口页，网页交给浏览器。
fn navigate(url: String) -> bool {
    let entry = assets::navigation_allowed(&url);
    if !entry {
        mac::open_link(&url);
    }
    entry
}

/// 一个功能写进宿主日志的那一份，行首是它的名字。
struct HostLog(std::path::PathBuf, &'static str);

impl atm_sync::host::Log for HostLog {
    fn info(&self, m: &str, v: &Value) {
        crate::log(&self.0, &format!("{}: {m} {v}", self.1));
    }
    fn warn(&self, m: &str, v: &Value) {
        crate::log(&self.0, &format!("{} warn: {m} {v}", self.1));
    }
    fn error(&self, m: &str, v: &Value) {
        crate::log(&self.0, &format!("{} error: {m} {v}", self.1));
    }
}

/// 派出去的会话用的环境。登录项里的 PATH 只有系统目录，Claude 和它跑的命令就找不到用户自己装的 git、node；
/// 前面补上用户装程序的三处。
fn session_env(
    inherited: impl Iterator<Item = (OsString, OsString)>,
    home: &Path,
) -> Vec<(OsString, OsString)> {
    let (path, mut env): (Vec<_>, Vec<_>) = inherited.partition(|(name, _)| name == "PATH");
    let usual = path.into_iter().next().map_or_else(
        || OsString::from("/usr/bin:/bin:/usr/sbin:/sbin"),
        |(_, value)| value,
    );
    let mut dirs = vec![
        home.join(".local/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
    ];
    for dir in std::env::split_paths(&usual) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    env.push(("PATH".into(), std::env::join_paths(dirs).unwrap_or(usual)));
    env
}

impl App {
    fn log(&self, line: &str) {
        crate::log(&self.layout.v3_root, line);
    }

    fn on_init(&mut self) {
        mac::stay_responsive();
        match menu::main(VERSION) {
            Ok((main, window)) => {
                mac::install_menu(&main, &window);
                self.menu = Some(main);
            }
            Err(error) => self.log(&format!("menu unavailable: {error}")),
        }
        match menu::tray() {
            Ok(tray) => self.tray = Some(tray),
            Err(error) => self.log(&format!("menu bar icon unavailable: {error}")),
        }
        let proxy = self.proxy.clone();
        notify::receive_clicks(move |route| {
            let _ = proxy.send_event(UserEvent::Clicked(route));
        });
        self.start_service();
    }

    fn on_user_event(&mut self, event: UserEvent, target: &Target) {
        match event {
            UserEvent::Booted => self.on_booted(target),
            UserEvent::RetryService => self.start_service(),
            UserEvent::ShowWindow => self.show(target),
            UserEvent::HideWindow => self.hide(target),
            UserEvent::Quit => self.quit(),
            UserEvent::ReadyTimeout => {
                if self.show_pending && !self.ready {
                    self.log("the page did not report ready in time");
                    self.ready = true;
                    self.reveal(target);
                }
            }
            UserEvent::Menu(event) => match menu::action(event.id()) {
                Some(menu::Action::Open) => self.show(target),
                Some(menu::Action::Quit) => self.quit(),
                None => {}
            },
            UserEvent::Observed(Observation::Notice(notice)) => {
                notify::show(&self.layout.v3_root, &notice);
            }
            UserEvent::Observed(Observation::Tray(counts)) => {
                if let Some(tray) = &self.tray {
                    menu::set_waiting(tray, counts.waiting);
                }
            }
            UserEvent::Observed(Observation::Failed(error)) => {
                self.log(&format!("notify observer: {error}"));
            }
            UserEvent::Clicked(route) => {
                self.route = route;
                self.show(target);
            }
            UserEvent::Ipc { source, body } => self.on_ipc(&source, body.as_str(), target),
            UserEvent::PageLoad { started: true } => {
                self.epoch += 1;
                self.talking = false;
            }
            UserEvent::PageLoad { started: false } => {}
            UserEvent::PageGone => {
                self.log("the page process went away; loading it again");
                if let Some(webview) = &self.webview {
                    let _ = webview.reload();
                }
            }
            UserEvent::DamagedBackups(listed) => {
                self.damaged_backups = Some(listed);
                self.emit_data_source();
            }
            UserEvent::HostReply { epoch, id, result } => {
                self.in_flight = self.in_flight.saturating_sub(1);
                let answer = match result {
                    Ok(value) => bridge::ok(id, value),
                    Err((code, message, details)) => {
                        bridge::error_with(id, &code, &message, details)
                    }
                };
                self.answer(epoch, &answer);
            }
            UserEvent::UiReply { epoch, id, reply } => {
                self.in_flight = self.in_flight.saturating_sub(1);
                let answer = match reply {
                    Some(reply) => {
                        if !self.talking && epoch == self.epoch && reply.status == 200 {
                            self.talking = true;
                            self.log("the window is talking to the service");
                        }
                        bridge::ok(id, ui_api::response(&reply))
                    }
                    None => unavailable(id),
                };
                self.answer(epoch, &answer);
            }
        }
    }

    // ---------- 服务 ----------

    fn start_service(&mut self) {
        if !matches!(self.service, Service::Retrying) || self.quitting {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let options = self.options();
        let proxy = self.proxy.clone();
        self.service = Service::Booting(rx);
        std::thread::spawn(move || {
            let _ = tx.send(atm_runtime::start(&options));
            let _ = proxy.send_event(UserEvent::Booted);
        });
    }

    /// 派单不带手机同步；多台电脑同步只当主机，不连别处的中继（ADR-021）。
    fn options(&self) -> Options {
        let root = self.layout.v3_root.clone();
        let (events, diagnostics) = (root.clone(), root.clone());
        atm_domain::diag::set_sink(Box::new(move |line| crate::log(&diagnostics, line)));
        let proxy = self.proxy.clone();
        Options {
            n: root.clone(),
            version: VERSION.to_owned(),
            handoff: None,
            sweep_every: Duration::from_secs(60),
            observe: Arc::new(move |event| crate::log(&events, &format!("runtime: {event:?}"))),
            notify: Some(Arc::new(move |observation| {
                let _ = proxy.send_event(UserEvent::Observed(observation));
            })),
            maintenance: true,
            metrics_capture: true,
            mobile: Some(self.dispatch()),
            desk: Some(entries::Desk {
                transport: atm_sync::transport::native("AyanamiTaskManager"),
                log: Arc::new(HostLog(root, "sync")),
                device_name: mac::computer_name(),
                listen: None,
            }),
            may_open: None,
        }
    }

    /// 把任务交给 Claude。找 Claude Code 与「Agent 接入」同一份规则，每次都重新找：装好之后不用重启 ATM。
    fn dispatch(&self) -> entries::Mobile {
        let env = AgentEnv::from_process(&self.layout.docs_root, &self.layout.beside(SHIM));
        let home = std::env::home_dir().unwrap_or_default();
        entries::Mobile {
            resolve_claude: Arc::new(move || env.find_claude_cli()),
            resolve_reviewer: None,
            transport: None,
            log: Arc::new(HostLog(self.layout.v3_root.clone(), "dispatch")),
            base_env: session_env(std::env::vars_os(), &home),
            comspec: None,
            device_name: None,
            feature_wait: atm_runtime::dispatch::mobile::FEATURE_WAIT,
            track_every: atm_runtime::dispatch::dispatcher::TRACK_INTERVAL,
        }
    }

    fn on_booted(&mut self, target: &Target) {
        let Service::Booting(done) = &self.service else {
            return;
        };
        let Ok(result) = done.try_recv() else { return };
        match result {
            Ok(serving) => {
                self.log(&format!("service serving on 127.0.0.1:{}", serving.port()));
                record(Life::Ready, &[("instanceId", json!(serving.instance_id()))]);
                (self.boot_failures, self.damaged_attempts) = (0, 0);
                if let Some((svc, _)) = serving.service() {
                    let agents = agents::build(&self.layout, svc);
                    let (job, layout) = (agents.clone(), self.layout.clone());
                    std::thread::spawn(move || {
                        for line in agents::startup(&job, &layout) {
                            crate::log(&layout.v3_root, &line);
                        }
                    });
                    self.agents = Some(agents);
                }
                self.service = Service::Serving(Box::new(serving));
                let before = self.language.notice;
                language::settle(&self.layout.v3_root, &mut self.language);
                if self.language.notice != before {
                    self.emit("language", self.language.state());
                }
            }
            Err(BootError::Damaged { generation, reason }) => {
                self.log(&format!(
                    "DATABASE_DAMAGED: generation {generation}: {reason}"
                ));
                if let Some(wait) = damaged_retry(&mut self.damaged_attempts) {
                    self.service = Service::Retrying;
                    after(wait, &self.proxy, UserEvent::RetryService);
                    return;
                }
                self.enter_damaged(&generation, &reason);
                self.service = Service::Damaged { generation, reason };
                // 只有用户能处理：把窗口打开。
                self.show(target);
            }
            Err(error) => {
                self.log(&format!("service start failed: {error}"));
                record(
                    Life::BootstrapFailed,
                    &life::error_detail("BootError", &error.to_string()),
                );
                self.boot_failures += 1;
                if self.boot_failures <= BOOT_RETRIES {
                    self.service = Service::Retrying;
                    let wait = Duration::from_secs(1 << self.boot_failures.min(4));
                    after(wait, &self.proxy, UserEvent::RetryService);
                    return;
                }
                self.service = Service::Unavailable;
            }
        }
        for call in std::mem::take(&mut self.queued) {
            if call.epoch == self.epoch {
                self.on_core(call.id, &call.method, call.args);
            }
        }
        self.emit_data_source();
    }

    /// 桥和 CLI 据此告诉 Agent 要用户处理，不一直等；恢复页要的备份在工作线程上核对。
    fn enter_damaged(&mut self, generation: &str, reason: &str) {
        let layout = publication::Layout::new(&self.layout.v3_root);
        let me = Me::current();
        let writer = Writer {
            pid: me.pid,
            started_at_ms: me.started_at_ms,
        };
        let at = iso_utc(now_ms());
        if let Err(error) =
            publication::enter_damaged(&layout, generation, reason, &at, Some(writer))
        {
            self.log(&format!("damaged state: {error}"));
        }
        self.damaged_backups = None;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let listed = recover::candidates(&layout).map_err(|error| error.to_string());
            let _ = proxy.send_event(UserEvent::DamagedBackups(listed));
        });
    }

    fn phase(&self) -> Phase {
        match &self.service {
            Service::Booting(_) | Service::Retrying => Phase::Starting,
            Service::Unavailable => Phase::Unavailable,
            Service::Damaged { .. } => Phase::Damaged,
            Service::Serving(serving) => Phase::Serving {
                open: serving.service().is_some(),
            },
        }
    }

    fn data_source(&self) -> Value {
        let state = match &self.service {
            Service::Booting(_) | Service::Retrying => "STARTING",
            Service::Serving(_) => "SERVING",
            Service::Unavailable => "UNAVAILABLE",
            Service::Damaged { generation, reason } => {
                let (backups, backups_error) = damaged_backups(self.damaged_backups.as_ref());
                return json!({
                    "state": "DAMAGED",
                    "generation": generation,
                    "reason": reason,
                    "command": recover_command(&self.layout.beside("atm")),
                    "dataDir": self.layout.v3_root.display().to_string(),
                    "backups": backups,
                    "backupsError": backups_error,
                });
            }
        };
        json!({ "state": state })
    }

    fn emit_data_source(&self) {
        self.emit("dataSource", self.data_source());
    }

    // ---------- 界面桥 ----------

    fn deliver(&self, answer: &Value) {
        if let Some(webview) = &self.webview {
            let _ = webview.evaluate_script(&bridge::resolve_script(answer));
        }
    }

    /// 页面重新加载过，旧请求的回答就没有人等了。
    fn answer(&self, epoch: u64, answer: &Value) {
        if epoch == self.epoch {
            self.deliver(answer);
        }
    }

    fn emit(&self, name: &str, value: Value) {
        if let Some(webview) = &self.webview {
            let _ = webview.evaluate_script(&bridge::emit_script(name, value));
        }
    }

    fn on_ipc(&mut self, source: &str, body: &str, target: &Target) {
        let Call { id, method, args } = match bridge::parse(source, body) {
            Ok(call) => call,
            Err(rejected) => {
                self.log(&format!("page message rejected: {rejected:?}"));
                return;
            }
        };
        match method {
            Method::Local(Local::NotifyRendererReady) => {
                self.ready = true;
                self.reveal(target);
            }
            Method::Local(local) => self.on_local(id, local, &args),
            core @ Method::Core(_) => self.on_core(id, &core, args),
        }
    }

    fn on_local(&mut self, id: u64, local: Local, args: &[Value]) {
        let root = &self.layout.v3_root;
        let exe = &self.layout.exe;
        let value = match local {
            Local::GetAutoLaunch => json!(login_item::enabled(exe)),
            Local::SetAutoLaunch => {
                if let Err(error) = login_item::set(exe, args[0] == json!(true)) {
                    self.log(&format!("login item not changed: {error}"));
                }
                json!(login_item::enabled(exe))
            }
            Local::CopyText => json!(mac::copy_text(args[0].as_str().unwrap_or_default())),
            Local::GetDataSource => self.data_source(),
            Local::GetLanguage => self.language.state(),
            Local::SetLanguage | Local::AckLanguageNotice => {
                let saved = match args.first().and_then(Value::as_str) {
                    Some(tag) => language::choose(
                        root,
                        &mut self.language,
                        atm_locale::Preference::parse(tag)
                            .unwrap_or(atm_locale::Preference::System),
                    ),
                    None => language::acknowledge(root, &mut self.language),
                };
                if let Err(error) = saved {
                    self.log(&format!("language not saved: {error}"));
                    self.deliver(&bridge::error(id, "LANGUAGE_SAVE_FAILED", &error));
                    return;
                }
                if let (Some(shown), Ok((wanted, _))) = (&self.menu, menu::main(VERSION)) {
                    menu::retitle(&shown.items(), &wanted.items());
                }
                if let (Some(tray), Ok(menu)) = (&self.tray, menu::tray_menu()) {
                    tray.set_menu(Some(Box::new(menu)));
                }
                self.language.state()
            }
            // 桥上没有放出来的（bridge.rs 的 ABSENT）：窗口外框归系统管。
            _ => Value::Null,
        };
        self.deliver(&bridge::ok(id, value));
    }

    /// 要服务的方法：还在启动就排队，停下了就说明原因。
    fn on_core(&mut self, id: u64, method: &Method, mut args: bridge::Args) {
        if let Some((code, message)) = unavailable_in(self.phase()) {
            self.deliver(&bridge::error(id, code, message));
            return;
        }
        if !matches!(self.service, Service::Serving(_)) {
            if self.queued.len() < MAX_QUEUED_CALLS {
                self.queued.push(QueuedCall {
                    epoch: self.epoch,
                    id,
                    method: method.clone(),
                    args,
                });
            } else {
                let busy = i18n::BRIDGE_SERVICE_NOT_READY.get();
                self.deliver(&bridge::error(id, "SERVICE_BUSY", busy));
            }
            return;
        }
        if self.in_flight >= MAX_IN_FLIGHT {
            let busy = i18n::BRIDGE_TOO_MANY_REQUESTS.get();
            self.deliver(&bridge::error(id, "SERVICE_BUSY", busy));
            return;
        }
        match method {
            Method::Core("runtimeRequest") => self.dispatch_ui(id, &mut args[0]),
            Method::Core(name) => self.dispatch_agents(id, name, args.take()),
            Method::Local(_) => {}
        }
    }

    fn dispatch_agents(&mut self, id: u64, name: &'static str, args: Vec<Value>) {
        let (Service::Serving(serving), Some(agents)) = (&self.service, self.agents.clone()) else {
            return self.deliver(&unavailable(id));
        };
        let endpoint = serving.agent_endpoint();
        let principal = atm_ui_bridge::webview(1, self.epoch);
        let (proxy, epoch) = (self.proxy.clone(), self.epoch);
        self.in_flight += 1;
        std::thread::spawn(move || {
            let result = agents::call(&agents, &principal, name, &args, endpoint);
            let _ = proxy.send_event(UserEvent::HostReply { epoch, id, result });
        });
    }

    fn dispatch_ui(&mut self, id: u64, input: &mut Value) {
        let Service::Serving(serving) = &self.service else {
            return;
        };
        let Some((svc, handle)) = serving.service() else {
            return self.deliver(&unavailable(id));
        };
        let call = match ui_api::parse(input) {
            Ok(call) => call,
            Err(code) => {
                let bad = i18n::BRIDGE_BAD_REQUEST.get();
                return self.deliver(&bridge::error(id, code, bad));
            }
        };
        let (conversion, desk, mobile) = (serving.conversion(), serving.desk(), serving.mobile());
        let clipboard = self.clipboard.clone();
        let ui = self
            .ui
            .get_or_insert_with(|| {
                let status: atm_ui_bridge::RuntimeStatus =
                    Arc::new(move || json!({ "version": VERSION, "conversion": conversion }));
                let ui = Ui::new(svc, status, iso_utc(Me::current().started_at_ms))
                    .with_clipboard(clipboard);
                let ui = match mobile {
                    Some(mobile) => ui.with_mobile(mobile),
                    None => ui,
                };
                Arc::new(match desk {
                    Some(desk) => ui.with_desk(desk),
                    None => ui,
                })
            })
            .clone();
        let principal = atm_ui_bridge::webview(1, self.epoch);
        let pending = PendingReply {
            proxy: self.proxy.clone(),
            epoch: self.epoch,
            id,
            reply: None,
        };
        self.in_flight += 1;
        drop(handle.spawn_blocking(move || {
            pending.answer(ui.dispatch(
                &principal,
                atm_ui_bridge::Request {
                    method: &call.method,
                    target: &call.target,
                    body: call.body.as_deref().map(Vec::as_slice),
                },
            ));
        }));
    }

    // ---------- 窗口 ----------

    /// 打开窗口并放到最前。第一次要等页面画好，不给用户看一个空白框。
    fn show(&mut self, target: &Target) {
        self.show_pending = true;
        if self.window.is_none() {
            self.open(target);
        }
        self.reveal(target);
    }

    fn reveal(&mut self, target: &Target) {
        let Some(window) = &self.window else { return };
        if !(self.show_pending && self.ready) {
            return;
        }
        self.show_pending = false;
        mac::show_in_dock(target, true);
        window.set_visible(true);
        window.set_minimized(false);
        window.set_focus();
        self.log("window shown");
        record(Life::WindowShown, &[]);
        if let Some(route) = self.route.take() {
            self.emit("navigate", json!(route));
        }
        // 趁用户就在跟前时问，不等 Agent 半夜停下来才问。
        notify::ask();
    }

    fn close(&mut self, target: &Target) {
        // 全屏时直接藏起来会留下一整块黑屏：先退出全屏，动画完了再藏。
        if let Some(window) = &self.window
            && window.fullscreen().is_some()
        {
            window.set_fullscreen(None);
            after(LEAVE_FULLSCREEN, &self.proxy, UserEvent::HideWindow);
            return;
        }
        self.hide(target);
    }

    fn hide(&mut self, target: &Target) {
        if let Some(window) = &self.window {
            window.set_visible(false);
            mac::show_in_dock(target, false);
            self.log("window hidden");
            record(Life::WindowClosed, &[]);
        }
    }

    fn open(&mut self, target: &Target) {
        let window = match WindowBuilder::new()
            .with_title("AyanamiTaskManager")
            .with_visible(false)
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_min_inner_size(LogicalSize::new(1000.0, 640.0))
            .build(target)
        {
            Ok(window) => window,
            Err(error) => return self.log(&format!("window creation failed: {error}")),
        };
        let renderer = self.layout.renderer();
        let (ipc, load, gone) = (self.proxy.clone(), self.proxy.clone(), self.proxy.clone());
        let builder = WebViewBuilder::new()
            .with_initialization_script(bridge::init_script(&self.language.state()))
            .with_custom_protocol("atm".into(), move |_, request| {
                assets::serve(&renderer, &request)
            })
            .with_ipc_handler(move |request| {
                let (source, body) = bridge::Message::from_request(request);
                let _ = ipc.send_event(UserEvent::Ipc { source, body });
            })
            .with_navigation_handler(navigate)
            .with_new_window_req_handler(|url, _| {
                mac::open_link(&url);
                NewWindowResponse::Deny
            })
            .with_on_page_load_handler(move |event, _| {
                let _ = load.send_event(UserEvent::PageLoad {
                    started: matches!(event, PageLoadEvent::Started),
                });
            })
            .with_url(assets::ENTRY_URL);
        let builder = mac::on_page_gone(builder, move || {
            let _ = gone.send_event(UserEvent::PageGone);
        });
        match builder.build(&window) {
            Ok(webview) => self.webview = Some(webview),
            Err(error) => self.log(&format!("webview creation failed: {error}")),
        }
        self.window = Some(window);
        after(READY_WAIT, &self.proxy, UserEvent::ReadyTimeout);
    }

    // ---------- 退出 ----------

    /// 先收窗口与图标，再按顺序停服务：撤下 daemon.json，最后放开数据根。
    fn quit(&mut self) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        record(Life::ShutdownBegin, &[]);
        if let Some(window) = &self.window {
            window.set_visible(false);
        }
        self.tray = None;
        let serving = match std::mem::replace(&mut self.service, Service::Unavailable) {
            Service::Serving(serving) => Some(*serving),
            // 正在启动：等它做完再撤，否则进程没了 daemon.json 还在。
            Service::Booting(done) => done.recv_timeout(BOOT_WAIT).ok().and_then(Result::ok),
            _ => None,
        };
        if let Some(serving) = serving {
            let root = self.layout.v3_root.clone();
            serving.stop(&move |event| crate::log(&root, &format!("runtime: {event:?}")));
        }
        // 服务停了，不会再有新的复制。
        self.clipboard.clear_now();
        record(Life::ShutdownComplete, &[]);
        if let Some(lifecycle) = life::global() {
            lifecycle.finish(0, true);
        }
        self.log("host quit");
    }
}

fn unavailable(id: u64) -> Value {
    bridge::error(
        id,
        "SERVICE_UNAVAILABLE",
        i18n::BRIDGE_SERVICE_UNAVAILABLE.get(),
    )
}

/// 一次分发的回执：丢弃时交回结果。服务撤下时任务不会执行，页面照样得到回答，名额也放得掉。
struct PendingReply {
    proxy: EventLoopProxy<UserEvent>,
    epoch: u64,
    id: u64,
    reply: Option<Reply>,
}

impl PendingReply {
    fn answer(mut self, reply: Reply) {
        self.reply = Some(reply);
    }
}

impl Drop for PendingReply {
    fn drop(&mut self) {
        let _ = self.proxy.send_event(UserEvent::UiReply {
            epoch: self.epoch,
            id: self.id,
            reply: self.reply.take(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 恢复页的命令原样贴进「终端」就能跑，路径里有单引号、空格也一样。
    #[test]
    fn a_dispatched_session_finds_what_the_user_installed() {
        let env = |pairs: &[(&str, &str)]| {
            let given = pairs.iter().map(|(k, v)| ((*k).into(), (*v).into()));
            let out = super::session_env(given, std::path::Path::new("/Users/a"));
            let text = |v: &std::ffi::OsString| v.to_str().unwrap().to_owned();
            out.iter()
                .map(|(k, v)| (text(k), text(v)))
                .collect::<Vec<_>>()
        };
        let usual =
            "/Users/a/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
        // 登录项给的环境；已经有的目录不写第二遍；别的变量原样。
        assert_eq!(
            env(&[
                ("PATH", "/usr/bin:/bin:/usr/sbin:/sbin"),
                ("LANG", "zh_CN.UTF-8")
            ]),
            [
                ("LANG".to_owned(), "zh_CN.UTF-8".to_owned()),
                ("PATH".to_owned(), usual.to_owned())
            ]
        );
        assert_eq!(
            env(&[("PATH", usual)]),
            [("PATH".to_owned(), usual.to_owned())]
        );
        assert_eq!(env(&[]), [("PATH".to_owned(), usual.to_owned())]);
    }

    #[test]
    fn the_recovery_command_is_one_call_in_a_shell() {
        let cli = std::path::Path::new("/Users/Ann O'Neil/My $Apps/atm");
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("printf '%s|' {}", recover_command(cli)))
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "/Users/Ann O'Neil/My $Apps/atm|recover|--offline|"
        );
    }
}
