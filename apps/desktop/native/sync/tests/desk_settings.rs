//! 设置页「多台电脑」用到的入口（ADR-019 WI-11 最小，ATM-D-796）：开启时复用手机同步保存的中继、状态里给界面的
//! 字段（本机名、中继是否就绪、最近一轮的时间与结果）、出站整体暂停（ATM-D-794）后的「继续同步」。

mod support;

use std::sync::Arc;
use std::time::Duration;

use atm_domain::error::ErrorCode;
use atm_sync::desk_admin::{DeskAdmin, DeskAdminOptions, public_error};
use atm_sync::errors::Failure;
use atm_sync::secrets::{Dpapi, DpapiSecretStore, SecretName};
use serde_json::Value;
use support::world::{RELAY_URL, World, agent, user, world};
use support::{MemoryRelay, TOKEN};

/// 轮询间隔给长了：用例自己点「立即同步」，结果确定。
fn manual(w: &World, relay: &MemoryRelay, name: &str) -> DeskAdmin {
    DeskAdmin::new(DeskAdminOptions {
        service: w.service.clone(),
        secrets: DpapiSecretStore::open(&w.dir.join("sync"), Some(Dpapi)),
        transport: Arc::new(relay.clone()),
        app_version: "3.0.0-test".into(),
        device_name: Some(name.into()),
        poll: Some(Duration::from_secs(600)),
    })
}

/// 像设置页「手机同步」那样保存中继地址与 token（账本进库，token 进同一个 DPAPI 文件）。
fn save_phone_relay(w: &World) {
    let mut ledger = atm_sync::config::default_config("台式机").unwrap();
    ledger.relay_url = Some(RELAY_URL.into());
    w.service.save_sync_ledger(&user(), &ledger).unwrap();
    DpapiSecretStore::open(&w.dir.join("sync"), Some(Dpapi))
        .write(SecretName::RelayToken, TOKEN)
        .unwrap();
}

fn command_code(r: Result<Value, Failure>) -> String {
    match r {
        Err(Failure::Command { code, .. }) => code,
        other => panic!("{other:?}"),
    }
}

fn title_of(w: &World, key: &str) -> String {
    w.task("PA", key)["title"].as_str().unwrap().to_owned()
}

/// 开启复用手机同步的中继：没保存时报 `DESK_RELAY_MISSING`，什么都没写；保存之后开启成功。状态给出本机名、
/// 中继是否就绪、最近一轮的时间与结果，不含 token 与配对码。Agent 调不到。
#[test]
fn enabling_reuses_the_phone_relay_and_status_feeds_the_settings_page() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-enable", &[("PA", "PA", true)]);
    let da = manual(&a, &relay, "台式机");
    let before = da.status(&user()).unwrap();
    assert_eq!(before["relayReady"], false, "{before}");
    assert_eq!(before["name"], "台式机");
    assert_eq!(before["lastAt"], Value::Null);
    assert_eq!(
        command_code(da.enable_with_saved_relay(&user(), None)),
        "DESK_RELAY_MISSING"
    );
    assert_eq!(relay.state().docs.len(), 0, "nothing reached the relay");
    assert!(matches!(
        da.enable_with_saved_relay(&agent(), None),
        Err(Failure::Domain(e)) if e.code == ErrorCode::USER_AUTHORIZATION_REQUIRED
    ));
    assert!(matches!(
        da.resume(&agent()),
        Err(Failure::Domain(e)) if e.code == ErrorCode::USER_AUTHORIZATION_REQUIRED
    ));

    save_phone_relay(&a);
    assert_eq!(da.status(&user()).unwrap()["relayReady"], true);
    let on = da.enable_with_saved_relay(&user(), None).unwrap();
    let code = on["pairingCode"].as_str().unwrap().to_owned();
    assert!(code.starts_with("atmd1:"), "{code}");
    da.sync_now(&user()).unwrap();
    let status = da.status(&user()).unwrap();
    assert_eq!(status["enabled"], true, "{status}");
    assert_eq!(status["last"]["ok"], true, "{status}");
    assert!(
        status["lastAt"].as_str().is_some_and(|t| t.ends_with('Z')),
        "{status}"
    );
    let text = status.to_string();
    for secret in [TOKEN, code.as_str()] {
        assert!(!text.contains(secret), "{text}");
    }
}

/// 设置页看到的码：入口自己的码原样，云端满了是 `DESK_QUOTA_FULL`，协议层的（配对码无效）原样，文字里没有 token。
#[test]
fn public_errors_keep_the_codes_the_settings_page_reads() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-errors", &[("PA", "PA", true)]);
    let da = manual(&a, &relay, "台式机");
    let (status, code, _) = public_error(&da.join(&user(), "atmd1:nonsense", None).unwrap_err());
    assert_eq!((status, code.as_str()), (400, "PAIRING_CODE_INVALID"));
    let (status, code, _) = public_error(&da.leave(&user()).unwrap_err());
    assert_eq!((status, code.as_str()), (409, "DESK_NOT_ENABLED"));
    let full = Failure::Relay(atm_sync::relay::RelayError {
        status: 507,
        code: atm_sync::relay::RelayErrorCode::InsufficientStorage,
        message: format!("full {TOKEN}"),
        retry_after: None,
        current: None,
    });
    let (status, code, message) = public_error(&full);
    assert_eq!((status, code.as_str()), (507, "DESK_QUOTA_FULL"));
    assert!(!message.contains(TOKEN), "{message}");
}

/// 「继续同步」（ATM-D-794）：库外改了一个同步中的任务，出站整体暂停、另一台收不到；用户点「继续同步」后按当前
/// 内容发出，另一台拿到库外改的标题，暂停解除。之后照常双向同步。
#[test]
fn resuming_publishes_what_was_held_and_lifts_the_pause() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-resume-a", &[("PA", "PA", true)]);
    let b = world("desk-settings-resume-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let key = a.seed_task("PA", "原来的标题");
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();
    assert_eq!(title_of(&b, &key), "原来的标题");

    // 没有暂停时点「继续同步」什么都不改。
    let idle = da.resume(&user()).unwrap();
    assert_eq!(
        (idle["released"].clone(), idle["paused"].clone()),
        (0.into(), false.into())
    );

    rusqlite::Connection::open(a.dir.join("atm.sqlite"))
        .unwrap()
        .execute(
            "UPDATE work_items SET title = '库外改的标题' WHERE project_id = 'PA'",
            [],
        )
        .unwrap();
    let held = da.sync_now(&user()).unwrap();
    assert!(held.paused && held.uploaded == 0, "{held:?}");
    assert_eq!(da.status(&user()).unwrap()["paused"], true);
    db.sync_now(&user()).unwrap();
    assert_eq!(
        title_of(&b, &key),
        "原来的标题",
        "nothing left while paused"
    );

    let resumed = da.resume(&user()).unwrap();
    assert!(resumed["released"].as_u64().unwrap() >= 1, "{resumed}");
    assert_eq!(resumed["paused"], false, "{resumed}");
    assert_eq!(resumed["round"]["ok"], true, "{resumed}");
    assert_eq!(da.status(&user()).unwrap()["paused"], false);
    db.sync_now(&user()).unwrap();
    assert_eq!(title_of(&b, &key), "库外改的标题");

    let later = a.seed_task("PA", "继续同步之后建的任务");
    da.sync_now(&user()).unwrap();
    db.sync_now(&user()).unwrap();
    assert_eq!(title_of(&b, &later), "继续同步之后建的任务");
}

/// 退出之后（范围已关）库外又改了库：「继续同步」只清掉暂停记录，不重新捕获，手机同步的出口不再被挡住。
#[test]
fn resuming_after_leaving_only_clears_the_pause() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-resume-left", &[("PA", "PA", true)]);
    let da = manual(&a, &relay, "台式机");
    a.seed_task("PA", "任务");
    da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    let raw = rusqlite::Connection::open(a.dir.join("atm.sqlite")).unwrap();
    raw.execute(
        "UPDATE work_items SET title = '库外' WHERE project_id = 'PA'",
        [],
    )
    .unwrap();
    da.leave(&user()).unwrap();
    assert_eq!(da.status(&user()).unwrap()["paused"], true);
    let outbox = |sql: &str| raw.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    let sent = outbox("SELECT count(*) FROM sync_outbox");
    let resumed = da.resume(&user()).unwrap();
    assert_eq!(resumed["released"], 0, "{resumed}");
    assert_eq!(resumed["paused"], false, "{resumed}");
    assert_eq!(resumed["round"], Value::Null, "{resumed}");
    assert_eq!(outbox("SELECT count(*) FROM sync_outbox"), sent);
    assert_eq!(outbox("SELECT count(*) FROM sync_dirty"), 0);
}
