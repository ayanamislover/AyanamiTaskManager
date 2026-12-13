//! 设置页「多台电脑」用到的入口（ADR-019 WI-11 最小，ATM-D-796）：开启时复用手机同步保存的中继、状态里给界面的
//! 字段（本机名、中继是否就绪、最近一轮的时间与结果）、出站整体暂停（ATM-D-794）后的「继续同步」；评审 min-WI11-r1
//! 的三条：继续同步不盖掉另一台暂停期间的修改（R1-1）、加入的应答丢了能重试（R1-2）、退出等界面发起的同步结束（R1-3）。

mod support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use atm_domain::error::ErrorCode;
use atm_domain::work::Operation;
use atm_service::work::{PatchItem, Target};
use atm_sync::desk_admin::{DeskAdmin, DeskAdminOptions, public_error};
use atm_sync::errors::Failure;
use atm_sync::secrets::{Dpapi, DpapiSecretStore, SecretName};
use atm_sync::transport::{Cancel, HttpRequest, HttpResponse, NetFailure, Transport};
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

/// 设置页看到的码：入口自己的码原样，云端满了是 `DESK_QUOTA_FULL`，协议层的（配对码无效）原样、文字是电脑上的说法，
/// 文字里没有 token。
#[test]
fn public_errors_keep_the_codes_the_settings_page_reads() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-errors", &[("PA", "PA", true)]);
    let da = manual(&a, &relay, "台式机");
    let (status, code, message) =
        public_error(&da.join(&user(), "atmd1:nonsense", None).unwrap_err());
    assert_eq!((status, code.as_str()), (400, "PAIRING_CODE_INVALID"));
    // 电脑上的说法：粘贴另一台电脑的码，不是手机上的「重新扫码」。
    assert_eq!(message, atm_sync::desk_admin::DESK_PAIRING_INVALID);
    assert!(!message.contains("扫码"), "{message}");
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
        (idle["republished"].clone(), idle["paused"].clone()),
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
    assert!(resumed["republished"].as_u64().unwrap() >= 1, "{resumed}");
    assert_eq!(resumed["keptRemote"], 0, "{resumed}");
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
    assert_eq!(resumed["republished"], 0, "{resumed}");
    assert_eq!(resumed["paused"], false, "{resumed}");
    assert_eq!(resumed["round"], Value::Null, "{resumed}");
    assert_eq!(outbox("SELECT count(*) FROM sync_outbox"), sent);
    assert_eq!(outbox("SELECT count(*) FROM sync_dirty"), 0);
}

// ---------- 评审 min-WI11-r1 ----------

/// 内存中继外面包一层：可以让名册的写入「写成了、应答丢了」，也可以把请求卡住直到放行。
#[derive(Clone)]
struct Faulty {
    inner: MemoryRelay,
    lose_roster_reply: Arc<AtomicBool>,
    hold: Arc<Hold>,
}

#[derive(Default)]
struct Hold {
    armed: AtomicBool,
    entered: AtomicBool,
    open: Mutex<bool>,
    opened: Condvar,
}

impl Hold {
    fn release(&self) {
        self.armed.store(false, Ordering::SeqCst);
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }
}

impl Faulty {
    fn new(inner: &MemoryRelay) -> Faulty {
        Faulty {
            inner: inner.clone(),
            lose_roster_reply: Arc::new(AtomicBool::new(false)),
            hold: Arc::new(Hold::default()),
        }
    }
}

impl Transport for Faulty {
    fn send(&self, request: &HttpRequest, cancel: &[&Cancel]) -> Result<HttpResponse, NetFailure> {
        if self.hold.armed.load(Ordering::SeqCst) {
            self.hold.entered.store(true, Ordering::SeqCst);
            let mut open = self.hold.open.lock().unwrap();
            while !*open {
                open = self.hold.opened.wait(open).unwrap();
            }
        }
        let reply = self.inner.send(request, cancel);
        if request.method == "PUT"
            && request.url.contains("roster")
            && self.lose_roster_reply.swap(false, Ordering::SeqCst)
        {
            assert!(
                reply.as_ref().is_ok_and(|r| r.status < 300),
                "the write itself went through"
            );
            return Err(NetFailure::Timeout);
        }
        reply
    }
}

fn over(w: &World, transport: &Faulty, name: &str) -> DeskAdmin {
    DeskAdmin::new(DeskAdminOptions {
        service: w.service.clone(),
        secrets: DpapiSecretStore::open(&w.dir.join("sync"), Some(Dpapi)),
        transport: Arc::new(transport.clone()),
        app_version: "3.0.0-test".into(),
        device_name: Some(name.into()),
        poll: Some(Duration::from_secs(600)),
    })
}

fn describe(w: &World, key: &str, text: &str) {
    let version = w.task("PA", key)["version"].as_i64().unwrap();
    let target = Target::new("PA", None, format!("op-{key}-describe"));
    let mut item = PatchItem::new(key, Operation::Edit).version(version);
    item.edit.description = Some(text.into());
    w.service
        .patch_work_items(&user(), &target, vec![item])
        .unwrap();
}

fn description_of(w: &World, key: &str) -> String {
    w.task("PA", key)["description"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn scalar(w: &World, sql: &str) -> i64 {
    w.service
        .store()
        .read(|tx| tx.query_row(sql, [], |r| r.get::<_, i64>(0)))
        .unwrap()
}

/// R1-1：A 暂停（库外改了标题）→ B 改了同一个任务的描述（标题与描述同在 `wic` 单元）并上传 → A 收到但暂停中不应用 → A 继续同步 → 双方再同步。
/// B 的描述两边都在；A 库外改的那一版（同一单元）没有盖掉它，而是存成只在本机的冲突（可找回）。
#[test]
fn resuming_keeps_what_the_other_computer_changed_meanwhile() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-r1-1-a", &[("PA", "PA", true)]);
    let b = world("desk-settings-r1-1-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let key = a.seed_task("PA", "原来的标题");
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();
    assert_eq!(description_of(&b, &key), "");

    rusqlite::Connection::open(a.dir.join("atm.sqlite"))
        .unwrap()
        .execute(
            "UPDATE work_items SET title = '库外改的标题' WHERE project_id = 'PA'",
            [],
        )
        .unwrap();
    describe(&b, &key, "B 写的描述");
    db.sync_now(&user()).unwrap();
    let held = da.sync_now(&user()).unwrap();
    assert!(held.paused && held.received >= 1, "{held:?}");
    assert_eq!(
        description_of(&a, &key),
        "",
        "received but not applied while paused"
    );

    let resumed = da.resume(&user()).unwrap();
    assert_eq!(resumed["paused"], false, "{resumed}");
    db.sync_now(&user()).unwrap();
    da.sync_now(&user()).unwrap();

    for (w, who) in [(&a, "A"), (&b, "B")] {
        assert_eq!(
            description_of(w, &key),
            "B 写的描述",
            "{who} keeps B's change"
        );
        assert_eq!(title_of(w, &key), "原来的标题", "{who}");
    }
    let kept: String = a
        .service
        .store()
        .read(|tx| {
            tx.query_row(
                "SELECT lost_json FROM sync_conflicts WHERE source = 'QUARANTINE' AND publishable = 0",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert!(kept.contains("库外改的标题"), "{kept}");
    assert_eq!(resumed["keptRemote"], 1, "{resumed}");
    assert_eq!(
        scalar(
            &b,
            "SELECT count(*) FROM sync_conflicts WHERE source = 'QUARANTINE'"
        ),
        0
    );
}

/// R1-2：名册写成了、应答丢了；再用同一个配对码加入，沿用上一次的身份，名册认出是同一台，不报同名。
/// 之后第三台加入拿到 2 号（开启的那台是 0 号）：名册里只有一个 B。
#[test]
fn a_join_whose_roster_reply_was_lost_can_be_retried() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-r1-2-a", &[("PA", "PA", true)]);
    let b = world("desk-settings-r1-2-b", &[]);
    let c = world("desk-settings-r1-2-c", &[]);
    let faulty = Faulty::new(&relay);
    let (da, db, dc) = (
        manual(&a, &relay, "台式机"),
        over(&b, &faulty, "笔记本"),
        manual(&c, &relay, "第三台"),
    );
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();

    faulty.lose_roster_reply.store(true, Ordering::SeqCst);
    let lost = db.join(&user(), &code, None).unwrap_err();
    assert_eq!(public_error(&lost).1, "DESK_RELAY_FAILED", "{lost:?}");
    assert_eq!(
        db.status(&user()).unwrap()["state"],
        Value::Null,
        "nothing joined locally"
    );

    let joined = db.join(&user(), &code, None).unwrap();
    assert_eq!(joined["site"], 1, "{joined}");
    let secrets = DpapiSecretStore::open(&b.dir.join("sync"), Some(Dpapi));
    assert_eq!(
        secrets.read(SecretName::DeskPendingJoin),
        None,
        "cleared after joining"
    );
    assert_eq!(dc.join(&user(), &code, None).unwrap()["site"], 2);
}

/// R1-3：界面点了「立即同步」、网络很慢；这时确认退出，退出要等这一轮结束才返回，返回之后不再有任何请求。
#[test]
fn leaving_waits_for_a_manual_sync_in_flight() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-r1-3", &[("PA", "PA", true)]);
    let faulty = Faulty::new(&relay);
    let da = Arc::new(over(&a, &faulty, "台式机"));
    da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    da.sync_now(&user()).unwrap();

    faulty.hold.armed.store(true, Ordering::SeqCst);
    let order = Arc::new(AtomicUsize::new(0));
    let (synced, left) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let syncing = {
        let (da, order, synced) = (da.clone(), order.clone(), synced.clone());
        std::thread::spawn(move || {
            let r = da.sync_now(&user());
            synced.store(order.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            r
        })
    };
    while !faulty.hold.entered.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let leaving = {
        let (da, order, left) = (da.clone(), order.clone(), left.clone());
        std::thread::spawn(move || {
            let r = da.leave(&user());
            left.store(order.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            r
        })
    };
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        left.load(Ordering::SeqCst),
        0,
        "leave waits for the manual sync"
    );
    faulty.hold.release();
    syncing.join().unwrap().unwrap();
    leaving.join().unwrap().unwrap();
    assert!(synced.load(Ordering::SeqCst) < left.load(Ordering::SeqCst));
    let after = relay.state().requests.len();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(relay.state().requests.len(), after, "nothing after leaving");
}
