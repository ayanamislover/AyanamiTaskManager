//! macOS 上的用例连主机用的传输层：正式版在那里只当主机，没有连出去的实现。`e2e-adapter` 也用这一份。

use atm_sync::transport::{
    Cancel, HttpRequest, HttpResponse, NetFailure, Transport, run_cancellable,
};

/// 明文 HTTP/1.1，一个请求一条连接，应答读到对方关上为止。
pub struct Plain;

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

impl Transport for Plain {
    fn send(&self, r: &HttpRequest, cancel: &[&Cancel]) -> Result<HttpResponse, NetFailure> {
        let r = r.clone();
        run_cancellable(cancel, Some(r.timeout), move || {
            Plain::exchange(&r).map_err(|_| NetFailure::Failed { code: None })
        })
    }
}
