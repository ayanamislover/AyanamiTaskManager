//! 设置页「多台电脑」的界面路由（#116–122，ADR-019 WI-11 最小；#145–147 局域网直连，ADR-021）：
//!
//! - 宿主没有起这个功能：都是 404 `DESK_UNAVAILABLE`（子码 `NOT_ENABLED`），界面安静地说不可用；
//! - 起了：状态给界面要的字段；入口自己的错误回 `DESK_*` / 协议层的码（不是 500），文字是本地文案；
//! - 只有 User：Agent 主体在 ui-bridge 上一律 403，管理入口一次都没被调到（什么都没写）。

mod support;

use std::sync::Arc;
use std::time::Duration;

use atm_sync::desk_admin::{DeskAdmin, DeskAdminOptions};
use atm_sync::secrets::{Dpapi, DpapiSecretStore};
use atm_sync::transport::{Cancel, HttpRequest, HttpResponse, NetFailure, Transport};
use atm_ui_bridge::{Reply, Request, Ui};
use serde_json::{Value, json};
use support::*;

/// 网络不通：对方没开机。
struct Down;

impl Transport for Down {
    fn send(&self, _: &HttpRequest, _: &[&Cancel]) -> Result<HttpResponse, NetFailure> {
        Err(NetFailure::Failed { code: None })
    }
}

fn bridge(w: &World, desk: bool) -> Ui {
    let runtime: atm_ui_bridge::RuntimeStatus = Arc::new(|| json!({ "version": "3.0.0-test" }));
    let ui = Ui::new(w.svc.clone(), runtime, STARTED);
    if !desk {
        return ui;
    }
    ui.with_desk(Arc::new(DeskAdmin::new(DeskAdminOptions {
        service: w.svc.clone(),
        secrets: DpapiSecretStore::open(&w.dir.join("sync"), Some(Dpapi)),
        transport: Arc::new(Down),
        app_version: "3.0.0-test".into(),
        device_name: Some("书房电脑".into()),
        poll: Some(Duration::from_secs(600)),
        listen: Some(std::net::Ipv4Addr::LOCALHOST.into()),
    })))
}

fn call(
    ui: &Ui,
    p: &atm_domain::principal::Principal,
    method: &str,
    target: &str,
    body: Option<Value>,
) -> Reply {
    let bytes = body.map(|b| serde_json::to_vec(&b).unwrap());
    ui.dispatch(
        p,
        Request {
            method,
            target,
            body: bytes.as_deref(),
        },
    )
}

const ROUTES: [(&str, &str); 10] = [
    ("GET", "/api/v1/desk/status"),
    ("POST", "/api/v1/desk/enable"),
    ("POST", "/api/v1/desk/join"),
    ("POST", "/api/v1/desk/leave"),
    ("POST", "/api/v1/desk/sync"),
    ("POST", "/api/v1/desk/pairing"),
    ("POST", "/api/v1/desk/resume"),
    ("POST", "/api/v1/desk/host"),
    ("POST", "/api/v1/desk/connect"),
    ("POST", "/api/v1/desk/address"),
];

fn body_for(method: &str) -> Option<Value> {
    (method != "GET").then(|| json!({ "code": "atmd1:x", "address": "192.168.1.20" }))
}

#[test]
fn a_host_without_computer_sync_answers_404_desk_unavailable() {
    let w = world("desk-unavailable");
    let ui = bridge(&w, false);
    for (method, target) in ROUTES {
        let r = call(&ui, &user(), method, target, body_for(method));
        assert_eq!(r.status, 404, "{target}: {}", r.body);
        assert_eq!(r.body["error"]["code"], "DESK_UNAVAILABLE", "{target}");
        assert_eq!(r.body["error"]["reason"], "NOT_ENABLED", "{target}");
    }
}

#[test]
fn the_routes_reach_the_admin_and_answer_with_desk_codes() {
    let w = world("desk-routes");
    let ui = bridge(&w, true);
    let status = call(&ui, &user(), "GET", "/api/v1/desk/status", None);
    assert_eq!(status.status, 200, "{}", status.body);
    for (field, value) in [
        ("enabled", json!(false)),
        ("relayReady", json!(false)),
        ("name", json!("书房电脑")),
        ("paused", json!(false)),
        ("pendingUpload", json!(0)),
        ("staged", json!(0)),
        ("lastAt", Value::Null),
        ("link", Value::Null),
        ("hosting", json!(false)),
        ("addresses", json!([])),
        ("port", Value::Null),
        ("address", Value::Null),
        ("peers", json!([])),
    ] {
        assert_eq!(status.body[field], value, "{field}: {}", status.body);
    }
    let expect = |method: &str, target: &str, body: Option<Value>, code: &str, http: u16| {
        let r = call(&ui, &user(), method, target, body);
        assert_eq!(
            (r.status, r.body["error"]["code"].clone()),
            (http, json!(code)),
            "{target}: {}",
            r.body
        );
        let message = r.body["error"]["message"].as_str().unwrap();
        assert!(
            !message.is_empty() && !message.contains("atmd1:"),
            "{message}"
        );
    };
    expect(
        "POST",
        "/api/v1/desk/enable",
        Some(json!({})),
        "DESK_RELAY_MISSING",
        409,
    );
    expect(
        "POST",
        "/api/v1/desk/join",
        Some(json!({})),
        "INVALID_ARGUMENT",
        400,
    );
    expect(
        "POST",
        "/api/v1/desk/join",
        Some(json!({ "code": " atmd1:nonsense " })),
        "PAIRING_CODE_INVALID",
        400,
    );
    for target in [
        "/api/v1/desk/leave",
        "/api/v1/desk/sync",
        "/api/v1/desk/pairing",
    ] {
        expect("POST", target, Some(json!({})), "DESK_NOT_ENABLED", 409);
    }
    let resumed = call(&ui, &user(), "POST", "/api/v1/desk/resume", Some(json!({})));
    assert_eq!(resumed.status, 200, "{}", resumed.body);
    assert_eq!(resumed.body["republished"], 0);
}

/// 局域网直连：缺参数、码不对、地址不对、没连着时改地址，各回各的码；托管返回要抄的三样，停止托管就是退出。
#[test]
fn the_lan_routes_host_connect_and_stop() {
    let w = world("desk-lan-routes");
    let ui = bridge(&w, true);
    let post = |target: &str, body: Value| call(&ui, &user(), "POST", target, Some(body));
    let code_of = |r: &Reply| {
        (
            r.status,
            r.body["error"]["code"].as_str().unwrap_or("").to_owned(),
        )
    };
    let good = "01234-56789-ABCDE-FGH41";
    for (target, body, status, code) in [
        ("connect", json!({}), 400, "INVALID_ARGUMENT"),
        (
            "connect",
            json!({"address": "192.168.1.20", "code": "123"}),
            409,
            "DESK_CODE_INVALID",
        ),
        (
            "connect",
            json!({"address": "example.com", "code": good}),
            409,
            "DESK_ADDRESS_INVALID",
        ),
        (
            "connect",
            json!({"address": "192.168.1.20", "code": good}),
            409,
            "DESK_HOST_OFFLINE",
        ),
        ("address", json!({}), 400, "INVALID_ARGUMENT"),
        (
            "address",
            json!({"address": "192.168.1.20"}),
            409,
            "DESK_NOT_CONNECTED",
        ),
    ] {
        let r = post(&format!("/api/v1/desk/{target}"), body);
        assert_eq!(code_of(&r), (status, code.to_owned()), "{}", r.body);
    }
    let hosted = post("/api/v1/desk/host", json!({}));
    assert_eq!(hosted.status, 200, "{}", hosted.body);
    let code = hosted.body["code"].as_str().unwrap().to_owned();
    assert!(hosted.body["port"].is_u64() && hosted.body["addresses"].is_array());
    let status = call(&ui, &user(), "GET", "/api/v1/desk/status", None).body;
    assert_eq!(
        (&status["hosting"], &status["enabled"], &status["link"]),
        (&json!(true), &json!(false), &json!("lan"))
    );
    assert!(!status.to_string().contains(&code), "{status}");
    let left = post("/api/v1/desk/leave", json!({}));
    assert_eq!(left.body, json!({ "left": true }));
    let status = call(&ui, &user(), "GET", "/api/v1/desk/status", None).body;
    assert_eq!(status["hosting"], false);
}

#[test]
fn agents_are_refused_before_the_admin_is_reached() {
    let w = world("desk-agent");
    let ui = bridge(&w, true);
    for (method, target) in ROUTES {
        let r = call(&ui, &agent(), method, target, body_for(method));
        assert_eq!(r.status, 403, "{target}: {}", r.body);
        assert_eq!(
            r.body["error"]["code"], "USER_AUTHORIZATION_REQUIRED",
            "{target}"
        );
    }
    let spaces = w
        .svc
        .store()
        .read(|tx| {
            tx.query_row("SELECT count(*) FROM sync_space", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(spaces, 0);
}
