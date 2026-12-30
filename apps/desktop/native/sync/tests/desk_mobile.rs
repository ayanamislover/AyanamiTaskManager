//! 电脑之间开着同步时手机照常可用（ADR-019 WI-13 最小，ATM-D-796）：手机连的是与它配对的那台电脑的手机空间，
//! 协议不变。两套同步共用一个中继（同一枚 token、同一个应用，前缀 `atm1/` 与 `atm2/` 分开）和同一个 DPAPI 文件。
//!
//! - 手机配对在开启的那台（A）：另一台（B）建的任务带机器段（`PA-S1-T-0001`），出现在手机卡片上；手机对它派单、
//!   在 A 上建任务，回执照常，A 建的任务同步到 B；
//! - 手机配对在加入的那台（B）：加入时从云端拉下来的项目与任务也进 B 的手机快照（评审 min-r1 R1-13）；
//! - 两套同步各开一个密钥存储实例，同时读改写同一个文件不丢条目（评审 min-r1 R1-12）。

mod support;

use std::sync::Arc;
use std::time::Duration;

use atm_domain::work::Operation;
use atm_service::work::{PatchItem, Target};
use atm_sync::desk_admin::{DeskAdmin, DeskAdminOptions};
use atm_sync::dispatch::DispatchPort;
use atm_sync::secrets::{Dpapi, DpapiSecretStore, SecretName};
use serde_json::{Value, json};
use support::world::{
    FakeDispatch, Opts, Phone, RELAY_URL, World, connect, phone_for, user, wait_for, world,
};
use support::{MemoryRelay, TOKEN};

fn manual(w: &World, relay: &MemoryRelay, name: &str) -> DeskAdmin {
    DeskAdmin::new(DeskAdminOptions {
        service: w.service.clone(),
        secrets: DpapiSecretStore::open(&w.dir.join("sync"), Some(Dpapi)),
        transport: Arc::new(relay.clone()),
        app_version: "3.0.0-test".into(),
        device_name: Some(name.into()),
        poll: Some(Duration::from_secs(600)),
        listen: None,
    })
}

/// 手机眼里某个项目的卡片（读不到时为空）。
fn cards(phone: &Phone, code: &str) -> Vec<Value> {
    let Ok(Some(head)) = phone.store.read_head() else {
        return Vec::new();
    };
    let Some(hash) = head["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["code"] == code)
        .and_then(|p| p["h"].as_str())
        .map(str::to_owned)
    else {
        return Vec::new();
    };
    match phone.store.read_project(&hash) {
        Ok(Some(doc)) => doc["tasks"].as_array().cloned().unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn card_with(phone: &Phone, code: &str, title: &str) -> Option<Value> {
    cards(phone, code).into_iter().find(|c| c["title"] == title)
}

fn complete(w: &World, key: &str) {
    let version = w.task("PA", key)["version"].as_i64().unwrap();
    w.service
        .patch_work_items(
            &user(),
            &Target::new("PA", None, format!("complete-{key}")),
            vec![PatchItem::new(key, Operation::Complete).version(version)],
        )
        .unwrap();
}

fn key_of(w: &World, title: &str) -> String {
    w.task_keys("PA")
        .into_iter()
        .find(|k| w.task("PA", k)["title"] == title)
        .unwrap()
}

/// 手机配对在开启同步的那台：另一台建的任务（带机器段的编号）上了手机卡片，派单、建任务、回执照常。
#[test]
fn a_phone_paired_with_the_first_computer_sees_and_dispatches_the_other_computers_work() {
    let a = world("desk-mobile-a", &[("PA", "PA", true)]);
    let b = world("desk-mobile-b", &[]);
    let relay = a.relay.clone();
    let dispatch = Arc::new(FakeDispatch::default());
    let c = a.connector_with(Opts {
        dispatch: Some(dispatch.clone() as Arc<dyn DispatchPort>),
        ..Default::default()
    });
    let pairing = connect(&c, &relay);
    let phone = phone_for(&relay, &pairing);
    a.seed_task("PA", "A 原有的任务");
    wait_for(
        || card_with(&phone, "PA", "A 原有的任务").is_some(),
        "手机看到 A 原有的任务",
    );

    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();

    // B 建任务（机器段 S1），A 拉下来；手机卡片照常带出，编号原样。
    let from_b = b.seed_task("PA", "B 建的任务");
    assert_eq!(from_b, "PA-S1-T-0001");
    db.sync_now(&user()).unwrap();
    assert_eq!(da.sync_now(&user()).unwrap().applied, 1);
    wait_for(
        || card_with(&phone, "PA", "B 建的任务").is_some(),
        "手机看到 B 建的任务",
    );
    let card = card_with(&phone, "PA", "B 建的任务").unwrap();
    assert_eq!(card["key"], from_b);
    assert!(atm_sync_protocol::keys::is_task_key(&from_b));

    // 手机对它派单：A 的派单层拿到同一个编号，回执成功。
    let id =
        phone.send(json!({ "type": "task.dispatch", "body": { "project": "PA", "key": from_b } }));
    let ack = phone.await_ack(&id);
    assert_eq!(ack["ok"], true, "{ack}");
    assert_eq!(ack["result"]["key"], from_b, "{ack}");
    {
        let calls = dispatch.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            (calls[0].0.project.as_str(), calls[0].0.key.as_str()),
            ("PA", from_b.as_str())
        );
    }

    // 手机在 A 上建任务：回执带 A 的编号（原机器，不带机器段），之后同步到 B。
    let id = phone.send(
        json!({ "type": "task.create", "body": { "project": "PA", "title": "手机建的任务" } }),
    );
    let ack = phone.await_ack(&id);
    assert_eq!(ack["ok"], true, "{ack}");
    let created = ack["result"]["key"].as_str().unwrap().to_owned();
    assert_eq!(created, "PA-T-0002");
    da.sync_now(&user()).unwrap();
    db.sync_now(&user()).unwrap();
    assert_eq!(key_of(&b, "手机建的任务"), created);

    // B 做完它自己的任务：A 上的手机卡片跟着变成 DONE。
    complete(&b, &from_b);
    db.sync_now(&user()).unwrap();
    da.sync_now(&user()).unwrap();
    wait_for(
        || card_with(&phone, "PA", "B 建的任务").is_some_and(|c| c["status"] == "DONE"),
        "手机看到 B 做完",
    );

    // 手机同步的密钥条目还在，没被多台电脑同步的写入挤掉。
    let store = DpapiSecretStore::open(&a.dir.join("sync"), Some(Dpapi));
    assert_eq!(store.read(SecretName::RelayToken).as_deref(), Some(TOKEN));
    assert!(store.read(SecretName::SpaceSecret).is_some());
    assert!(store.read(SecretName::DeskSpaceSecret).is_some());
    c.stop();
}

/// 手机配对在加入的那台：加入时从云端拉下来的项目与任务进 B 的手机快照（评审 min-r1 R1-13），之后 A 的修改也到。
#[test]
fn a_phone_paired_with_the_joining_computer_sees_what_the_join_pulled() {
    let a = world("desk-mobile-join-a", &[("PA", "PA", true)]);
    let b = world("desk-mobile-join-b", &[]);
    let relay = a.relay.clone();
    let c = Arc::new(b.connector_with(Opts {
        transport: Some(Arc::new(relay.clone())),
        ..Default::default()
    }));
    let pairing = connect(&c, &relay);
    let phone = phone_for(&relay, &pairing);

    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    // 与宿主同一种接线（`runtime/src/entries.rs` 的 `start_desk`）：同步改了哪个项目，手机快照就重建哪个。
    let phone_sync = c.clone();
    db.on_change(Arc::new(move |code: &str| {
        phone_sync.mark_dirty(Some(code))
    }));
    a.seed_task("PA", "开启之前 A 就有的任务");
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();
    assert_eq!(b.task_keys("PA"), ["PA-T-0001"]);
    wait_for(
        || card_with(&phone, "PA", "开启之前 A 就有的任务").is_some(),
        "B 的手机看到加入时拉下来的任务",
    );

    a.seed_task("PA", "加入之后 A 建的任务");
    da.sync_now(&user()).unwrap();
    db.sync_now(&user()).unwrap();
    wait_for(
        || card_with(&phone, "PA", "加入之后 A 建的任务").is_some(),
        "B 的手机看到 A 之后建的任务",
    );
    c.stop();
}

/// 两套同步各开一个密钥存储实例（宿主里手机连接器与多台电脑管理入口各一个），同时写各自的条目：一个都不丢
/// （评审 min-r1 R1-12）。
#[test]
fn two_secret_stores_on_one_file_never_lose_each_others_writes() {
    let w = world("desk-mobile-secrets", &[]);
    let dir = w.dir.join("sync");
    let phone_side = Arc::new(DpapiSecretStore::open(&dir, Some(Dpapi)));
    let desk_side = Arc::new(DpapiSecretStore::open(&dir, Some(Dpapi)));
    for round in 0..20 {
        let writers = [
            (phone_side.clone(), SecretName::RelayToken),
            (phone_side.clone(), SecretName::SpaceSecret),
            (desk_side.clone(), SecretName::DeskRelayToken),
            (desk_side.clone(), SecretName::DeskSpaceSecret),
        ];
        let threads: Vec<_> = writers
            .into_iter()
            .map(|(store, name)| {
                std::thread::spawn(move || {
                    store
                        .write(name, &format!("{}-{round}", name.as_str()))
                        .unwrap()
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        for name in [
            SecretName::RelayToken,
            SecretName::SpaceSecret,
            SecretName::DeskRelayToken,
            SecretName::DeskSpaceSecret,
        ] {
            assert_eq!(
                desk_side.read(name),
                Some(format!("{}-{round}", name.as_str())),
                "round {round}: {}",
                name.as_str()
            );
        }
        // 退出删机器空间的条目时，手机那边同时在写：手机的条目照样在。
        let remover = {
            let desk_side = desk_side.clone();
            std::thread::spawn(move || desk_side.remove(SecretName::DeskRelayToken).unwrap())
        };
        phone_side
            .write(SecretName::RelayToken, &format!("again-{round}"))
            .unwrap();
        remover.join().unwrap();
        assert_eq!(
            desk_side.read(SecretName::RelayToken),
            Some(format!("again-{round}"))
        );
        assert_eq!(desk_side.read(SecretName::DeskRelayToken), None);
    }
}
