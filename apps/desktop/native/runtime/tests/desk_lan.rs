//! 局域网主机归入口管（ADR-021 §1）：没有手机同步与派单也能当主机；局域网端口上只有中继，Agent 的接口够不着，拿着
//! Agent 的令牌也一样；退出时端口还回去，再启动时在原来的端口上接着开。

mod support;

use std::sync::Arc;

use atm_domain::principal::{Principal, UiSurface};
use serde_json::json;
use support::*;

/// 用例只听自己的回环地址：别的用例与本机真的在用的 ATM 都碰不到。macOS 的回环口只有 127.0.0.1。
const IP: [u8; 4] = if cfg!(windows) {
    [127, 77, 21, 1]
} else {
    [127, 0, 0, 1]
};

fn user() -> Principal {
    Principal::trusted_ui(UiSurface::WebView {
        generation: 1,
        epoch: 1,
    })
}

#[test]
fn a_host_needs_no_phone_sync_and_only_serves_the_relay_on_its_port() {
    let d = dir("desk-lan");
    let events = Events::default();
    let start = || {
        let mut o = options(&d.join("N"), &d.join("L-missing"), &events);
        o.desk = Some(atm_runtime::entries::Desk {
            transport: Arc::new(atm_runtime::sync::transport::NoNetwork),
            log: Arc::new(atm_runtime::sync::host::NoLog),
            device_name: Some("Mac".into()),
            listen: Some(IP.into()),
        });
        atm_runtime::start(&o).unwrap()
    };
    let s = start();
    assert!(s.mobile().is_none());
    let desk = s.desk().expect("desk sync without phone sync");
    assert!(
        get_at(8790, "/", "").is_none(),
        "closed until the user asks"
    );
    let hosted = desk.host(&user(), None).unwrap();
    assert_eq!(hosted["port"], 8790);

    let (_, token) = s.agent_endpoint().unwrap();
    let bearer = format!("Authorization: Bearer {token}\r\nX-ATM-Schema: 11\r\n");
    assert_eq!(
        get_authorized(s.port(), "/api/v1/system/status", &token)
            .unwrap()
            .0,
        200,
        "the agent API answers on its own port"
    );
    for path in [
        "/health",
        "/mcp/core",
        "/api/v1/system/status",
        "/v1/apps/atm",
    ] {
        let (status, body) = get_at(8790, path, &bearer).unwrap();
        assert_eq!(status, 401, "{path}: {body}");
        assert!(!body.contains("instanceId"), "{body}");
    }
    if cfg!(windows) {
        assert!(
            get_at(s.port(), "/health", "").is_none(),
            "the agent API still listens on 127.0.0.1 only"
        );
    }

    drop(desk);
    s.stop(&|_| {});
    assert!(get_at(8790, "/", "").is_none(), "the port is given back");
    let s = start();
    assert_eq!(get_at(8790, "/", "").unwrap().0, 401, "open again");
    let desk = s.desk().unwrap();
    let status = desk.status(&user()).unwrap();
    assert_eq!(
        (&status["hosting"], &status["port"]),
        (&json!(true), &json!(8790))
    );
    assert_eq!(desk.host(&user(), None).unwrap(), hosted, "same code");
    desk.leave(&user()).unwrap();
    assert!(get_at(8790, "/", "").is_none());
}

/// 同 [`get`]，连的是局域网监听的那个地址；没人听是 `None`。
fn get_at(port: u16, path: &str, headers: &str) -> Option<(u16, String)> {
    use std::io::{Read, Write};
    let mut s =
        std::net::TcpStream::connect_timeout(&(IP, port).into(), std::time::Duration::from_secs(1))
            .ok()?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\n{headers}Connection: close\r\n\r\n");
    s.write_all(request.as_bytes()).ok()?;
    let mut text = String::new();
    let _ = s.read_to_string(&mut text);
    let status = text.split(' ').nth(1)?.parse().ok()?;
    let body = text.split_once("\r\n\r\n").map_or("", |t| t.1);
    Some((status, body.to_owned()))
}
