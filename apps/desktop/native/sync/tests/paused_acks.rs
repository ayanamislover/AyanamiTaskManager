//! 评审 WI-03 R7-P1-01，用户决定 ATM-D-794：命令执行期间同步出站才暂停时，写回执之前出口再查一次，回执不写、
//! 命令不删、不记已处理，命令留着；解除后重做，回执照常（派单靠以命令 ID 为键的请求账本拿回同一次派单）。
//! 派单被拒的原因里带着业务行的值（真实派单器会写进任务状态、领取会话），暂停期间不能出去。

mod support;

use std::sync::Arc;

use atm_sync::dispatch::DispatchPort;
use serde_json::json;
use support::world::{FakeDispatch, Opts, connect, host_changes, phone_for, request_count, world};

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
