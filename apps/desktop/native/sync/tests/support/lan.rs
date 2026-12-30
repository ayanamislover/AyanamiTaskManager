//! 局域网直连用例的夹具：主机（「Mac」）与连过去的一台（「PC」），同一个进程里两个隔离的服务，中间是真的 HTTP
//! （WinHTTP → 主机的监听器；macOS 上没有 WinHTTP，换成够用的一份 [`Plain`]，当主机的一侧照样走一遍）。默认只听
//! 回环：听全部网卡会让 Windows 防火墙对每个新编出来的测试程序弹一次窗。

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atm_sync::desk_admin::{DeskAdmin, DeskAdminOptions};
use atm_sync::errors::Failure;
use atm_sync::secrets::{Dpapi, DpapiSecretStore};
use atm_sync::transport::{Cancel, HttpRequest, HttpResponse, NetFailure, Transport};
use serde_json::Value;

use super::world::{World, user, wait_for};

/// 每个库一个自己的回环地址（127.0.0.0/8 里都行）：用例并行跑，谁的端口也不会被别的用例占去。
#[cfg(windows)]
pub fn ip_of(w: &World) -> IpAddr {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    w.dir.hash(&mut h);
    let b = h.finish().to_le_bytes();
    IpAddr::from([127, b[0].max(1), b[1], b[2].clamp(1, 254)])
}

/// macOS 的回环口只有 127.0.0.1：用到它的用例一个个来，占到自己的线程结束。
#[cfg(not(windows))]
pub fn ip_of(_: &World) -> IpAddr {
    use std::cell::RefCell;
    use std::sync::MutexGuard;
    static PORT: Mutex<()> = Mutex::new(());
    thread_local! {
        static TURN: RefCell<Option<MutexGuard<'static, ()>>> = const { RefCell::new(None) };
    }
    TURN.with_borrow_mut(|t| {
        t.get_or_insert_with(|| PORT.lock().unwrap_or_else(|e| e.into_inner()));
    });
    std::net::Ipv4Addr::LOCALHOST.into()
}

#[cfg(windows)]
fn http() -> Arc<dyn Transport> {
    Arc::new(atm_sync::winhttp::WinHttp::new("atm-test"))
}

#[cfg(not(windows))]
fn http() -> Arc<dyn Transport> {
    Arc::new(Plain)
}

/// 明文 HTTP/1.1，一个请求一条连接，应答读到对方关上为止。
#[cfg(not(windows))]
struct Plain;

#[cfg(not(windows))]
impl Plain {
    fn exchange(r: &HttpRequest) -> std::io::Result<HttpResponse> {
        use std::io::{Error, ErrorKind, Read, Write};
        let bad = || Error::from(ErrorKind::InvalidData);
        let url = url::Url::parse(&r.url).map_err(|_| bad())?;
        let mut s = std::net::TcpStream::connect(&*url.socket_addrs(|| Some(80))?)?;
        s.set_read_timeout(Some(r.timeout))?;
        let body = r.body.as_deref().unwrap_or_default();
        let mut head = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n",
            r.method,
            &url[url::Position::BeforePath..],
            &url[url::Position::BeforeHost..url::Position::AfterPort],
            body.len()
        );
        for (name, value) in &r.headers {
            head += &format!("{name}: {value}\r\n");
        }
        s.write_all((head + "\r\n").as_bytes())?;
        s.write_all(body)?;
        let mut reply = Vec::new();
        s.read_to_end(&mut reply)?;
        let end = reply.windows(4).position(|w| w == b"\r\n\r\n");
        let body = reply.split_off(end.ok_or_else(bad)? + 4);
        let status = String::from_utf8_lossy(&reply)
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok());
        Ok(HttpResponse {
            status: status.ok_or_else(bad)?,
            headers: Vec::new(),
            body,
        })
    }
}

#[cfg(not(windows))]
impl Transport for Plain {
    fn send(&self, r: &HttpRequest, cancel: &[&Cancel]) -> Result<HttpResponse, NetFailure> {
        let r = r.clone();
        atm_sync::transport::run_cancellable(cancel, Some(r.timeout), move || {
            Plain::exchange(&r).map_err(|_| NetFailure::Failed { code: None })
        })
    }
}

/// 轮询间隔给长了：只在用例自己点「立即同步」时才有一轮，结果确定。
pub const MANUAL: Duration = Duration::from_secs(600);
pub const QUICK: Duration = Duration::from_millis(20);

/// 真的 HTTP，记下发出的请求；可以拔网线，也可以让下一次写名册「写成了、应答丢了」。
#[derive(Clone)]
pub struct Wire {
    inner: Arc<dyn Transport>,
    pub sent: Arc<Mutex<Vec<(String, String)>>>,
    pub unplugged: Arc<AtomicBool>,
    pub lose_roster_reply: Arc<AtomicBool>,
}

impl Wire {
    pub fn new() -> Wire {
        Wire {
            inner: http(),
            sent: Arc::default(),
            unplugged: Arc::default(),
            lose_roster_reply: Arc::default(),
        }
    }

    pub fn count(&self) -> usize {
        self.sent.lock().unwrap().len()
    }

    /// 第 `from` 个请求之后发出的（方法, 地址）。
    pub fn since(&self, from: usize) -> Vec<(String, String)> {
        self.sent.lock().unwrap()[from..].to_vec()
    }
}

impl Transport for Wire {
    fn send(&self, r: &HttpRequest, cancel: &[&Cancel]) -> Result<HttpResponse, NetFailure> {
        if self.unplugged.load(Ordering::SeqCst) {
            return Err(NetFailure::Failed { code: None });
        }
        self.sent
            .lock()
            .unwrap()
            .push((r.method.to_owned(), r.url.clone()));
        let reply = self.inner.send(r, cancel);
        if r.method == "PUT"
            && r.url.contains("roster")
            && self.lose_roster_reply.swap(false, Ordering::SeqCst)
        {
            assert!(
                reply.is_ok_and(|r| r.status < 300),
                "the write went through"
            );
            return Err(NetFailure::Timeout);
        }
        reply
    }
}

pub fn desk_with(
    w: &World,
    name: &str,
    transport: Arc<dyn Transport>,
    poll: Duration,
    listen: Option<IpAddr>,
) -> DeskAdmin {
    DeskAdmin::new(DeskAdminOptions {
        service: w.service.clone(),
        secrets: DpapiSecretStore::open(&w.dir.join("sync"), Some(Dpapi)),
        transport,
        app_version: "3.0.0-test".into(),
        device_name: Some(name.into()),
        poll: Some(poll),
        listen,
    })
}

pub fn desk(w: &World, name: &str, wire: &Wire) -> DeskAdmin {
    desk_with(w, name, Arc::new(wire.clone()), MANUAL, Some(ip_of(w)))
}

/// `w` 上的 `host` 开始托管，返回 `(码, 连它的地址)`。端口一定是默认的那个，所以地址不用带端口。
pub fn open(w: &World, host: &DeskAdmin) -> (String, String) {
    let v = host.host(&user(), None).unwrap();
    assert_eq!(v["port"], 8790, "{v}");
    (v["code"].as_str().unwrap().to_owned(), ip_of(w).to_string())
}

/// 等主机自动加入，再同步一轮：它一看到名册就加入，那时另一台可能还没发布完。
pub fn wait_joined(host: &DeskAdmin) {
    wait_for(
        || {
            let s = host.status(&user()).unwrap();
            s["enabled"] == true && s["last"]["ok"] == true
        },
        "主机自动加入、同步完一轮",
    );
    host.sync_now(&user()).unwrap();
}

/// 托管、连上、等主机加入。返回 `(码, 地址, 连接的结果)`。
pub fn pair(w: &World, host: &DeskAdmin, other: &DeskAdmin) -> (String, String, Value) {
    let (code, address) = open(w, host);
    let joined = other.connect(&user(), &address, &code, None).unwrap();
    wait_joined(host);
    (code, address, joined)
}

pub fn code_of<T: std::fmt::Debug>(r: Result<T, Failure>) -> String {
    atm_sync::desk_admin::public_error(&r.unwrap_err()).1
}

/// 项目 `code` 里的 `(编号, 标题)`，按标题排。
pub fn tasks(w: &World, code: &str) -> Vec<(String, String)> {
    if w.service.ui_project(&user(), code).is_err() {
        return Vec::new();
    }
    let mut out: Vec<(String, String)> = w
        .task_keys(code)
        .into_iter()
        .map(|k| {
            let title = w.task(code, &k)["title"].as_str().unwrap().to_owned();
            (k, title)
        })
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

pub fn titles(w: &World, code: &str) -> Vec<String> {
    tasks(w, code).into_iter().map(|t| t.1).collect()
}

pub fn scalar(w: &World, sql: &str) -> i64 {
    w.service
        .store()
        .read(|tx| tx.query_row(sql, [], |r| r.get::<_, i64>(0)))
        .unwrap()
}
