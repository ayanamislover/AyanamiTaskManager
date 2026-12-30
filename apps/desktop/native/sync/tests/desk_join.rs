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
    admin_polling(w, relay, name, Duration::from_millis(5))
}

/// 轮询间隔给长了：用例自己点「立即同步」，结果确定。
fn manual(w: &World, relay: &MemoryRelay, name: &str) -> DeskAdmin {
    admin_polling(w, relay, name, Duration::from_secs(600))
}

fn admin_polling(w: &World, relay: &MemoryRelay, name: &str, poll: Duration) -> DeskAdmin {
    DeskAdmin::new(DeskAdminOptions {
        service: w.service.clone(),
        secrets: DpapiSecretStore::open(&w.dir.join("sync"), Some(Dpapi)),
        transport: Arc::new(relay.clone()),
        app_version: "3.0.0-test".into(),
        device_name: Some(name.into()),
        poll: Some(poll),
        listen: None,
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

fn puts(relay: &MemoryRelay) -> usize {
    relay
        .state()
        .requests
        .iter()
        .filter(|r| r.method == "PUT")
        .count()
}

fn new_project(w: &World, code: &str, name: &str) {
    let mut r = atm_service::project::CreateProjectRequest::new(name);
    r.code = Some(code.into());
    w.service.create_project(&user(), r).unwrap();
}

fn has_project(w: &World, code: &str) -> bool {
    w.service.ui_project(&user(), code).is_ok()
}

/// 评审 min-r1 R1-3：开启之后在 A 新建的项目，下一轮补齐时自动发布，B 下一轮订阅、拿到它。
#[test]
fn a_project_created_after_enabling_reaches_the_other_computer() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-new-project-a", &[("PA", "PA", true)]);
    let b = world("desk-new-project-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();
    new_project(&a, "NEWP", "开启之后建的项目");
    assert!(!has_project(&b, "NEWP"));
    da.sync_now(&user()).unwrap();
    let r = db.sync_now(&user()).unwrap();
    assert_eq!(r.staged, 0, "{r:?}");
    assert_eq!(
        b.service.ui_project(&user(), "NEWP").unwrap()["name"],
        "开启之后建的项目"
    );
    // 之后各轮不再重复订阅。
    assert_eq!(da.sync_now(&user()).unwrap().subscribed, 0);
    assert_eq!(db.sync_now(&user()).unwrap().subscribed, 0);
}

/// 评审 min-r1 R1-4：开启时项目清单第一次没写成（中继报错），开启照样返回配对码；之后的一轮补写上，B 照常拿到。
/// 出站暂停期间补齐一个请求都不发，解除后下一轮补上。
#[test]
fn a_manifest_that_failed_once_is_written_by_the_next_round() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-manifest-a", &[("PA", "PA", true)]);
    let b = world("desk-manifest-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    relay
        .state()
        .faults
        .push(("PUT", "/m".into(), 503, "INTERNAL".into()));
    let on = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    assert_eq!(on["round"]["ok"], false, "{on}");
    assert!(
        relay.state().faults.is_empty(),
        "the manifest write did fail once"
    );
    // 开启时起的轮询立即跑的那一轮，或这里的立即同步，补写清单。
    da.sync_now(&user()).unwrap();
    db.join(&user(), on["pairingCode"].as_str().unwrap(), None)
        .unwrap();
    db.sync_now(&user()).unwrap();
    assert!(
        has_project(&b, "PA"),
        "the manifest was written by the next round"
    );

    // 暂停期间：建了新项目，补齐不发请求；解除后下一轮补上。
    let db_path = a.dir.join("atm.sqlite");
    rusqlite::Connection::open(&db_path)
        .unwrap()
        .execute(
            "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ('PA', 'wic', '\"X\"')",
            [],
        )
        .unwrap();
    new_project(&a, "LATE", "暂停期间建的项目");
    let before = puts(&relay);
    let r = da.sync_now(&user()).unwrap();
    assert!(r.paused && r.subscribed == 0, "{r:?}");
    assert_eq!(
        puts(&relay),
        before,
        "not a single write request while paused"
    );
    rusqlite::Connection::open(&db_path)
        .unwrap()
        .execute("DELETE FROM sync_dirty", [])
        .unwrap();
    assert_eq!(da.sync_now(&user()).unwrap().subscribed, 1);
    db.sync_now(&user()).unwrap();
    assert!(has_project(&b, "LATE"));
}

/// 跳过的 `代码 原因`，排好序（云端清单的列出顺序不固定）。
fn skipped(joined: &Value) -> Vec<String> {
    let mut out: Vec<String> = joined["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            format!(
                "{} {}",
                s["code"].as_str().unwrap(),
                s["reason"].as_str().unwrap()
            )
        })
        .collect();
    out.sort();
    out
}

fn sync_state(w: &World, project: &str) -> Option<String> {
    w.service
        .store()
        .read(|tx| {
            use rusqlite::OptionalExtension;
            tx.query_row(
                "SELECT state FROM sync_projects WHERE project_id = ?1",
                [project],
                |r| r.get(0),
            )
            .optional()
        })
        .unwrap()
}

fn home_site(w: &World, project: &str) -> Option<i64> {
    w.service
        .store()
        .read(|tx| {
            tx.query_row(
                "SELECT home_site FROM projects WHERE id = ?1",
                [project],
                |r| r.get(0),
            )
        })
        .unwrap()
}

/// 评审 min-r2 重新评估：B 加入之前就有的项目一律只留在本机——同 ID 的非空项目、同 ID 的空项目都一样，原因记
/// `SAME_ID_LOCAL`；本机知识库非空同样不订阅。两边内容原样保留，之后各轮也不发布、不拉取它们。加入之后在 B 上
/// 新建的项目照常到 A。
#[test]
fn joining_keeps_every_project_the_computer_already_had_local() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-same-id-a", &[("PA", "PA", true), ("PE", "PE", true)]);
    let b = world("desk-same-id-b", &[("PA", "PA", true), ("PE", "PE", false)]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    a.seed_task("PA", "A 的任务");
    b.seed_task("PA", "B 本机改过的任务");
    b.service
        .knowledge_save(&user(), note("local-note", "B 本机的笔记"), "op-kb")
        .unwrap();
    a.service
        .knowledge_save(&user(), note("a-note", "A 的笔记"), "op-kb-a")
        .unwrap();
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    let joined = db.join(&user(), &code, None).unwrap();
    assert_eq!(
        skipped(&joined),
        [" KB_NOT_EMPTY", "PA SAME_ID_LOCAL", "PE SAME_ID_LOCAL"],
        "{joined}"
    );
    assert_eq!(joined["projects"], serde_json::json!([]), "{joined}");
    db.sync_now(&user()).unwrap();
    da.sync_now(&user()).unwrap();
    assert_eq!(titles(&b), ["B 本机改过的任务"]);
    assert_eq!(titles(&a), ["A 的任务"]);
    assert_eq!(scalar(&b, "SELECT count(*) FROM sync_outbox"), 0);
    assert_eq!(scalar(&b, "SELECT count(*) FROM sync_scope"), 0);
    for p in ["PA", "PE"] {
        assert_eq!(sync_state(&b, p).as_deref(), Some("DETACHED"));
        assert_eq!(home_site(&b, p), None);
    }
    // 知识库没订阅：A 的笔记没过来，B 的笔记还是那一条。
    assert_eq!(scalar(&b, "SELECT count(*) FROM knowledge_entries"), 1);
    // 加入之后在 B 上新建的项目照常参与同步。
    new_project(&b, "NEWB", "加入之后 B 建的项目");
    db.sync_now(&user()).unwrap();
    da.sync_now(&user()).unwrap();
    assert_eq!(
        a.service.ui_project(&user(), "NEWB").unwrap()["name"],
        "加入之后 B 建的项目"
    );
}

/// 评审 min-r2 R2-1 的完整顺序：A、B 有同 ID 的项目，A 上的任务做完了、B 上的还在做。A 开启同步，项目清单一直
/// 写不上去，A 随后离线；B 这时加入——云端没有这个项目的清单，B 也不能把自己的旧项目当作新项目发布；A 恢复之后
/// 补写清单、上传。两边原有的数据都没有被对方覆盖，也只有 A 是这个项目的原机器。
#[test]
fn a_computer_joining_while_the_manifest_is_missing_still_keeps_its_project_local() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-r2-1-a", &[("PA", "PA", true)]);
    let b = world("desk-r2-1-b", &[("PA", "PA", true)]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let done = a.seed_task("PA", "A 做完的任务");
    patch(&a, &done, Operation::Complete);
    let open = b.seed_task("PA", "B 还在做的任务");
    patch(&b, &open, Operation::Start);
    for _ in 0..20 {
        relay
            .state()
            .faults
            .push(("PUT", "/m".into(), 503, "INTERNAL".into()));
    }
    let on = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    assert_eq!(on["round"]["ok"], false, "{on}");
    da.stop();
    assert!(
        !relay.state().faults.is_empty(),
        "every manifest write of A failed"
    );
    relay.state().faults.clear();

    let joined = db
        .join(&user(), on["pairingCode"].as_str().unwrap(), None)
        .unwrap();
    assert_eq!(joined["projects"], serde_json::json!([]), "{joined}");
    assert_eq!(sync_state(&b, "PA").as_deref(), Some("DETACHED"));

    // A 恢复：补写清单、上传；之后两边各再同步几轮。
    for _ in 0..2 {
        da.sync_now(&user()).unwrap();
        db.sync_now(&user()).unwrap();
    }
    assert_eq!(titles(&a), ["A 做完的任务"]);
    assert_eq!(status_of(&a, "A 做完的任务"), "DONE");
    assert_eq!(titles(&b), ["B 还在做的任务"]);
    assert_eq!(status_of(&b, "B 还在做的任务"), "IN_PROGRESS");
    assert_eq!(
        scalar(
            &b,
            "SELECT count(*) FROM sync_outbox WHERE project_id = 'PA'"
        ),
        0
    );
    assert_eq!(sync_state(&b, "PA").as_deref(), Some("DETACHED"));
    assert_eq!(home_site(&b, "PA"), None, "B never became a home of PA");
    assert!(home_site(&a, "PA").is_some());
}

/// 评审 min-r2 R2-2：还在多台电脑同步里的项目不能永久删除（删了，别的电脑还会把它同步回来）；只留在本机的项目
/// 可以删，删掉之后云端那份同 ID 的项目也不会被补齐重新建出来（墓碑 `internal.purged-project.<id>`）。
#[test]
fn a_synced_project_cannot_be_purged_and_a_purged_one_is_not_rebuilt() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-purge-a", &[("PA", "PA", true), ("PB", "PB", true)]);
    let b = world("desk-purge-b", &[("PB", "PB", true)]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    let joined = db.join(&user(), &code, None).unwrap();
    assert_eq!(joined["projects"], serde_json::json!(["PA"]), "{joined}");
    assert_eq!(skipped(&joined), ["PB SAME_ID_LOCAL"]);
    // 移入垃圾箱（测试世界没有备份目录，走不了生命周期入口，直接改库）。库外的修改留下的标脏与触碰记录会让出站
    // 整体暂停，一并清掉，后面的同步轮次才是真的在跑（下面每轮都断言没暂停）。
    rusqlite::Connection::open(b.dir.join("atm.sqlite"))
        .unwrap()
        .execute_batch("UPDATE projects SET lifecycle = 'TRASHED'; DELETE FROM sync_dirty; DELETE FROM sync_touch;")
        .unwrap();
    let version = |p: &str| {
        scalar(
            &b,
            &format!("SELECT version FROM projects WHERE id = '{p}'"),
        )
    };

    let e = b
        .service
        .purge_project(&user(), "PA", "PA", version("PA"))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::PROJECT_LIFECYCLE_CONFLICT);
    assert_eq!(e.reason, Some("PURGE_DESK_SYNCED"), "{e:?}");
    assert!(e.message.contains("两台电脑上都退出多台电脑同步"), "{e:?}");
    assert!(!e.message.contains("停止同步这个项目"), "{e:?}");
    assert!(has_project(&b, "PA"));

    b.service
        .purge_project(&user(), "PB", "PB", version("PB"))
        .unwrap();
    assert!(!has_project(&b, "PB"));
    for _ in 0..2 {
        da.sync_now(&user()).unwrap();
        let r = db.sync_now(&user()).unwrap();
        assert!(!r.paused, "{r:?}");
    }
    assert!(!has_project(&b, "PB"), "the purged project is not rebuilt");
}

/// 评审 min-r1 R1-7（降级）：在同步空间里、本机却没有同步密钥（恢复过整库备份）时，状态与入口报明确的原因，
/// 不表现得像没开。
#[test]
fn an_active_member_without_its_keys_reports_the_missing_credentials() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-no-keys", &[("PA", "PA", true)]);
    let da = manual(&a, &relay, "台式机");
    da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    da.stop();
    std::fs::remove_file(a.dir.join("sync").join("secrets.dpapi.json")).unwrap();
    let status = da.status(&user()).unwrap();
    assert_eq!(status["enabled"], false);
    assert_eq!(
        status["problem"]["code"], "DESK_CREDENTIALS_MISSING",
        "{status}"
    );
    for r in [da.start().map(|_| ()), da.sync_now(&user()).map(|_| ())] {
        assert!(
            matches!(&r, Err(Failure::Command { code, .. }) if code == "DESK_CREDENTIALS_MISSING"),
            "{r:?}"
        );
    }
}

fn note(slug: &str, title: &str) -> atm_service::knowledge::UserSave {
    atm_service::knowledge::UserSave {
        content: atm_service::knowledge::Content {
            slug: slug.into(),
            title: title.into(),
            summary: "摘要".into(),
            body_markdown: "正文".into(),
            ..Default::default()
        },
        id: None,
        expected_version: 0,
        expected_revision_id: None,
    }
}
