//! 机器空间连接器（WI-07 最小，ATM-D-796）：同一个进程里两台电脑——两个隔离的库与服务，各自加入同一个机器空间
//! （不同 site），项目 PA 在同步——加一个内存中继。A 的修改经中继到 B、B 接着改再回到 A；出站暂停时不上传；重复
//! 拉取什么都不变；上传成功但没来得及记下时，下一轮认下云端已有的批；云端满时报错提示。

mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use atm_domain::work::Operation;
use atm_service::work::{PatchItem, Target};
use atm_sync::desk::{DeskConnector, DeskOptions, QUOTA_FULL};
use atm_sync::errors::Failure;
use atm_sync_protocol::desk::DeskKeys;
use serde_json::Value;
use support::world::{T0, World, user, wait_for, world};
use support::{MemoryRelay, TOKEN};

const SPACE: &str = "0123456789abcdef01234567";
/// 测试用的空间密钥（32 个零字节），不是任何真实凭据。
const SECRET: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// 一台电脑：库里加入机器空间（site 各不相同），项目 PA 开 base 与 records。
fn machine(name: &str, site: u16) -> World {
    let w = world(name, &[("PA", "PA", true)]);
    let sql = format!(
        "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
           VALUES (1, '{SPACE}', 'pc-00000000000{site}', {site}, '{:016x}', 1, '0000000000000000', 'ACTIVE', '{T0}');
         INSERT INTO sync_scope VALUES ('PA', 'base'), ('PA', 'records');",
        0x5a5a_0000_0000_0000u64 + u64::from(site)
    );
    w.service
        .store()
        .write(move |tx| tx.execute_batch(&sql))
        .unwrap();
    w
}

fn connector(w: &World, relay: &MemoryRelay, poll: Duration) -> DeskConnector {
    DeskConnector::new(DeskOptions {
        service: w.service.clone(),
        client: relay.client(TOKEN, None),
        space_id: SPACE.into(),
        keys: DeskKeys::derive(SECRET).unwrap(),
        poll: Some(poll),
        changed: None,
        name: None,
    })
}

const FAST: Duration = Duration::from_millis(5);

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

fn scalar(w: &World, sql: &str) -> i64 {
    w.service
        .store()
        .read(|tx| tx.query_row(sql, [], |r| r.get::<_, i64>(0)))
        .unwrap()
}

/// 全文索引里能搜到的 `(种类, 编号)`。
fn found(w: &World, phrase: &str) -> Vec<String> {
    let sql = format!(
        "SELECT d.entity_type || ' ' || d.entity_key FROM search_fts f JOIN search_docs d ON d.doc_id = f.rowid
          WHERE search_fts MATCH '\"{phrase}\"' AND d.project_id = 'PA' ORDER BY 1"
    );
    w.service
        .store()
        .read(|tx| {
            tx.prepare(&sql)?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap()
}

/// 本机业务与同步记账的样子（比较重复拉取前后）。
fn state(w: &World) -> Vec<String> {
    w.service
        .store()
        .read(|tx| {
            let mut out = Vec::new();
            for sql in [
                "SELECT id || status || computed_progress || version FROM work_items ORDER BY id",
                "SELECT entity_id || title || body FROM search_docs ORDER BY entity_id",
                "SELECT stream || q || state FROM sync_inbox ORDER BY stream, q",
                "SELECT count(*) FROM events",
            ] {
                let rows: Vec<String> = tx
                    .prepare(sql)?
                    .query_map([], |r| {
                        r.get::<_, rusqlite::types::Value>(0)
                            .map(|v| format!("{v:?}"))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                out.extend(rows);
            }
            Ok::<_, rusqlite::Error>(out)
        })
        .unwrap()
}

fn puts(relay: &MemoryRelay) -> usize {
    relay
        .state()
        .requests
        .iter()
        .filter(|r| r.method == "PUT")
        .count()
}

/// 别的连接提交一次外部改库（留下标脏）：同步出站从此暂停（ATM-D-794）。
fn pause(db: &Path) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ('PA', 'wic', '\"X\"')",
            [],
        )
        .unwrap();
}

/// 主路径：A 建任务并开工 → 上传 → B 拉取应用，能看到任务，进度与搜索都对 → B 完成 → A 拿到。
#[test]
fn a_task_started_on_one_computer_is_finished_on_the_other() {
    let relay = MemoryRelay::new(false);
    let a = machine("desk-relay-a", 1);
    let b = machine("desk-relay-b", 2);
    let (ca, cb) = (connector(&a, &relay, FAST), connector(&b, &relay, FAST));
    let key = a.seed_task("PA", "第二台电脑接着做的任务");
    patch(&a, &key, Operation::Start);

    let r = ca.sync_now().unwrap();
    assert!(r.uploaded >= 2 && !r.paused, "{r:?}");
    assert_eq!(
        scalar(
            &a,
            "SELECT count(*) FROM sync_outbox WHERE state = 'PENDING'"
        ),
        0
    );
    assert_eq!(
        ca.sync_now().unwrap().uploaded,
        0,
        "nothing is uploaded twice"
    );

    let r = cb.sync_now().unwrap();
    assert!(
        r.received >= 2 && r.applied == r.received && r.staged == 0 && r.failed == 0,
        "{r:?}"
    );
    let seen = b.task("PA", &key);
    assert_eq!(seen["title"], "第二台电脑接着做的任务");
    assert_eq!(seen["status"], "IN_PROGRESS");
    assert_eq!(found(&b, "接着做"), [format!("WORK_ITEM {key}")]);

    patch(&b, &key, Operation::Complete);
    assert!(cb.sync_now().unwrap().uploaded >= 1);
    let r = ca.sync_now().unwrap();
    assert!(r.applied >= 1 && r.staged == 0, "{r:?}");
    let back = a.task("PA", &key);
    assert_eq!(back["status"], "DONE");
    assert_eq!(back["progress"], Value::from(100.0));
    assert_eq!(ca.last(), Some(Ok(r)));
}

/// 重复拉取：同一个连接器再拉、换一个没有缓存的连接器从头读，什么都不变。上传成功但没来得及记下（发件表又是
/// PENDING）时，下一轮认下云端已有的批，后面的新记录照常接着传，B 一条不缺。
#[test]
fn pulling_again_changes_nothing_and_a_lost_upload_mark_is_recovered() {
    let relay = MemoryRelay::new(false);
    let a = machine("desk-again-a", 1);
    let b = machine("desk-again-b", 2);
    let (ca, cb) = (connector(&a, &relay, FAST), connector(&b, &relay, FAST));
    a.seed_task("PA", "第一个任务");
    ca.sync_now().unwrap();
    // 上一轮写成了批、但标 UPLOADED 那一步丢了。
    a.service
        .store()
        .write(|tx| tx.execute("UPDATE sync_outbox SET state = 'PENDING'", []))
        .unwrap();
    a.seed_task("PA", "第二个任务");
    let r = ca.sync_now().unwrap();
    assert!(r.uploaded >= 2, "{r:?}");
    assert_eq!(
        scalar(
            &a,
            "SELECT count(*) FROM sync_outbox WHERE state = 'PENDING'"
        ),
        0
    );

    let r = cb.sync_now().unwrap();
    assert_eq!((r.staged, r.failed), (0, 0), "{r:?}");
    assert_eq!(b.task_keys("PA").len(), 2);
    let before = state(&b);
    let r = cb.sync_now().unwrap();
    assert_eq!((r.received, r.applied), (0, 0));
    let fresh = connector(&b, &relay, FAST);
    let r = fresh.sync_now().unwrap();
    assert_eq!((r.received, r.applied), (0, 0));
    assert_eq!(state(&b), before);
}

/// 出站整体暂停（库里有未经 ATM 的直接修改）：本轮一个写请求都不发，暂停期间的新任务不出去；拉取照常。
#[test]
fn nothing_is_uploaded_while_outbound_is_paused() {
    let relay = MemoryRelay::new(false);
    let a = machine("desk-paused-a", 1);
    let b = machine("desk-paused-b", 2);
    let (ca, cb) = (connector(&a, &relay, FAST), connector(&b, &relay, FAST));
    a.seed_task("PA", "暂停之前的任务");
    ca.sync_now().unwrap();
    pause(&a.dir.join("atm.sqlite"));
    a.seed_task("PA", "暂停期间的任务");
    let sent = puts(&relay);
    let r = ca.sync_now().unwrap();
    assert!(r.paused && r.uploaded == 0, "{r:?}");
    assert_eq!(puts(&relay), sent, "not a single write request");
    cb.sync_now().unwrap();
    assert_eq!(found(&b, "暂停之前").len(), 1);
    assert!(found(&b, "暂停期间").is_empty());
}

/// 云端满了（507）：本轮报错并给出提示，发件表留着；腾出空间后下一轮照常传上去。
#[test]
fn a_full_relay_is_reported_and_the_upload_resumes_later() {
    let relay = MemoryRelay::new(false);
    let a = machine("desk-full-a", 1);
    let ca = connector(&a, &relay, FAST);
    a.seed_task("PA", "云端满时建的任务");
    relay
        .state()
        .faults
        .push(("PUT", "/b/".into(), 507, "INSUFFICIENT_STORAGE".into()));
    let e = ca.sync_now().unwrap_err();
    assert_eq!(
        e,
        Failure::Command {
            code: "DESK_QUOTA_FULL".into(),
            message: QUOTA_FULL.into()
        }
    );
    assert_eq!(ca.last(), Some(Err(e)));
    assert!(
        scalar(
            &a,
            "SELECT count(*) FROM sync_outbox WHERE state = 'PENDING'"
        ) > 0
    );
    assert!(ca.sync_now().unwrap().uploaded > 0);
}

/// 定时轮询：B 不用手动同步也能拿到 A 的修改；停下时打断等待，在 300 ms 之内返回。
#[test]
fn polling_picks_up_changes_and_stops_promptly() {
    let relay = MemoryRelay::new(false);
    let a = machine("desk-poll-a", 1);
    let b = machine("desk-poll-b", 2);
    let ca = connector(&a, &relay, FAST);
    let cb = connector(&b, &relay, FAST);
    cb.start();
    a.seed_task("PA", "轮询带过来的任务");
    ca.sync_now().unwrap();
    wait_for(|| b.task_keys("PA").len() == 1, "B 轮询拿到 A 的任务");
    cb.stop();

    let slow = connector(&b, &relay, Duration::from_secs(60));
    slow.start();
    wait_for(|| slow.last().is_some(), "第一轮做完");
    let t = Instant::now();
    slow.stop();
    assert!(
        t.elapsed() < Duration::from_millis(300),
        "{:?}",
        t.elapsed()
    );
}
