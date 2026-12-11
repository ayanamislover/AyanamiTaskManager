//! 密钥库的界面路由（规格 §8.3；WI-02）与守卫⑤（允许字段，§6.14）。
//!
//! - 路由：状态、条目增删改、历史、已删除条目、历史恢复、使用记录、轮换 LK 经 ui-bridge 走通；响应形状按 §8.3。
//! - 守卫⑤：值、名字、备注、ID、游标、版本里放哨兵字符串，触发每个错误分支与每种回执，断言所有响应（以及
//!   使用记录、条目列表、历史）里都没有哨兵——值只出现在请求里。

mod support;

use atm_service::vault::Vault;
use atm_vault::keyfile::Sealer;
use serde_json::{Value, json};
use support::*;

struct Fake;

impl Sealer for Fake {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        let mut out = b"FAKE".to_vec();
        out.extend(data.iter().map(|b| b ^ 0x5a));
        Some(out)
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        Some(
            sealed
                .strip_prefix(b"FAKE")?
                .iter()
                .map(|b| b ^ 0x5a)
                .collect(),
        )
    }
}

fn vault_world(name: &str) -> World {
    world_with(name, |svc, dir| {
        svc.with_vault(Vault::open(&dir.join("data").join("vault"), Box::new(Fake)))
    })
}

const SENTINEL: &str = "SNTL9q7Zx";

/// 响应里出现了哨兵（原文或 hex）。
fn leaks(body: &Value) -> bool {
    let text = body.to_string();
    text.contains(SENTINEL) || text.contains(&atm_vault::codec::to_hex(SENTINEL.as_bytes()))
}

#[test]
fn the_vault_routes_work_end_to_end_through_the_bridge() {
    let w = vault_world("vault-routes");
    let status = w.get("/api/v1/vault/status");
    assert_eq!(status["states"], json!(["VAULT_OK"]), "{status}");
    assert_eq!(status["items"], 0);

    let made = w.ok(
        "POST",
        "/api/v1/vault/items",
        Some(json!({"name": "API_KEY", "kind": "env", "value": "first-value", "note": "n"})),
        201,
    );
    shape(&made, &["id", "version"]);
    let id = made["id"].as_str().unwrap().to_owned();
    let file = w.ok(
        "POST",
        "/api/v1/vault/items",
        Some(json!({"name": "cert.der", "kind": "file", "valueBase64": "AP8A_w"})),
        201,
    );
    let list = w.get("/api/v1/vault/items");
    assert_eq!(list.as_array().unwrap().len(), 2);
    let der = list
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == "cert.der")
        .unwrap();
    assert_eq!(
        (der["size"].clone(), der["binary"].clone()),
        (json!(4), json!(true))
    );
    shape(
        &list[0],
        &[
            "id",
            "name",
            "kind",
            "size",
            "binary",
            "state",
            "version",
            "updatedAt",
            "lastUsedAt",
        ],
    );

    let patched = w.ok(
        "PATCH",
        &format!("/api/v1/vault/items/{id}"),
        Some(json!({"version": made["version"], "value": "second-value"})),
        200,
    );
    shape(&patched, &["version"]);
    let history = w.get(&format!("/api/v1/vault/items/{id}/history"));
    assert_eq!(history[0]["reason"], "OVERWRITTEN");
    assert_eq!(history[0]["vrev"], Value::Null);
    let hid = history[0]["historyId"].as_str().unwrap().to_owned();

    // 当前有行：带 version 恢复，同一 ID 换值。
    let restored = w.ok(
        "POST",
        &format!("/api/v1/vault/items/{id}/history/{hid}/restore"),
        Some(json!({"version": patched["version"]})),
        200,
    );
    assert_eq!(restored["id"], id);
    let stale = w.call(
        "POST",
        &format!("/api/v1/vault/items/{id}/history/{hid}/restore"),
        Some(json!({"version": patched["version"]})),
    );
    error(&stale, 409, "VERSION_CONFLICT");

    // 删除，然后从「已删除的条目」恢复（当前没有行：absent）。
    let fid = file["id"].as_str().unwrap();
    let gone = w.call(
        "DELETE",
        &format!("/api/v1/vault/items/{fid}?version={}", file["version"]),
        None,
    );
    assert_eq!(gone.status, 200, "{}", gone.body);
    let deleted = w.get("/api/v1/vault/history?deleted=1");
    assert_eq!(deleted.as_array().unwrap().len(), 1);
    shape(
        &deleted[0],
        &["itemId", "name", "kind", "lastReason", "lastAt", "tomb"],
    );
    assert_eq!(
        (deleted[0]["lastReason"].clone(), deleted[0]["tomb"].clone()),
        (json!("DELETED"), json!(false))
    );
    let fh = w.get(&format!("/api/v1/vault/items/{fid}/history"))[0]["historyId"]
        .as_str()
        .unwrap()
        .to_owned();
    let back = w.ok(
        "POST",
        &format!("/api/v1/vault/items/{fid}/history/{fh}/restore"),
        Some(json!({"absent": true})),
        200,
    );
    assert_eq!(back["id"], fid);
    assert!(back["version"].as_i64().unwrap() > file["version"].as_i64().unwrap());
    assert_eq!(w.get("/api/v1/vault/history?deleted=1"), json!([]));
    let again = w.call(
        "POST",
        &format!("/api/v1/vault/items/{fid}/history/{fh}/restore"),
        Some(json!({"absent": true})),
    );
    error(&again, 409, "VERSION_CONFLICT");

    let rotated = w.ok("POST", "/api/v1/vault/lk/rotate", Some(json!({})), 200);
    assert_eq!(rotated["lkVer"], 2);
    let audit = w.get("/api/v1/vault/audit");
    let actions: Vec<&str> = audit["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "LK_ROTATE",
            "ITEM_CREATE",
            "ITEM_DELETE",
            "ITEM_UPDATE",
            "ITEM_UPDATE",
            "ITEM_CREATE",
            "ITEM_CREATE"
        ]
    );
    assert_eq!(audit["next"], Value::Null);
    let status = w.get("/api/v1/vault/status");
    assert_eq!(
        (status["items"].clone(), status["lkVer"].clone()),
        (json!(2), json!(2))
    );

    // Agent 在 ui-bridge 上一律 403（界面接口只给 User）。
    let r = w.call_as(&agent(), "GET", "/api/v1/vault/items", None);
    error(&r, 403, "USER_AUTHORIZATION_REQUIRED");
}

#[test]
fn guard_5_no_error_branch_or_receipt_carries_an_input_string() {
    let w = vault_world("vault-allowed-fields");
    let s = SENTINEL;
    let mut replies = Vec::new();
    let mut call = |method: &str, target: &str, body: Option<Value>| {
        let r = w.call(method, target, body);
        replies.push((format!("{method} {target}"), r.status, r.body.clone()));
        r
    };
    let made = call(
        "POST",
        "/api/v1/vault/items",
        Some(
            json!({"name": "TOKEN", "kind": "env", "value": format!("v-{s}"), "note": format!("note-{s}")}),
        ),
    );
    assert_eq!(made.status, 201, "{}", made.body);
    let id = made.body["id"].as_str().unwrap().to_owned();
    let version = made.body["version"].as_i64().unwrap();
    let big_note = format!("{s}{}", "x".repeat(atm_vault::limits::NOTE_MAX));
    let big_env = format!("{s}{}", "x".repeat(atm_vault::limits::ENV_MAX));
    let errors: Vec<(&str, String, Option<Value>, &str)> = vec![
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": format!("bad {s}"), "kind": "env", "value": s})),
            "INVALID_ARGUMENT",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": s, "value": s})),
            "INVALID_ARGUMENT",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": "env", "valueBase64": format!("!{s}")})),
            "INVALID_ARGUMENT",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": "env", "value": s, "valueBase64": s})),
            "INVALID_ARGUMENT",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": "env", "value": format!("{s}\u{0}")})),
            "VAULT_ITEM_TOO_LARGE",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": "env", "value": big_env})),
            "VAULT_ITEM_TOO_LARGE",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": "env", "value": s, "note": big_note})),
            "VAULT_ITEM_TOO_LARGE",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": "env", "value": s, "sync": true})),
            "INVALID_ARGUMENT",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "TOKEN", "kind": "env", "value": s})),
            "VAULT_NAME_TAKEN",
        ),
        (
            "PATCH",
            format!("/api/v1/vault/items/{id}"),
            Some(json!({"version": version + 99, "value": s, "note": s})),
            "VERSION_CONFLICT",
        ),
        (
            "PATCH",
            format!("/api/v1/vault/items/{id}"),
            Some(json!({"version": s, "value": s})),
            "INVALID_ARGUMENT",
        ),
        (
            "PATCH",
            format!("/api/v1/vault/items/{id}"),
            Some(json!({"version": version, "name": format!("{s} x")})),
            "INVALID_ARGUMENT",
        ),
        (
            "PATCH",
            format!("/api/v1/vault/items/{s}"),
            Some(json!({"version": version, "value": s})),
            "NOT_FOUND",
        ),
        (
            "DELETE",
            format!("/api/v1/vault/items/{s}?version=1"),
            None,
            "NOT_FOUND",
        ),
        (
            "DELETE",
            format!("/api/v1/vault/items/{id}?version={s}"),
            None,
            "INVALID_ARGUMENT",
        ),
        (
            "POST",
            format!("/api/v1/vault/items/{id}/history/{s}/restore"),
            Some(json!({"absent": true})),
            "NOT_FOUND",
        ),
        (
            "POST",
            format!("/api/v1/vault/items/{id}/history/{s}/restore"),
            Some(json!({"version": s})),
            "INVALID_ARGUMENT",
        ),
        (
            "GET",
            format!("/api/v1/vault/audit?cursor={s}"),
            None,
            "INVALID_CURSOR",
        ),
        (
            "GET",
            format!("/api/v1/vault/history?deleted={s}"),
            None,
            "INVALID_ARGUMENT",
        ),
    ];
    for (method, target, body, code) in errors {
        let r = call(method, &target, body);
        assert_eq!(
            r.body["error"]["code"], code,
            "{method} {target}: {}",
            r.body
        );
    }
    // 回执：改、历史、删、恢复、轮换、列表、状态、使用记录。
    let patched = call(
        "PATCH",
        &format!("/api/v1/vault/items/{id}"),
        Some(json!({"version": version, "value": format!("w-{s}")})),
    );
    let hid = call("GET", &format!("/api/v1/vault/items/{id}/history"), None).body[0]["historyId"]
        .as_str()
        .unwrap()
        .to_owned();
    let v2 = patched.body["version"].as_i64().unwrap();
    let r = call(
        "DELETE",
        &format!("/api/v1/vault/items/{id}?version={v2}"),
        None,
    );
    assert_eq!(r.status, 200);
    call("GET", "/api/v1/vault/history?deleted=1", None);
    let back = call(
        "POST",
        &format!("/api/v1/vault/items/{id}/history/{hid}/restore"),
        Some(json!({"absent": true})),
    );
    assert_eq!(back.status, 200, "{}", back.body);
    call("POST", "/api/v1/vault/lk/rotate", Some(json!({})));
    call("GET", "/api/v1/vault/items", None);
    call("GET", "/api/v1/vault/status", None);
    let audit = call("GET", "/api/v1/vault/audit", None);
    assert!(audit.body["entries"].as_array().unwrap().len() >= 4);
    for (what, status, body) in &replies {
        assert!(
            !leaks(body),
            "{what} ({status}) leaks an input string: {body}"
        );
    }
    // 阳性对照：哨兵检测本身有效。
    assert!(leaks(&json!({"x": format!("..{s}..")})));
    assert!(leaks(&json!({"x": atm_vault::codec::to_hex(s.as_bytes())})));
}

#[test]
fn the_audit_log_pages_newest_first_without_gaps_or_repeats() {
    let w = vault_world("vault-audit-pages");
    for n in 0..105 {
        w.ok(
            "POST",
            "/api/v1/vault/items",
            Some(json!({"name": format!("K{n:03}"), "kind": "env", "value": "v"})),
            201,
        );
    }
    let first = w.get("/api/v1/vault/audit");
    let next = first["next"].as_str().unwrap().to_owned();
    let second = w.get(&format!("/api/v1/vault/audit?cursor={next}"));
    assert_eq!(second["next"], Value::Null);
    let ids: Vec<Value> = first["entries"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["entries"].as_array().unwrap())
        .map(|e| e["itemIds"][0].clone())
        .collect();
    assert_eq!(
        (first["entries"].as_array().unwrap().len(), ids.len()),
        (100, 105)
    );
    // 新的在前：最后建的 K104 在第一条，最早的 K000 在最后一条。
    let items = w.get("/api/v1/vault/items");
    let id_of = |name: &str| {
        items
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["name"] == name)
            .unwrap()["id"]
            .clone()
    };
    assert_eq!(
        (ids[0].clone(), ids[104].clone()),
        (id_of("K104"), id_of("K000"))
    );
    let mut unique = ids.clone();
    unique.sort_by_key(|v| v.to_string());
    unique.dedup();
    assert_eq!(unique.len(), 105);
}

/// 解不开的「DPAPI」：自检不过，整个密钥库不可用。
struct Broken;

impl Sealer for Broken {
    fn protect(&self, _: &[u8]) -> Option<Vec<u8>> {
        None
    }
    fn unprotect(&self, _: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

#[test]
fn status_reports_an_unavailable_vault_and_every_other_route_refuses() {
    let broken = world_with("vault-status-broken", |svc, dir| {
        svc.with_vault(Vault::open(
            &dir.join("data").join("vault"),
            Box::new(Broken),
        ))
    });
    let plain = world("vault-status-none");
    for (w, reason) in [
        (&broken, "VAULT_DPAPI_UNAVAILABLE"),
        (&plain, "VAULT_NOT_CONFIGURED"),
    ] {
        let status = w.get("/api/v1/vault/status");
        assert_eq!(
            status["states"],
            json!(["VAULT_UNAVAILABLE", "VAULT_GUARD_OFF"]),
            "{status}"
        );
        assert_eq!(status["reason"], reason);
        let r = w.call("GET", "/api/v1/vault/items", None);
        error(&r, 503, "VAULT_UNAVAILABLE");
        assert_eq!(r.body["error"]["reason"], reason);
        let r = w.call(
            "POST",
            "/api/v1/vault/items",
            Some(json!({"name": "K", "kind": "env", "value": "v"})),
        );
        error(&r, 503, "VAULT_UNAVAILABLE");
        // 使用记录不含值，不可用时照样能读。
        assert_eq!(w.get("/api/v1/vault/audit")["entries"], json!([]));
    }
    assert!(
        !broken.dir.join("data").join("vault").exists(),
        "nothing written"
    );
}
