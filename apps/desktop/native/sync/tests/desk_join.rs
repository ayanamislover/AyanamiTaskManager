//! 多台电脑的开启、加入、退出（WI-09 最小，ATM-D-796）：同一个进程里两台电脑——两个隔离的库与服务，各自一个
//! 管理入口（DPAPI 存密钥、宿主轮询）——加一个内存中继。A 开启同步拿到配对码；B（本机没有任何项目）加入后拉到
//! A 已有的项目与任务；之后双向接力；B 退出后不再收发。入口全部 USER_ONLY。

mod support;

use std::sync::Arc;
use std::time::Duration;

use atm_domain::error::ErrorCode;
use atm_domain::work::Operation;
use atm_service::work::{PatchItem, Target};
use atm_sync::desk_admin::{DeskAdmin, DeskAdminOptions};
use atm_sync::errors::Failure;
use atm_sync::secrets::{Dpapi, DpapiSecretStore};
use serde_json::Value;
use support::world::{RELAY_URL, World, agent, user, wait_for, world};
use support::{MemoryRelay, TOKEN};

fn admin(w: &World, relay: &MemoryRelay, name: &str) -> DeskAdmin {
    DeskAdmin::new(DeskAdminOptions {
        service: w.service.clone(),
        secrets: DpapiSecretStore::open(&w.dir.join("sync"), Some(Dpapi)),
        transport: Arc::new(relay.clone()),
        app_version: "3.0.0-test".into(),
        device_name: Some(name.into()),
        poll: Some(Duration::from_millis(5)),
    })
}

fn patch(w: &World, key: &str, op: Operation) {
    let version = w.task("PA", key)["version"].as_i64().unwrap();
    let target = Target::new("PA", None, format!("op-{key}-{op:?}"));
    w.service
        .patch_work_items(
            &user(),
            &target,
            vec![PatchItem::new(key, op).version(version)],
        )
        .unwrap();
}

fn titles(w: &World) -> Vec<String> {
    let keys = match w.service.ui_project(&user(), "PA") {
        Ok(_) => w.task_keys("PA"),
        Err(_) => return Vec::new(),
    };
    let mut out: Vec<String> = keys
        .iter()
        .map(|k| w.task("PA", k)["title"].as_str().unwrap().to_owned())
        .collect();
    out.sort();
    out
}

fn status_of(w: &World, title: &str) -> String {
    let key = w
        .task_keys("PA")
        .into_iter()
        .find(|k| w.task("PA", k)["title"] == title)
        .unwrap();
    w.task("PA", &key)["status"].as_str().unwrap().to_owned()
}

fn scalar(w: &World, sql: &str) -> i64 {
    w.service
        .store()
        .read(|tx| tx.query_row(sql, [], |r| r.get::<_, i64>(0)))
        .unwrap()
}

/// 主路径：开启 → 加入拿到首次完整数据 → 双向接力 → 退出后不再收发。
#[test]
fn a_second_computer_joins_relays_work_both_ways_and_leaves() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-join-a", &[("PA", "PA", true)]);
    let b = world("desk-join-b", &[]);
    let (da, db) = (admin(&a, &relay, "台式机"), admin(&b, &relay, "笔记本"));
    let first = a.seed_task("PA", "开启之前就有的任务");
    patch(&a, &first, Operation::Start);

    let on = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    let code = on["pairingCode"].as_str().unwrap().to_owned();
    assert!(code.starts_with("atmd1:"), "{code}");
    assert_eq!(on["projects"], serde_json::json!(["PA"]));
    assert_eq!(on["round"]["ok"], true, "{on}");
    assert_eq!(
        scalar(
            &a,
            "SELECT count(*) FROM sync_outbox WHERE state = 'PENDING'"
        ),
        0
    );

    // B 本机没有任何项目：加入后项目按同 ID、同代码建出，首次完整数据拉下来。
    let joined = db.join(&user(), &code, None).unwrap();
    assert_eq!(joined["projects"], serde_json::json!(["PA"]), "{joined}");
    assert_eq!(joined["round"]["staged"], 0, "{joined}");
    assert_eq!(titles(&b), ["开启之前就有的任务"]);
    assert_eq!(status_of(&b, "开启之前就有的任务"), "IN_PROGRESS");
    assert_eq!(
        b.service.ui_project(&user(), "PA").unwrap()["name"],
        "项目 PA"
    );
    assert!(
        !b.service
            .sync_paused(&atm_sync::snapshot::reader())
            .unwrap()
    );

    // B 接着做完；A 的轮询拿到。A 新建一个；B 的轮询拿到。
    let on_b = b.task_keys("PA")[0].clone();
    patch(&b, &on_b, Operation::Complete);
    wait_for(
        || status_of(&a, "开启之前就有的任务") == "DONE",
        "A 拿到 B 的完成",
    );
    a.seed_task("PA", "A 接着加的任务");
    wait_for(|| titles(&b).len() == 2, "B 拿到 A 新建的任务");
    b.seed_task("PA", "B 加的任务");
    wait_for(|| titles(&a).len() == 3, "A 拿到 B 新建的任务");

    // B 退出：本机数据保留，不再收发。
    db.leave(&user()).unwrap();
    assert_eq!(db.status(&user()).unwrap()["enabled"], false);
    assert_eq!(titles(&b).len(), 3, "local data stays");
    let sent = scalar(&b, "SELECT count(*) FROM sync_outbox");
    b.seed_task("PA", "退出之后 B 建的任务");
    assert_eq!(
        scalar(&b, "SELECT count(*) FROM sync_outbox"),
        sent,
        "not captured any more"
    );
    a.seed_task("PA", "退出之后 A 建的任务");
    da.sync_now(&user()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!titles(&b).iter().any(|t| t == "退出之后 A 建的任务"));
    assert!(matches!(
        db.sync_now(&user()),
        Err(Failure::Command { code, .. }) if code == "DESK_NOT_ENABLED"
    ));
    assert!(!titles(&a).iter().any(|t| t == "退出之后 B 建的任务"));
}

/// 入口都是 USER_ONLY：Agent 调不到，被拒时什么都没写；状态里没有任何秘密。
#[test]
fn agents_cannot_reach_any_entry_and_status_holds_no_secret() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-join-agent", &[("PA", "PA", true)]);
    let da = admin(&a, &relay, "台式机");
    let forbidden = |r: Result<Value, Failure>| match r {
        Err(Failure::Domain(e)) => {
            assert_eq!(e.code, ErrorCode::USER_AUTHORIZATION_REQUIRED, "{e:?}")
        }
        other => panic!("{other:?}"),
    };
    forbidden(da.enable(&agent(), RELAY_URL, TOKEN, None));
    forbidden(da.join(&agent(), "atmd1:x", None));
    forbidden(da.leave(&agent()));
    forbidden(da.status(&agent()));
    forbidden(da.pairing_code(&agent(), None));
    assert!(matches!(da.sync_now(&agent()), Err(Failure::Domain(_))));
    assert_eq!(scalar(&a, "SELECT count(*) FROM sync_space"), 0);
    assert_eq!(relay.state().docs.len(), 0);

    let on = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    let status = da.status(&user()).unwrap().to_string();
    assert!(status.contains(on["spaceId"].as_str().unwrap()));
    for secret in [TOKEN, on["pairingCode"].as_str().unwrap()] {
        assert!(!status.contains(secret), "{status}");
    }
    let again = da.pairing_code(&user(), None).unwrap();
    assert!(again["pairingCode"].as_str().unwrap().starts_with("atmd1:"));
    assert!(matches!(
        da.enable(&user(), RELAY_URL, TOKEN, None),
        Err(Failure::Command { code, .. }) if code == "DESK_ALREADY_JOINED"
    ));
}
