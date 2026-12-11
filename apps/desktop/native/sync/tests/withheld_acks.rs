//! 评审 WI-03 R5-P1-03：命令执行期间项目才变成暂扣、或本进程解除过暂扣时，回执在出口（`outbound::ack`）发出前
//! 再查一次，换成固定的「项目暂扣中」。派单被拒的原因里带着业务行的值（真实派单器会写进任务状态、领取会话），
//! 不能出去。单独一个测试二进制：解除计数是进程级的。

mod support;

use std::sync::Arc;

use atm_sync::dispatch::DispatchPort;
use serde_json::json;
use support::world::{FakeDispatch, Opts, connect, phone_for, world};

fn dispatch_ack(name: &str, during: Box<dyn Fn() + Send + Sync>, db: bool) {
    let w = world(name, &[("PA", "ALPHA", true)]);
    let key = w.seed_task("ALPHA", "已有任务");
    let path = w.dir.join("atm.sqlite");
    let during: Box<dyn Fn() + Send + Sync> = if db {
        Box::new(move || {
            let raw = rusqlite::Connection::open(&path).unwrap();
            raw.execute(
                "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ('PA', 'wic', '\"X\"')",
                [],
            )
            .unwrap();
        })
    } else {
        during
    };
    let dispatch = Arc::new(FakeDispatch {
        reject: Some((
            "DISPATCH_TASK_STATE".into(),
            "任务的状态是 外部状态，已被会话 外部会话 领取".into(),
        )),
        during: Some(during),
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
    assert_eq!(ack["error"]["code"], "PROJECT_WITHHELD", "{ack}");
    let text = ack.to_string();
    assert!(!text.contains("外部") && !text.contains(&key), "{text}");
    c.stop();
}

/// 执行前没暂扣，执行中别的连接提交了外部改库：发出前再查一次，看得到。
#[test]
fn a_project_withheld_during_execution_gets_the_generic_ack() {
    dispatch_ack("ack-held-during", Box::new(|| {}), true);
}

/// 执行中本进程解除过一次暂扣（WI-11 的出口会调 `note_release`）：前后计数不同，按暂扣处理。
#[test]
fn a_release_during_execution_gets_the_generic_ack() {
    dispatch_ack(
        "ack-release-during",
        Box::new(atm_store::sync::note_release),
        false,
    );
}
