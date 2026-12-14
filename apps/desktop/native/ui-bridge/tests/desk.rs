//! 设置页「多台电脑」的界面路由（#116–122，ADR-019 WI-11 最小）：
//!
//! - 宿主没有起这个功能：七条都 404 `DESK_UNAVAILABLE`（子码 `NOT_ENABLED`），界面安静地说不可用；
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

/// 这些用例都不该碰网络：一碰就是连不上。
struct NoNetwork;

impl Transport for NoNetwork {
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
        transport: Arc::new(NoNetwork),
        app_version: "3.0.0-test".into(),
        device_name: Some("书房电脑".into()),
        poll: Some(Duration::from_secs(600)),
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

const ROUTES: [(&str, &str); 7] = [
    ("GET", "/api/v1/desk/status"),
    ("POST", "/api/v1/desk/enable"),
    ("POST", "/api/v1/desk/join"),
    ("POST", "/api/v1/desk/leave"),
    ("POST", "/api/v1/desk/sync"),
    ("POST", "/api/v1/desk/pairing"),
    ("POST", "/api/v1/desk/resume"),
];

fn body_for(method: &str) -> Option<Value> {
    (method != "GET").then(|| json!({ "code": "atmd1:x" }))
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
