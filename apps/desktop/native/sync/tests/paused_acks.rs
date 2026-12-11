//! 评审 WI-03 R5-P1-03，用户决定 ATM-D-794：命令执行期间同步出站才暂停时，回执在出口（`outbound::ack`）写之前
//! 再查一次，换成固定的「同步已暂停」。派单被拒的原因里带着业务行的值（真实派单器会写进任务状态、领取会话），
//! 不能出去。

mod support;

use std::sync::Arc;

use atm_sync::dispatch::DispatchPort;
use serde_json::json;
use support::world::{FakeDispatch, Opts, connect, phone_for, world};

/// 执行前没暂停；派单执行中，别的连接提交了外部改库（留下标脏），派单器据此拒绝，原因里带着外部值。写回执前
/// 再查一次，看得到暂停。
#[test]
fn sync_paused_during_execution_gets_the_generic_ack() {
    let w = world("ack-paused-during", &[("PA", "ALPHA", true)]);
    let key = w.seed_task("ALPHA", "已有任务");
    let path = w.dir.join("atm.sqlite");
    let dispatch = Arc::new(FakeDispatch {
        reject: Some((
            "DISPATCH_TASK_STATE".into(),
            "任务的状态是 外部状态，已被会话 外部会话 领取".into(),
        )),
        during: Some(Box::new(move || {
            let raw = rusqlite::Connection::open(&path).unwrap();
            raw.execute(
                "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ('PA', 'wic', '\"X\"')",
                [],
            )
            .unwrap();
        })),
        ..FakeDispatch::default()
    });
    let c = w.connector_with(Opts {
        dispatch: Some(dispatch.clone() as Arc<dyn DispatchPort>),
        ..Opts::default()
    });
    let pairing = connect(&c, &w.relay);
    let phone = phone_for(&w.relay, &pairing);
    let id =
        phone.send(json!({ "type": "task.dispatch", "body": { "project": "ALPHA", "key": key } }));
    let ack = phone.await_ack(&id);
    assert_eq!(dispatch.calls.lock().unwrap().len(), 1, "it did run");
    assert_eq!(ack["error"]["code"], "SYNC_PAUSED", "{ack}");
    let text = ack.to_string();
    assert!(!text.contains("外部") && !text.contains(&key), "{text}");
    c.stop();
}
