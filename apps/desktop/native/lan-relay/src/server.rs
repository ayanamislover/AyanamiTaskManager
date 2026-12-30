//! 中继的监听器：自己的端口、自己的 Router，只有中继这一个处理函数。

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use atm_sync_protocol::desk::lan::LAN_PORT;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::sync::oneshot;

use crate::{Head, MAX_BODY, Relay};

/// 停下时等在途请求做完的上限。
const DRAIN: Duration = Duration::from_secs(2);

/// 听 `on` 的 `port`。`on` 省略时是全部网卡：一个套接字同时收 IPv4 与 IPv6；没有 IPv6 的机器只听 IPv4。
pub fn bind(on: Option<IpAddr>, port: u16) -> io::Result<TcpListener> {
    if let Some(ip) = on {
        return listen(SocketAddr::from((ip, port)));
    }
    listen(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port))).or_else(|e| {
        if e.kind() == io::ErrorKind::AddrInUse || e.kind() == io::ErrorKind::PermissionDenied {
            return Err(e);
        }
        listen(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))
    })
}

fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
    let s = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if addr.is_ipv6() {
        s.set_only_v6(false)?;
    }
    // Unix 上重启后旧连接还在 TIME_WAIT 时照样能听；Windows 上这个选项的意思是抢别人的端口，不设。
    #[cfg(unix)]
    s.set_reuse_address(true)?;
    s.bind(&addr.into())?;
    s.listen(128)?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

/// 第一次开启时：默认端口被占用就往后找一个。
pub fn bind_free(on: Option<IpAddr>) -> io::Result<TcpListener> {
    let mut last = io::Error::from(io::ErrorKind::AddrInUse);
    for port in LAN_PORT..LAN_PORT + 20 {
        match bind(on, port) {
            Ok(l) => return Ok(l),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// 正在监听的中继。丢弃或 [`stop`](Self::stop) 时关掉。
pub struct Server {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// 在自己的线程上起服务：一个人、两台电脑，单线程足够，也不占用 Agent 入口的线程。
    pub fn start(relay: Arc<Relay>, listener: TcpListener) -> io::Result<Server> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (stop, stopped) = oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("atm-lan-relay".into())
            .spawn(move || {
                rt.block_on(serve(relay, listener, stopped));
                rt.shutdown_background();
            })?;
        Ok(Server {
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn serve(relay: Arc<Relay>, listener: TcpListener, stopped: oneshot::Receiver<()>) {
    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
        return;
    };
    let app = Router::new().fallback(answer).with_state(relay);
    let (tell, told) = oneshot::channel::<()>();
    let serving = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = told.await;
    });
    let late = async move {
        let _ = stopped.await;
        let _ = tell.send(());
        tokio::time::sleep(DRAIN).await;
    };
    tokio::select! {
        _ = serving => {}
        () = late => {}
    }
}

async fn answer(
    State(relay): State<Arc<Relay>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let headers: Vec<(&str, &str)> = parts
        .headers
        .iter()
        .map(|(n, v)| (n.as_str(), v.to_str().unwrap_or_default()))
        .collect();
    let head = Head {
        method: parts.method.as_str(),
        path: parts.uri.path(),
        query: parts.uri.query().unwrap_or_default(),
        headers: &headers,
        from: Some(from.ip()),
    };
    // 没有放行的，请求体一个字节都不读。
    if let Err(refused) = relay.admit(&head) {
        return reply(refused);
    }
    // 多读一个字节：超没超限由处理函数判断。
    let bytes = match to_bytes(body, MAX_BODY + 1).await {
        Ok(b) => b.to_vec(),
        Err(_) => vec![0; MAX_BODY + 1],
    };
    reply(relay.handle(&head, &bytes))
}

fn reply(r: crate::Response) -> Response {
    let status = StatusCode::from_u16(r.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    if r.body.is_empty() {
        return status.into_response();
    }
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        Body::from(r.body),
    )
        .into_response()
}
