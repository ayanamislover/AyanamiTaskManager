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

/// 值在线上只有 `valueBase64` 一种写法（规格 §8.3 的契约细化；评审 r1 P1-02）。
fn b64(text: impl AsRef<str>) -> String {
    atm_vault::codec::to_base64url(text.as_ref().as_bytes())
}

/// 响应里出现了哨兵（原文或 hex）。
fn leaks(body: &Value) -> bool {
    let text = body.to_string();
    text.contains(SENTINEL)
        || text.contains(&atm_vault::codec::to_hex(SENTINEL.as_bytes()))
        || [
            format!("v-{SENTINEL}"),
            format!("w-{SENTINEL}"),
            SENTINEL.to_owned(),
        ]
        .iter()
        .any(|v| text.contains(&b64(v)))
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
        Some(json!({"name": "API_KEY", "kind": "env", "valueBase64": b64("first-value"), "note": "n"})),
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
            "syncedFrom",
            "pending",
            "group",
        ],
    );

    let patched = w.ok(
        "PATCH",
        &format!("/api/v1/vault/items/{id}"),
        Some(json!({"version": made["version"], "valueBase64": b64("second-value")})),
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
    let actions: Vec<String> = audit["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            format!(
                "{} {}",
                e["action"].as_str().unwrap(),
                e["result"].as_str().unwrap()
            )
        })
        .collect();
    // 被拒绝的两次恢复也有记录（§6.14 `REFUSED:<错误码>`；评审 r1 P2-01）。
    assert_eq!(
        actions,
        [
            "LK_ROTATE OK",
            "ITEM_CREATE REFUSED:VERSION_CONFLICT",
            "ITEM_CREATE OK",
            "ITEM_DELETE OK",
            "ITEM_UPDATE REFUSED:VERSION_CONFLICT",
            "ITEM_UPDATE OK",
            "ITEM_UPDATE OK",
            "ITEM_CREATE OK",
            "ITEM_CREATE OK"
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

/// 分组与按项目限定范围（ATM-D-810）：新建、修改时带分组，成批移动；授权的每一种写法，与不合格的写法。
#[test]
fn groups_and_project_scopes_go_through_the_bridge() {
    let w = vault_world("vault-groups");
    let make = |name: &str, group: Value| {
        let body =
            json!({"name": name, "kind": "env", "valueBase64": b64("a-value"), "group": group});
        w.ok("POST", "/api/v1/vault/items", Some(body), 201)
    };
    let (a, b) = (make("A", json!(" 服务器 ")), make("B", Value::Null));
    let groups = || -> Vec<Value> {
        let list = w.get("/api/v1/vault/items");
        list.as_array()
            .unwrap()
            .iter()
            .map(|i| i["group"].clone())
            .collect()
    };
    assert_eq!(groups(), [json!("服务器"), Value::Null]);
    let url = format!("/api/v1/vault/items/{}", b["id"].as_str().unwrap());
    let patch = json!({"version": b["version"], "name": "B2", "group": "网站"});
    w.ok("PATCH", &url, Some(patch), 200);
    assert_eq!(groups(), [json!("服务器"), json!("网站")]);
    // 只换分组：版本与历史都不动。
    let (version, rows) = (
        w.get("/api/v1/vault/items")[0]["version"].clone(),
        w.get("/api/v1/vault/status")["historyRows"].clone(),
    );
    let a_url = format!("/api/v1/vault/items/{}", a["id"].as_str().unwrap());
    let only = json!({"version": version, "group": "网站"});
    assert_eq!(w.ok("PATCH", &a_url, Some(only), 200)["version"], version);
    assert_eq!(groups(), [json!("网站"), json!("网站")]);
    assert_eq!(w.get("/api/v1/vault/items")[0]["version"], version);
    assert_eq!(w.get("/api/v1/vault/status")["historyRows"], rows);
    let moved = w.ok(
        "PUT",
        "/api/v1/vault/groups",
        Some(json!({"itemIds": [a["id"], b["id"]], "group": ""})),
        200,
    );
    assert_eq!(moved, json!({"moved": 2}));
    assert_eq!(groups(), [Value::Null, Value::Null]);
    for bad in [
        json!({"itemIds": [], "group": "x"}),
        json!({"itemIds": [a["id"], 1], "group": "x"}),
        json!({"itemIds": [a["id"]]}),
        json!({"itemIds": [a["id"]], "group": "x".repeat(41)}),
        json!({"itemIds": [a["id"]], "group": "a\nb"}),
    ] {
        let r = w.call("PUT", "/api/v1/vault/groups", Some(bad));
        error(&r, 400, "INVALID_ARGUMENT");
    }
    let ghost = json!({"itemIds": [a["id"], "nope"], "group": "x"});
    let r = w.call("PUT", "/api/v1/vault/groups", Some(ghost));
    error(&r, 404, "NOT_FOUND");
    assert_eq!(groups(), [Value::Null, Value::Null]);

    // 整组改名、解散。
    let whole = |from: &str, to: &str| {
        let body = json!({"from": from, "group": to});
        w.call("PUT", "/api/v1/vault/groups", Some(body))
    };
    w.ok(
        "PUT",
        "/api/v1/vault/groups",
        Some(json!({"itemIds": [a["id"]], "group": "旧"})),
        200,
    );
    assert_eq!(whole("旧", "新").body, json!({"moved": 1}));
    assert_eq!(groups(), [json!("新"), Value::Null]);
    error(&whole("旧", "新"), 404, "NOT_FOUND");
    let both = json!({"from": "新", "itemIds": [a["id"]], "group": "x"});
    let r = w.call("PUT", "/api/v1/vault/groups", Some(both));
    error(&r, 400, "INVALID_ARGUMENT");

    let project = w.project("范围", "SCOPE");
    let url = format!("/api/v1/vault/access/{project}");
    let seen = || -> Value {
        let list = w.get("/api/v1/vault/access");
        let p = &list[0];
        json!([p["enabled"], p["scope"], p["itemIds"], p["groups"]])
    };
    for (body, after) in [
        (json!({"allow": true}), json!([true, "ALL", [], []])),
        (
            json!({"allow": true, "scope": "SELECTED", "itemIds": [a["id"]]}),
            json!([true, "SELECTED", [a["id"]], []]),
        ),
        (
            json!({"allow": true, "scope": "SELECTED", "itemIds": [b["id"]], "groups": ["新"]}),
            json!([true, "SELECTED", [b["id"]], ["新"]]),
        ),
        (
            json!({"allow": false}),
            json!([false, "SELECTED", [b["id"]], ["新"]]),
        ),
        (
            json!({"allow": true}),
            json!([true, "SELECTED", [b["id"]], ["新"]]),
        ),
        (
            json!({"allow": true, "scope": "SELECTED", "itemIds": [], "groups": ["新"]}),
            json!([true, "SELECTED", [], ["新"]]),
        ),
        (
            json!({"allow": true, "scope": "ALL"}),
            json!([true, "ALL", [], []]),
        ),
    ] {
        w.ok("PUT", &url, Some(body), 200);
        assert_eq!(seen(), after);
    }
    for bad in [
        json!({"allow": true, "scope": "SELECTED"}),
        json!({"allow": true, "scope": "SELECTED", "itemIds": []}),
        json!({"allow": true, "scope": "SELECTED", "itemIds": [], "groups": []}),
        json!({"allow": true, "scope": "SELECTED", "groups": [1]}),
        json!({"allow": true, "scope": "ALL", "itemIds": [a["id"]]}),
        json!({"allow": true, "scope": "ALL", "groups": ["新"]}),
        json!({"allow": true, "groups": ["新"]}),
        json!({"allow": true, "scope": "SOME"}),
        json!({"allow": true, "itemIds": [a["id"]]}),
        json!({"allow": false, "scope": "ALL"}),
    ] {
        error(&w.call("PUT", &url, Some(bad)), 400, "INVALID_ARGUMENT");
    }
    assert_eq!(seen(), json!([true, "ALL", [], []]));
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
            json!({"name": "TOKEN", "kind": "env", "valueBase64": b64(format!("v-{s}")), "note": format!("note-{s}")}),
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
            Some(json!({"name": format!("bad {s}"), "kind": "env", "valueBase64": b64(s)})),
            "INVALID_ARGUMENT",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": s, "valueBase64": b64(s)})),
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
            // 线上不收文本写法的 `value`（只有 valueBase64）。
            Some(json!({"name": "K1", "kind": "env", "value": s})),
            "INVALID_ARGUMENT",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": "env", "valueBase64": b64(format!("{s}\u{0}"))})),
            "VAULT_ITEM_TOO_LARGE",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": "env", "valueBase64": b64(big_env)})),
            "VAULT_ITEM_TOO_LARGE",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": "env", "valueBase64": b64(s), "note": big_note})),
            "VAULT_ITEM_TOO_LARGE",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "K1", "kind": "env", "valueBase64": b64(s), "sync": true})),
            "INVALID_ARGUMENT",
        ),
        (
            "POST",
            "/api/v1/vault/items".into(),
            Some(json!({"name": "TOKEN", "kind": "env", "valueBase64": b64(s)})),
            "VAULT_NAME_TAKEN",
        ),
        (
            "PATCH",
            format!("/api/v1/vault/items/{id}"),
            Some(json!({"version": version + 99, "valueBase64": b64(s), "note": s})),
            "VERSION_CONFLICT",
        ),
        (
            "PATCH",
            format!("/api/v1/vault/items/{id}"),
            Some(json!({"version": s, "valueBase64": b64(s)})),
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
            Some(json!({"version": version, "valueBase64": b64(s)})),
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
        Some(json!({"version": version, "valueBase64": b64(format!("w-{s}"))})),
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
            Some(json!({"name": format!("K{n:03}"), "kind": "env", "valueBase64": b64("v")})),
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
            Some(json!({"name": "K", "kind": "env", "valueBase64": b64("v")})),
        );
        error(&r, 503, "VAULT_UNAVAILABLE");
        // 使用记录与其他业务入口一样：不可用时整体不可用（只有状态接口用来报告，评审 r1 P1-01）。
        let r = w.call("GET", "/api/v1/vault/audit", None);
        error(&r, 503, "VAULT_UNAVAILABLE");
    }
    assert!(
        !broken.dir.join("data").join("vault").exists(),
        "nothing written"
    );
}

/// 评审 r1 P1-06：合法的最大值（`FILE_MAX` 字节的二进制、最长的全部转义的备注）经已交付的新建与修改接口都写得进；
/// 多一个字节是 `VAULT_ITEM_TOO_LARGE`（按明文字节判），请求体超过 `WRITE_BODY_MAX` 是 413；其余路由仍是 2 MiB。
#[test]
fn the_largest_legal_values_go_through_create_and_update() {
    use atm_vault::limits::{FILE_MAX, NOTE_MAX};
    let w = vault_world("vault-file-max");
    let bytes: Vec<u8> = (0..FILE_MAX).map(|i| (i * 131 % 251) as u8).collect();
    let note = "\u{1}".repeat(NOTE_MAX);
    let body = json!({"name": "big.bin", "kind": "file",
                      "valueBase64": atm_vault::codec::to_base64url(&bytes), "note": note});
    assert!(body.to_string().len() > atm_ui_bridge::MAX_BODY_BYTES);
    let made = w.ok("POST", "/api/v1/vault/items", Some(body), 201);
    let listed = w.get("/api/v1/vault/items");
    assert_eq!(listed[0]["size"], FILE_MAX);
    let mut changed = bytes.clone();
    changed.reverse();
    let patched = w.ok(
        "PATCH",
        &format!("/api/v1/vault/items/{}", made["id"].as_str().unwrap()),
        Some(json!({"version": made["version"], "note": note,
                    "valueBase64": atm_vault::codec::to_base64url(&changed)})),
        200,
    );
    assert!(patched["version"].as_i64().unwrap() > made["version"].as_i64().unwrap());
    // 文本值经客户端编成 valueBase64：`ENV_MAX` 字节、需要 JSON 转义的字符（换行、引号）照样写得进。
    let text = "\"\n".repeat(atm_vault::limits::ENV_MAX / 2);
    w.ok(
        "POST",
        "/api/v1/vault/items",
        Some(json!({"name": "ENV_MAX", "kind": "env", "valueBase64": b64(&text)})),
        201,
    );
    let over: Vec<u8> = vec![7; FILE_MAX + 1];
    let r = w.call(
        "POST",
        "/api/v1/vault/items",
        Some(json!({"name": "over.bin", "kind": "file",
                    "valueBase64": atm_vault::codec::to_base64url(&over)})),
    );
    error(&r, 422, "VAULT_ITEM_TOO_LARGE");
    let huge = "A".repeat(atm_ui_bridge::vault::WRITE_BODY_MAX);
    let r = w.call(
        "POST",
        "/api/v1/vault/items",
        Some(json!({"name": "x", "kind": "file", "valueBase64": huge})),
    );
    error(&r, 413, "INVALID_ARGUMENT");
    let r = w.call(
        "POST",
        "/api/v1/projects",
        Some(json!({"name": "x".repeat(atm_ui_bridge::MAX_BODY_BYTES)})),
    );
    error(&r, 413, "INVALID_ARGUMENT");
}

/// 评审 r1 P2-02：游标那一条已经被清理时，明确报 `INVALID_CURSOR`（`CURSOR_EXPIRED`），不当作读完了。
#[test]
fn a_cursor_whose_entry_was_cleaned_up_is_refused() {
    let w = vault_world("vault-audit-stale");
    for n in 0..101 {
        w.ok(
            "POST",
            "/api/v1/vault/items",
            Some(json!({"name": format!("K{n:03}"), "kind": "env", "valueBase64": b64("v")})),
            201,
        );
    }
    let next = w.get("/api/v1/vault/audit")["next"]
        .as_str()
        .unwrap()
        .to_owned();
    let gone = next.clone();
    w.svc
        .store()
        .write(move |tx| tx.execute("DELETE FROM vault_audit WHERE id = ?1", [&gone]))
        .unwrap();
    let r = w.call("GET", &format!("/api/v1/vault/audit?cursor={next}"), None);
    error(&r, 422, "INVALID_CURSOR");
    assert_eq!(r.body["error"]["reason"], "CURSOR_EXPIRED");
}

/// 评审 r1 P1-02 的静态部分：带值的两条写入路由不经通用正文解析（通用解析把整份正文复制进普通的
/// `serde_json::Map`，抹不掉）。分发处给通用解析传 `None`，`vault::write` 里不读 `Input` 的正文。
#[test]
fn secret_bodies_skip_the_generic_body_parser() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let lib = std::fs::read_to_string(src.join("lib.rs")).unwrap();
    let branch = lib
        .split("if vault::takes_secret_body(route.n) {")
        .nth(1)
        .and_then(|rest| rest.split("\n        }\n").next())
        .expect("the secret-body branch in dispatch");
    assert!(
        branch.contains("Input::parse(params, query, None,"),
        "{branch}"
    );
    assert!(branch.contains("vault::write("), "{branch}");
    let vault = std::fs::read_to_string(src.join("vault.rs")).unwrap();
    let write = vault
        .split("pub(crate) fn write(")
        .nth(1)
        .and_then(|rest| rest.split("\n}\n").next())
        .expect("vault::write");
    for banned in ["i.body", "i.get(", "i.str(", "i.strs(", "i.i64(", "i.bool("] {
        assert!(
            !write.contains(banned),
            "vault::write reads the generic body: {banned}"
        );
    }
    // 阳性对照：扫描认得出违规。
    assert!("let v = i.get(\"valueBase64\");".contains("i.get("));
}

/// 评审 r2 P1-03：写入路由的正文在每条路径上（成功、字段拒绝、服务拒绝、JSON 语法错误）都不留下没抹掉的明文：
/// 解出来的值的 base64 文本与备注，在释放前被写成全零（观察那块分配本身，`atm_vault::plain::observe`）。
#[test]
fn write_bodies_are_scrubbed_on_every_path() {
    use atm_ui_bridge::Request;
    let w = vault_world("vault-body-scrub");
    let value = atm_vault::codec::to_base64url(b"VALUE-SENTINEL-0123456789-abcdefghij");
    // 备注带转义（解码后 27 字节），确认带转义的字符串也由我们解码、也被抹掉。
    let note = r#"NOTE-SENTINEL\n\"quoted\"-0123"#;
    let note_len = 27;
    let body = |name: &str, kind: &str| {
        format!(r#"{{"name":"{name}","kind":"{kind}","valueBase64":"{value}","note":"{note}"}}"#)
    };
    let created = body("OK_NAME", "env");
    let cases: Vec<(&str, String, u16, bool)> = vec![
        // 成功：备注移交给 SecretText（由 Zeroizing 抹掉），这里观察到的是值的 base64 文本。
        ("success", created.clone(), 201, false),
        ("field", body("K2", "nope"), 400, true),
        ("service", body("OK_NAME", "env"), 409, false),
        (
            "syntax",
            format!("{},", &created[..created.len() - 1]),
            400,
            true,
        ),
    ];
    for (name, text, status, note_seen) in cases {
        atm_vault::plain::observe::start();
        let r = w.ui.dispatch(
            &user(),
            Request {
                method: "POST",
                target: "/api/v1/vault/items",
                body: Some(text.as_bytes()),
            },
        );
        let seen = atm_vault::plain::observe::finish();
        assert_eq!(r.status, status, "{name}: {}", r.body);
        let sizes: Vec<usize> = seen.iter().map(Vec::len).collect();
        assert!(sizes.contains(&value.len()), "{name}: {sizes:?}");
        assert_eq!(sizes.contains(&note_len), note_seen, "{name}: {sizes:?}");
        assert!(
            seen.iter().all(|b| b.iter().all(|&x| x == 0)),
            "{name}: a scrubbed string still holds data"
        );
    }
}

/// #135、#136：显示给值，复制不给值；没接上剪贴板的宿主拒绝，而且不留「复制过」的记录。
#[test]
fn reveal_answers_the_value_and_copy_never_does() {
    let w = vault_world("vault-reveal");
    let made = w.ok(
        "POST",
        "/api/v1/vault/items",
        Some(json!({"name": "API_KEY", "kind": "env", "valueBase64": b64(SENTINEL)})),
        201,
    );
    let item = format!("/api/v1/vault/items/{}", made["id"].as_str().unwrap());
    let shown = w.ok("POST", &format!("{item}/reveal"), None, 200);
    assert_eq!(shown, json!({"value": SENTINEL, "revealSeconds": 30}));
    let copied = w.call("POST", &format!("{item}/copy"), None);
    error(&copied, 503, "VAULT_CLIPBOARD_UNAVAILABLE");
    assert!(!leaks(&copied.body));
    let audit = w.get("/api/v1/vault/audit");
    assert_eq!(audit["entries"][0]["action"], "ITEM_REVEAL");
    assert!(!leaks(&audit) && !leaks(&w.get("/api/v1/vault/items")));
}
