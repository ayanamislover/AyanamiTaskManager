//! 评审 WI-03 R7-P1-01，用户决定 ATM-D-794：命令执行期间同步出站才暂停时，写回执之前出口再查一次，回执不写、
//! 命令不删、不记已处理，命令留着；解除后重做，回执照常（派单靠以命令 ID 为键的请求账本拿回同一次派单）。
//! 派单被拒的原因里带着业务行的值（真实派单器会写进任务状态、领取会话），暂停期间不能出去。

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use atm_sync::dispatch::DispatchPort;
use serde_json::json;
use support::world::{
    FakeDispatch, Opts, connect, host_changes, phone_for, request_count, wait_for, world,
};

const DAY: i64 = 24 * 60 * 60 * 1000;

/// 别的连接提交一次外部改库（留下标脏）：同步出站从此暂停。
fn pause(db: &Path) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ('PA', 'wic', '\"X\"')",
            [],
        )
        .unwrap();
}

/// 解除暂停（TODO(WI-11) 的出口做的事）。
fn release(db: &Path) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute("DELETE FROM sync_dirty", [])
        .unwrap();
}

/// 项目被正常归档（暂停期间用户的操作）。
fn archive(db: &Path) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "UPDATE projects SET lifecycle = 'ARCHIVED' WHERE id = 'PA'",
            [],
        )
        .unwrap();
}

/// 可以往后拨的时钟。`trigger`：标题为它的任务建出来之后，第一次读时钟时暂停一次（回执写出之前、命令执行之后）。
fn clock(
    offset: Arc<AtomicI64>,
    db: PathBuf,
    trigger: Option<&'static str>,
) -> atm_sync::host::Clock {
    let armed = Arc::new(AtomicBool::new(trigger.is_some()));
    Arc::new(move || {
        if let Some(title) = trigger
            && armed.load(Ordering::SeqCst)
        {
            let c = rusqlite::Connection::open(&db).unwrap();
            let made: bool = c
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM work_items WHERE title = ?1)",
                    [title],
                    |r| r.get(0),
                )
                .unwrap();
            if made && armed.swap(false, Ordering::SeqCst) {
                pause(&db);
            }
        }
        atm_sync::time::now_ms() + offset.load(Ordering::SeqCst)
    })
}

fn pending_for(
    w: &support::world::World,
    c: &atm_sync::connector::Connector,
    id: &str,
    since: usize,
) {
    c.sync_now();
    assert_eq!(
        host_changes(&w.relay, since),
        Vec::<(String, String)>::new()
    );
    assert!(!c.config().processed.contains(&id.to_owned()));
}

/// 评审 R8-P1-01：建任务已经提交、回执写出之前暂停。暂停期间项目被归档、命令过了七天；解除之后回执照当初的结果
/// （同一个任务、`ok:true`），不再判断项目状态与期限，任务只有一个。
#[test]
fn a_created_task_keeps_its_result_through_a_pause_an_archive_and_expiry() {
    let w = world("ack-keep-create", &[("PA", "ALPHA", true)]);
    let db = w.dir.join("atm.sqlite");
    let offset = Arc::new(AtomicI64::new(0));
    let c = w.connector_with(Opts {
        now: Some(clock(offset.clone(), db.clone(), Some("暂停前建好"))),
        ..Opts::default()
    });
    let pairing = connect(&c, &w.relay);
    let phone = phone_for(&w.relay, &pairing);
    let since = request_count(&w.relay);
    let id = phone.send(
        json!({ "type": "task.create", "body": { "project": "ALPHA", "title": "暂停前建好" } }),
    );
    wait_for(|| w.task_keys("ALPHA").len() == 1, "任务建好");
    pending_for(&w, &c, &id, since);
    let key = w.task_keys("ALPHA")[0].clone();
    archive(&db);
    offset.store(8 * DAY, Ordering::SeqCst);
    release(&db);
    c.sync_now();
    let ack = phone.await_ack(&id);
    assert_eq!(ack["ok"], json!(true), "{ack}");
    assert_eq!(ack["result"]["key"], json!(key));
    assert_eq!(ack["result"]["project"], json!("ALPHA"));
    let n: i64 = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM work_items WHERE title = '暂停前建好'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1, "one task");
    c.stop();
}

/// 同上，建任务并派单：派单执行中暂停，暂停期间项目被归档、电脑重启（重启后按天清旧回执，所以这里不拨时钟）。
/// 回执照当初：同一个任务、同一次派单，派单只做了一次。
#[test]
fn a_created_and_dispatched_task_keeps_its_result_through_a_pause_and_a_restart() {
    let w = world("ack-keep-create-dispatch", &[("PA", "ALPHA", true)]);
    let db = w.dir.join("atm.sqlite");
    let offset = Arc::new(AtomicI64::new(0));
    let at = db.clone();
    let dispatch = Arc::new(FakeDispatch {
        during: Some(Box::new(move || pause(&at))),
        ..FakeDispatch::default()
    });
    let opts = |offset: Arc<AtomicI64>| Opts {
        dispatch: Some(dispatch.clone() as Arc<dyn DispatchPort>),
        now: Some(clock(offset, db.clone(), None)),
        ..Opts::default()
    };
    let c = w.connector_with(opts(offset.clone()));
    let pairing = connect(&c, &w.relay);
    let phone = phone_for(&w.relay, &pairing);
    let since = request_count(&w.relay);
    let id = phone.send(json!({ "type": "task.create", "body": { "project": "ALPHA", "title": "建并派", "dispatch": true } }));
    wait_for(|| !dispatch.calls.lock().unwrap().is_empty(), "派过单");
    pending_for(&w, &c, &id, since);
    archive(&db);
    release(&db);
    c.stop();
    let c = w.connector_with(opts(offset));
    c.start().unwrap();
    let ack = phone.await_ack(&id);
    assert_eq!(ack["ok"], json!(true), "{ack}");
    assert_eq!(ack["result"]["dispatch"]["run"], json!("run-1"), "{ack}");
    assert_eq!(dispatch.calls.lock().unwrap().len(), 1, "dispatched once");
    assert_eq!(w.task_keys("ALPHA").len(), 1);
    c.stop();
}

/// 同上，派单命令成功之后暂停。解除之后（不重启）回执照当初的派单，派单只做了一次。
#[test]
fn a_dispatch_keeps_its_result_through_a_pause_an_archive_and_expiry() {
    let w = world("ack-keep-dispatch", &[("PA", "ALPHA", true)]);
    let key = w.seed_task("ALPHA", "已有任务");
    let db = w.dir.join("atm.sqlite");
    let offset = Arc::new(AtomicI64::new(0));
    let at = db.clone();
    let dispatch = Arc::new(FakeDispatch {
        during: Some(Box::new(move || pause(&at))),
        ..FakeDispatch::default()
    });
    let c = w.connector_with(Opts {
        dispatch: Some(dispatch.clone() as Arc<dyn DispatchPort>),
        now: Some(clock(offset.clone(), db.clone(), None)),
        ..Opts::default()
    });
    let pairing = connect(&c, &w.relay);
    let phone = phone_for(&w.relay, &pairing);
    let since = request_count(&w.relay);
    let id =
        phone.send(json!({ "type": "task.dispatch", "body": { "project": "ALPHA", "key": key } }));
    wait_for(|| !dispatch.calls.lock().unwrap().is_empty(), "派过单");
    pending_for(&w, &c, &id, since);
    archive(&db);
    offset.store(8 * DAY, Ordering::SeqCst);
    release(&db);
    c.sync_now();
    let ack = phone.await_ack(&id);
    assert_eq!(ack["ok"], json!(true), "{ack}");
    assert_eq!(ack["result"]["dispatch"]["run"], json!("run-1"));
    assert_eq!(ack["result"]["key"], json!(key));
    assert_eq!(dispatch.calls.lock().unwrap().len(), 1, "dispatched once");
    c.stop();
}

/// 评审 R9-P1-01：派单成功后暂停，十天后才解除，派单账本（保留九天）已经清掉了。建任务并派单的命令照当初的结果
/// 回报建好的任务，派单不再补做，明确报过期；纯派单命令按过期失败回报。两条命令的派单都只做了一次。
#[test]
fn past_the_ledger_retention_an_executed_dispatch_is_never_run_again() {
    let ack = past_the_ledger(
        "ack-past-ledger-create",
        json!({ "type": "task.create", "body": { "project": "ALPHA", "title": "建并派", "dispatch": true } }),
    );
    assert_eq!(ack["ok"], json!(true), "{ack}");
    assert_eq!(
        ack["result"]["dispatchError"]["code"],
        json!("COMMAND_EXPIRED"),
        "{ack}"
    );
    let ack = past_the_ledger(
        "ack-past-ledger-dispatch",
        json!({ "type": "task.dispatch", "body": { "project": "ALPHA", "key": "SEEDED" } }),
    );
    assert_eq!(ack["ok"], json!(false), "{ack}");
    assert_eq!(ack["error"]["code"], json!("COMMAND_EXPIRED"), "{ack}");
}

/// 发出命令，第一次派单执行中暂停；清掉派单账本、时钟拨后十天再解除。返回回执，并断言派单只做了一次。
/// `"SEEDED"` 换成事先建好的任务键。
fn past_the_ledger(name: &str, mut command: serde_json::Value) -> serde_json::Value {
    let w = world(name, &[("PA", "ALPHA", true)]);
    let key = w.seed_task("ALPHA", "已有任务");
    if command["body"]["key"] == json!("SEEDED") {
        command["body"]["key"] = json!(key);
    }
    let db = w.dir.join("atm.sqlite");
    let offset = Arc::new(AtomicI64::new(0));
    let at = db.clone();
    let armed = AtomicBool::new(true);
    let dispatch = Arc::new(FakeDispatch {
        during: Some(Box::new(move || {
            if armed.swap(false, Ordering::SeqCst) {
                pause(&at);
            }
        })),
        ..FakeDispatch::default()
    });
    let c = w.connector_with(Opts {
        dispatch: Some(dispatch.clone() as Arc<dyn DispatchPort>),
        now: Some(clock(offset.clone(), db.clone(), None)),
        ..Opts::default()
    });
    let pairing = connect(&c, &w.relay);
    let phone = phone_for(&w.relay, &pairing);
    let since = request_count(&w.relay);
    let id = phone.send(command);
    wait_for(|| !dispatch.calls.lock().unwrap().is_empty(), "派过单");
    pending_for(&w, &c, &id, since);
    wait_for(|| !dispatch.ledger.lock().unwrap().is_empty(), "记进账本");
    dispatch.ledger.lock().unwrap().clear();
    offset.store(10 * DAY, Ordering::SeqCst);
    release(&db);
    c.sync_now();
    let ack = phone.await_ack(&id);
    assert_eq!(
        dispatch.calls.lock().unwrap().len(),
        1,
        "dispatched once: {ack}"
    );
    c.stop();
    ack
}

/// 执行前没暂停；派单执行中，别的连接提交了外部改库（留下标脏），派单器据此拒绝，原因里带着外部值。写回执前
/// 再查一次，看得到暂停：电脑对中继一个写、删请求都不发。解除后再处理一次，回执照常写出。
#[test]
fn sync_paused_during_execution_sends_nothing_until_released() {
    let w = world("ack-paused-during", &[("PA", "ALPHA", true)]);
    let key = w.seed_task("ALPHA", "已有任务");
    let path = w.dir.join("atm.sqlite");
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let fire = armed.clone();
    let dispatch = Arc::new(FakeDispatch {
        reject: Some((
            "DISPATCH_TASK_STATE".into(),
            "任务的状态是 外部状态，已被会话 外部会话 领取".into(),
        )),
        during: Some(Box::new(move || {
            if fire.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let raw = rusqlite::Connection::open(&path).unwrap();
                raw.execute(
                    "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ('PA', 'wic', '\"X\"')",
                    [],
                )
                .unwrap();
            }
        })),
        ..FakeDispatch::default()
    });
    let c = w.connector_with(Opts {
        dispatch: Some(dispatch.clone() as Arc<dyn DispatchPort>),
        ..Opts::default()
    });
    let pairing = connect(&c, &w.relay);
    let phone = phone_for(&w.relay, &pairing);
    let since = request_count(&w.relay);
    let id =
        phone.send(json!({ "type": "task.dispatch", "body": { "project": "ALPHA", "key": key } }));
    support::world::wait_for(|| !dispatch.calls.lock().unwrap().is_empty(), "it ran");
    c.sync_now();
    assert_eq!(
        host_changes(&w.relay, since),
        Vec::<(String, String)>::new()
    );
    assert!(phone.store.read_ack(&id).unwrap().is_none());
    assert!(!c.config().processed.contains(&id));
    // 解除：命令重做，回执写出。
    rusqlite::Connection::open(w.dir.join("atm.sqlite"))
        .unwrap()
        .execute("DELETE FROM sync_dirty", [])
        .unwrap();
    c.sync_now();
    let ack = phone.await_ack(&id);
    assert_eq!(ack["ok"], json!(false), "{ack}");
    assert_eq!(ack["error"]["code"], "DISPATCH_TASK_STATE");
    c.stop();
}
