//! 设置页「多台电脑」用到的入口（ADR-019 WI-11 最小，ATM-D-796）：开启时复用手机同步保存的中继、状态里给界面的
//! 字段（本机名、中继是否就绪、最近一轮的时间与结果）；库外直接改的下一轮发出，重叠的修改取较新、另一版进冲突记录；
//! 整库恢复之后接着同步；加入的应答丢了能重试、改名后能重新加入（R1-2、R2-4）；退出等界面发起的同步结束（R1-3）。

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use atm_domain::error::ErrorCode;
use atm_domain::work::Operation;
use atm_service::work::{PatchItem, Target};
use atm_sync::desk_admin::{DeskAdmin, DeskAdminOptions, public_error};
use atm_sync::errors::Failure;
use atm_sync::relay::{RelayError, RelayErrorCode};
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
        listen: None,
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
    let full = Failure::Relay(RelayError {
        status: 507,
        code: RelayErrorCode::InsufficientStorage,
        message: format!("full {TOKEN}"),
        retry_after: None,
        current: None,
    });
    let (status, code, message) = public_error(&full);
    assert_eq!((status, code.as_str()), (507, "DESK_QUOTA_FULL"));
    assert!(!message.contains(TOKEN), "{message}");
    // 单独的码：英文界面按码取文案，混进 DESK_RELAY_FAILED 就成了「稍后再试」。
    let cannot = RelayError::local(RelayErrorCode::Unsupported);
    let (status, code, message) = public_error(&Failure::Relay(cannot.clone()));
    assert_eq!((status, code.as_str()), (409, "DESK_RELAY_UNSUPPORTED"));
    assert_eq!(message, cannot.message);
}

fn conflicts_holding(w: &World, needle: &str) -> Vec<String> {
    let needle = needle.to_owned();
    w.service
        .store()
        .read(move |tx| {
            tx.prepare(
                "SELECT source FROM sync_conflicts WHERE instr(coalesce(lost_json, ''), ?1) > 0",
            )?
            .query_map([needle], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
}

/// 两台电脑：A 开启同步，B 加入；A 的项目 PA 里有一个任务（标题「原来的标题」）。返回 `(A, B, 任务键)`。
fn paired(name: &str, relay: &MemoryRelay) -> (World, World, String) {
    let a = world(&format!("{name}-a"), &[("PA", "PA", true)]);
    let b = world(&format!("{name}-b"), &[]);
    let key = a.seed_task("PA", "原来的标题");
    let on = manual(&a, relay, "台式机").enable(&user(), RELAY_URL, TOKEN, None);
    let code = on.unwrap()["pairingCode"].as_str().unwrap().to_owned();
    manual(&b, relay, "笔记本")
        .join(&user(), &code, None)
        .unwrap();
    assert_eq!(title_of(&b, &key), "原来的标题");
    (a, b, key)
}

/// 别的程序直接改库：把 PA 的全部任务改成这个标题。
fn retitle_outside(w: &World, title: &str) {
    rusqlite::Connection::open(w.dir.join("atm.sqlite"))
        .unwrap()
        .execute(
            "UPDATE work_items SET title = ?1 WHERE project_id = 'PA'",
            [title],
        )
        .unwrap();
}

fn retitle(w: &World, key: &str, title: &str) {
    let version = w.task("PA", key)["version"].as_i64().unwrap();
    let target = Target::new("PA", None, format!("op-{key}-{title}"));
    let mut item = PatchItem::new(key, Operation::Edit).version(version);
    item.edit.title = Some(title.into());
    w.service
        .patch_work_items(&user(), &target, vec![item])
        .unwrap();
}

/// 库外直接改的标题：下一轮自己发出去，另一台拿到，再下一轮没有东西可传。中继连不上时它也已经算在待上传里。
#[test]
fn an_outside_edit_goes_out_in_the_next_round() {
    let relay = MemoryRelay::new(false);
    let (a, b, key) = paired("desk-settings-outside", &relay);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    assert_eq!(da.status(&user()).unwrap()["pendingUpload"], 0);
    retitle_outside(&a, "库外改的标题");
    // 还没轮到下一轮：已经不能说「都传上去了」。
    assert_eq!(da.status(&user()).unwrap()["pendingUpload"], 1);
    relay
        .state()
        .faults
        .push(("GET", "roster".into(), 503, "INTERNAL".into()));
    da.sync_now(&user()).unwrap_err();
    assert_eq!(da.status(&user()).unwrap()["pendingUpload"], 1);

    assert_eq!(da.sync_now(&user()).unwrap().uploaded, 1);
    db.sync_now(&user()).unwrap();
    assert_eq!(title_of(&b, &key), "库外改的标题");
    assert_eq!(da.sync_now(&user()).unwrap().uploaded, 0);
}

/// 库外把依赖边原地改到另一个任务上：另一台上旧的那条没了、新的那条有了，两台能开工的任务一样。
#[test]
fn an_outside_edit_that_moves_a_dependency_reaches_the_other_computer() {
    let relay = MemoryRelay::new(false);
    let (a, b, first) = paired("desk-settings-dependency", &relay);
    let (second, third) = (a.seed_task("PA", "第二个"), a.seed_task("PA", "第三个"));
    let target = Target::new("PA", None, "op-depends");
    let mut item = PatchItem::new(&second, Operation::Edit)
        .version(a.task("PA", &second)["version"].as_i64().unwrap());
    item.edit.depends_on = Some(vec![first.clone()]);
    a.service
        .patch_work_items(&user(), &target, vec![item])
        .unwrap();
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let edges = |w: &World| -> Vec<(String, String)> {
        w.service
            .store()
            .read(|tx| {
                tx.prepare(
                    "SELECT s.title, t.title FROM work_item_relations r
                       JOIN work_items s ON s.project_id = r.project_id AND s.id = r.source_id
                       JOIN work_items t ON t.project_id = r.project_id AND t.id = r.target_id
                      WHERE r.relation_type = 'BLOCKS' ORDER BY 1, 2",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()
            })
            .unwrap()
    };
    da.sync_now(&user()).unwrap();
    db.sync_now(&user()).unwrap();
    assert_eq!(edges(&b), [("原来的标题".into(), "第二个".into())]);

    rusqlite::Connection::open(a.dir.join("atm.sqlite"))
        .unwrap()
        .execute_batch(
            "UPDATE work_item_relations SET target_id = (SELECT id FROM work_items WHERE title = '第三个')",
        )
        .unwrap();
    assert_eq!(da.status(&user()).unwrap()["pendingUpload"], 1);
    da.sync_now(&user()).unwrap();
    db.sync_now(&user()).unwrap();
    for w in [&a, &b] {
        assert_eq!(
            edges(w),
            [("原来的标题".into(), "第三个".into())],
            "{third}"
        );
    }
}

/// 一轮正跑着（第一个请求还没答）时库外改了标题，这一轮又拉到另一台对同一个任务的修改：应用之前先收走，两边最终都是
/// 较新的库外那一版，另一台的那一版进冲突记录。
#[test]
fn an_outside_edit_made_during_a_round_is_merged_not_overwritten() {
    let relay = MemoryRelay::new(false);
    let (a, b, key) = paired("desk-settings-during", &relay);
    let faulty = Faulty::new(&relay);
    let (da, db) = (over(&a, &faulty, "台式机"), manual(&b, &relay, "笔记本"));
    describe(&b, &key, "B 写的描述");
    db.sync_now(&user()).unwrap();

    faulty.hold.armed.store(true, Ordering::SeqCst);
    std::thread::scope(|s| {
        let round = s.spawn(|| da.sync_now(&user()));
        faulty.hold.wait_until_entered();
        retitle_outside(&a, "库外改的标题");
        faulty.hold.release();
        assert_eq!(round.join().unwrap().unwrap().applied, 1);
    });
    da.sync_now(&user()).unwrap();
    db.sync_now(&user()).unwrap();
    for w in [&a, &b] {
        assert_eq!(title_of(w, &key), "库外改的标题");
        assert_eq!(conflicts_holding(w, "B 写的描述"), ["MERGE"]);
    }
}

/// 一轮里收到先后两次修改，应用之前库外又改了别的任务：收走之后仍按先后应用。事件的先后决定哪份交接说明是最新的。
#[test]
fn what_arrived_is_applied_in_order_after_an_outside_edit_is_collected() {
    let relay = MemoryRelay::new(false);
    let (a, b, key) = paired("desk-settings-order", &relay);
    let faulty = Faulty::new(&relay);
    let (da, db) = (over(&a, &faulty, "台式机"), manual(&b, &relay, "笔记本"));
    let other = a.seed_task("PA", "另一个任务");
    da.sync_now(&user()).unwrap();
    db.sync_now(&user()).unwrap();
    for title in ["第一次", "第二次"] {
        retitle(&b, &key, title);
        db.sync_now(&user()).unwrap();
    }

    faulty.hold.armed.store(true, Ordering::SeqCst);
    std::thread::scope(|s| {
        let round = s.spawn(|| da.sync_now(&user()));
        faulty.hold.wait_until_entered();
        rusqlite::Connection::open(a.dir.join("atm.sqlite"))
            .unwrap()
            .execute(
                "UPDATE work_items SET title = '库外改的' WHERE title = '另一个任务'",
                [],
            )
            .unwrap();
        faulty.hold.release();
        assert_eq!(round.join().unwrap().unwrap().applied, 2);
    });
    let last_two = |w: &World| {
        w.service
            .store()
            .read(|tx| {
                tx.prepare(
                    "SELECT e.id FROM events e JOIN work_items w ON w.id = e.aggregate_id
                       WHERE w.title = '第二次' ORDER BY e.seq DESC LIMIT 2",
                )?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
    };
    assert_eq!(last_two(&a), last_two(&b));
    assert_eq!(title_of(&a, &key), "第二次");
    assert_eq!(title_of(&a, &other), "库外改的");
}

/// 库退回去过（断电丢了最后几次写入），第一轮只补回来一半就断了网，断着的时候本机又写了东西：本机的写入改走一条新的
/// 流，不会占掉还没补完的那几条的位置，两边最后都齐。
#[test]
fn writing_while_the_lost_records_are_only_half_back_loses_nothing() {
    let relay = MemoryRelay::new(false);
    let (a, b, key) = paired("desk-settings-half", &relay);
    let backup = a.backup();
    let da = manual(&a, &relay, "台式机");
    let batches = |relay: &MemoryRelay| -> Vec<String> {
        let state = relay.state();
        state
            .docs
            .keys()
            .filter(|k| k.contains("/b/"))
            .cloned()
            .collect()
    };
    let second = a.seed_task("PA", "第二个");
    da.sync_now(&user()).unwrap();
    let before = batches(&relay);
    let third = a.seed_task("PA", "第三个");
    da.sync_now(&user()).unwrap();
    let last = batches(&relay);
    let last = last.iter().find(|k| !before.contains(k)).unwrap();
    drop(da);

    let a = a.restore(&backup);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    relay
        .state()
        .faults
        .push(("GET", last.clone(), 503, "INTERNAL".into()));
    da.sync_now(&user()).unwrap_err();
    retitle(&a, &key, "断着网时改的标题");
    for d in [&da, &db, &da] {
        let r = d.sync_now(&user()).unwrap();
        assert_eq!((r.staged, r.failed), (0, 0), "{r:?}");
    }
    for w in [&a, &b] {
        assert_eq!(title_of(w, &key), "断着网时改的标题");
        assert_eq!(title_of(w, &second), "第二个");
        assert_eq!(title_of(w, &third), "第三个");
    }
}

/// 整库恢复之后、第一轮之前又写了东西：不会撞上本机恢复之前已经传上去的那些位置（`DESK_STREAM_TAKEN`），新建的任务也
/// 不会拿到备份之后已经用过的编号，原来的库读不出时也一样。备份之后的任务补回来，恢复之后写的到另一台。
#[test]
fn a_write_between_a_whole_store_recovery_and_the_first_round_loses_nothing() {
    recovered_first_computer(false);
    recovered_first_computer(true);
}

fn recovered_first_computer(damaged: bool) {
    let relay = MemoryRelay::new(false);
    let (a, b, key) = paired(&format!("desk-settings-recover-{damaged}"), &relay);
    let backup = a.whole_backup();
    let later = a.seed_task("PA", "备份之后建的任务");
    manual(&a, &relay, "台式机").sync_now(&user()).unwrap();

    let a = a.recover(&backup, damaged);
    assert_eq!(a.task_keys("PA"), std::slice::from_ref(&key));
    retitle(&a, &key, "恢复之后改的标题");
    let fresh = a.seed_task("PA", "恢复之后建的任务");
    assert_ne!(fresh, later);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    for d in [&da, &db] {
        let r = d.sync_now(&user()).unwrap();
        assert_eq!((r.staged, r.failed), (0, 0), "{r:?}");
    }
    for w in [&a, &b] {
        assert_eq!(title_of(w, &key), "恢复之后改的标题");
        assert_eq!(title_of(w, &later), "备份之后建的任务");
        assert_eq!(title_of(w, &fresh), "恢复之后建的任务");
    }
}

/// 加入的那一台在自己建第一个任务之前做过备份：恢复之后再建，不会拿到已经用过的编号。
#[test]
fn a_recovered_second_computer_does_not_reuse_its_first_number() {
    recovered_second_computer(false);
    recovered_second_computer(true);
}

fn recovered_second_computer(damaged: bool) {
    let relay = MemoryRelay::new(false);
    let (a, b, _) = paired(&format!("desk-settings-recover-b-{damaged}"), &relay);
    let backup = b.whole_backup();
    let first = b.seed_task("PA", "笔记本的第一个");
    manual(&b, &relay, "笔记本").sync_now(&user()).unwrap();

    let b = b.recover(&backup, damaged);
    let next = b.seed_task("PA", "恢复之后的第一个");
    assert_ne!(next, first);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    for d in [&db, &da] {
        let r = d.sync_now(&user()).unwrap();
        assert_eq!((r.staged, r.failed), (0, 0), "{r:?}");
    }
    for w in [&a, &b] {
        assert_eq!(title_of(w, &first), "笔记本的第一个");
        assert_eq!(title_of(w, &next), "恢复之后的第一个");
    }
}

/// 库外删掉了一个同步过的任务，另一台又在它下面建子任务：应用不了的那几条算在「等待中的修改」里，不会一切正常的样子。
#[test]
fn a_record_that_cannot_be_applied_is_counted_as_waiting() {
    let relay = MemoryRelay::new(false);
    let (a, b, key) = paired("desk-settings-stuck", &relay);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    rusqlite::Connection::open(a.dir.join("atm.sqlite"))
        .unwrap()
        .execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM work_items WHERE project_id = 'PA'")
        .unwrap();
    b.seed_under("PA", Some(&key), "子任务");
    db.sync_now(&user()).unwrap();
    let r = da.sync_now(&user()).unwrap();
    assert_eq!((r.applied, r.failed), (0, 1), "{r:?}");
    assert_eq!(r.staged, 1);
    assert_eq!(da.status(&user()).unwrap()["staged"], 1);
}

/// 恢复到换空间之前的备份：库里是旧空间，本机的密钥是新空间的。不能拿新密钥接着用旧空间的账，要说清楚。
#[test]
fn a_backup_from_an_earlier_space_does_not_sync_with_the_keys_of_the_new_one() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-old-space", &[("PA", "PA", true)]);
    let d = manual(&a, &relay, "台式机");
    d.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    let backup = a.backup();
    d.leave(&user()).unwrap();
    d.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    drop(d);
    let a = a.restore(&backup);
    let status = manual(&a, &relay, "台式机").status(&user()).unwrap();
    assert_eq!(status["problem"]["code"], "DESK_CREDENTIALS_MISSING");
    assert_eq!(status["enabled"], false);
}

/// 大项目一段就有几千条，慢电脑平常的写入时限写不完它：照样要落得了库，不能每轮都从头再来。
#[test]
fn a_big_project_reaches_a_slow_computer() {
    let relay = MemoryRelay::new(false);
    let (a, b, _) = paired("desk-settings-big", &relay);
    rusqlite::Connection::open(a.dir.join("atm.sqlite"))
        .unwrap()
        .execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
             INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
             SELECT project_id, printf('01KZZZZZZZZZZZZZZZZZ%06d', i), local_no + i, objective_id, type, title || i, status, priority, created_at, updated_at
               FROM work_items, n WHERE project_id = 'PA'",
        )
        .unwrap();
    manual(&a, &relay, "台式机").sync_now(&user()).unwrap();

    let b = b.slow(Duration::from_millis(200));
    let d = manual(&b, &relay, "笔记本");
    // 别的小写入偶尔也会超过这么短的时限，那一轮重来就好。
    let last = (0..5)
        .map(|_| d.sync_now(&user()))
        .find(|r| matches!(r, Ok(r) if (r.staged, r.failed) == (0, 0)));
    assert!(last.is_some(), "{:?}", d.status(&user()));
    let count = "SELECT count(*) FROM work_items WHERE project_id = 'PA'";
    let there = b
        .service
        .store()
        .read(move |tx| tx.query_row(count, [], |r| r.get::<_, i64>(0)));
    assert_eq!(there.unwrap(), 3001);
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
    /// 等到有一个请求卡在这里。
    fn wait_until_entered(&self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !self.entered.load(Ordering::SeqCst) {
            if std::time::Instant::now() > deadline {
                self.release();
                panic!("no request reached the relay");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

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
        listen: None,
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

/// 两台改了同一个任务：A 库外改了标题，B 随后改了描述（同在 `wic` 单元）并先上传。A 的那一处在它的下一轮发出，是较新的
/// 一版：两边最终都取它，被盖掉的 B 那一版在两边的 `sync_conflicts` 里，没有静默丢失。
#[test]
fn overlapping_edits_keep_the_newer_and_record_the_other_as_a_conflict() {
    let relay = MemoryRelay::new(false);
    let (a, b, key) = paired("desk-settings-r1-1", &relay);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    retitle_outside(&a, "库外改的标题");
    describe(&b, &key, "B 写的描述");
    for d in [&db, &da, &db, &da] {
        d.sync_now(&user()).unwrap();
    }

    let final_of = |w: &World| (title_of(w, &key), description_of(w, &key));
    assert_eq!(final_of(&a), final_of(&b), "both computers agree");
    assert_eq!(
        final_of(&a),
        ("库外改的标题".to_owned(), String::new()),
        "the newer version wins"
    );
    for (w, who) in [(&a, "A"), (&b, "B")] {
        assert_eq!(
            conflicts_holding(w, "B 写的描述"),
            ["MERGE"],
            "{who} keeps B's overwritten version as a merge conflict"
        );
    }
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

/// R2-4：两台电脑的名字相同，第一次加入被名册明确拒绝（同名）；用户改了电脑名再加入，用新名字成功。
#[test]
fn a_join_refused_for_a_taken_name_works_after_renaming() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-r2-4-a", &[("PA", "PA", true)]);
    let b = world("desk-settings-r2-4-b", &[]);
    let da = manual(&a, &relay, "同名电脑");
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        command_code(manual(&b, &relay, "同名电脑").join(&user(), &code, None)),
        "DESK_NAME_TAKEN"
    );
    let renamed = manual(&b, &relay, "改过名的电脑");
    let joined = renamed.join(&user(), &code, None).unwrap();
    assert_eq!(joined["site"], 1, "{joined}");
    assert_eq!(renamed.status(&user()).unwrap()["enabled"], true);
}

/// R1-3：界面点了「立即同步」、网络很慢；这时确认退出，退出要等这一轮结束才返回，返回之后不再有任何请求。
/// 每一处等待都有上限（R2-5）：回归时报红，不会一直挂着。
#[test]
fn leaving_waits_for_a_manual_sync_in_flight() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-settings-r1-3", &[("PA", "PA", true)]);
    let faulty = Faulty::new(&relay);
    let da = Arc::new(over(&a, &faulty, "台式机"));
    da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    da.sync_now(&user()).unwrap();

    faulty.hold.armed.store(true, Ordering::SeqCst);
    let syncing = {
        let da = da.clone();
        std::thread::spawn(move || da.sync_now(&user()))
    };
    faulty.hold.wait_until_entered();
    let (done, left) = std::sync::mpsc::channel();
    let leaving = {
        let da = da.clone();
        std::thread::spawn(move || {
            let r = da.leave(&user());
            let _ = done.send(());
            r
        })
    };
    let early = left.recv_timeout(Duration::from_millis(300));
    faulty.hold.release();
    assert!(
        early.is_err(),
        "leave returned while the manual sync was still on the wire"
    );
    left.recv_timeout(Duration::from_secs(10))
        .expect("leave finishes once the sync is done");
    syncing.join().unwrap().unwrap();
    leaving.join().unwrap().unwrap();
    let after = relay.state().requests.len();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(relay.state().requests.len(), after, "nothing after leaving");
}

/// 云端用量（ADR-019 WI-14 的提前预警）：一轮之后状态带上本机读到的文档数；中继给出上限时一并带上（设置页到 80%
/// 提示提高中继的文档上限），不给（AyanamiCloud）就是 null。
#[test]
fn status_carries_the_cloud_usage_the_relay_reports() {
    for (name, max) in [
        ("desk-settings-usage-max", Some(40)),
        ("desk-settings-usage", None),
    ] {
        let relay = MemoryRelay::new(false);
        relay.state().max_documents = max;
        let a = world(name, &[("PA", "PA", true)]);
        let da = manual(&a, &relay, "台式机");
        assert_eq!(da.status(&user()).unwrap()["cloud"], Value::Null);
        da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
        let cloud = da.status(&user()).unwrap()["cloud"].clone();
        let docs = relay.state().docs.len() as u64;
        let seen = cloud["documents"].as_u64().unwrap();
        assert!(seen > 0 && seen <= docs, "{cloud} / {docs}");
        assert_eq!(
            cloud["maxDocuments"],
            max.map_or(Value::Null, Value::from),
            "{cloud}"
        );
    }
}

/// 用量读不到（应用详情一直 500）：失败也记下时刻，间隔内不再请求，不会每轮都去问（评审 sync-tail R2-2）。
#[test]
fn a_failing_usage_query_is_not_retried_every_round() {
    let relay = MemoryRelay::new(false);
    relay.state().app_detail_fails = true;
    let a = world("desk-settings-usage-fails", &[("PA", "PA", true)]);
    let da = manual(&a, &relay, "台式机");
    da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    da.stop();
    let detail = |relay: &MemoryRelay| {
        relay
            .state()
            .requests
            .iter()
            .filter(|r| r.method == "GET" && r.url.trim_end_matches('/').ends_with("/v1/apps/atm"))
            .count()
    };
    // 停下之后的第一轮换了一个连接器（重新开始计时），记下这时的次数。
    assert!(da.sync_now(&user()).is_ok());
    let asked = detail(&relay);
    assert!(asked >= 1);
    for _ in 0..3 {
        assert!(da.sync_now(&user()).is_ok());
    }
    assert_eq!(detail(&relay), asked, "asked once, then waited");
    assert_eq!(da.status(&user()).unwrap()["cloud"], Value::Null);
}
