//! 应用远端修改之后的派生重算（WI-05 最小，ATM-D-796）：两个世界各是一台电脑（同一个空间、不同 site、项目 PA
//! 在捕获），A 的发件表原样交给 B 的应用器。B 上的进度、复核生效状态、搜索文档要与 A 算出来的一致，与到达顺序
//! 无关。

mod support;

use atm_domain::work::Operation;
use atm_service::memory::{ProgressRequest, RecordRequest};
use atm_service::work::{CreateItem, NewChecklist};
use atm_store::sync::apply::{self, Ctx, Incoming, Report};
use atm_store::sync::outbox;
use support::*;

/// 加入空间（site 各不相同），项目 PA 开 base 与 records。
fn join(w: &World, site: u16) {
    w.exec(&format!(
        "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
           VALUES (1, 'SP', 'pc-00000000000{site}', {site}, '{:016x}', 1, '0000000000000000', 'ACTIVE', '{T0}');
         INSERT INTO sync_scope VALUES ('PA', 'base'), ('PA', 'records');",
        0x5a5a_0000_0000_0000u64 + u64::from(site)
    ));
}

/// 发件表里 `seq > after` 的记录 `(项目, stream, 记录)`，按 seq。
fn sent(w: &World, after: i64) -> Vec<(String, String, Incoming)> {
    let rows: Vec<(String, String, String)> = w
        .svc
        .store()
        .read(|tx| {
            tx.prepare(
                "SELECT project_id, stream, tx_json FROM sync_outbox WHERE seq > ?1 ORDER BY seq",
            )?
            .query_map([after], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()
        })
        .unwrap();
    rows.into_iter()
        .map(|(p, s, j)| {
            let (rec, blocks) = outbox::wire(&j).unwrap();
            let blocks = blocks.into_iter().map(Some).collect();
            (p, s, Incoming { rec, blocks })
        })
        .collect()
}

fn last_seq(w: &World) -> i64 {
    w.count("SELECT coalesce(max(seq), 0) FROM sync_outbox")
}

/// 交给 `to` 的应用器（另开一条注册了钩子的连接；投影函数是进程级的，服务构造时已经装上）。
fn deliver(to: &World, records: &[(String, String, Incoming)]) -> Report {
    let mut c = atm_store::open(&to.dir.join("atm.sqlite")).unwrap();
    let ctx = Ctx::now();
    let tx = c.transaction().unwrap();
    for (p, s, inc) in records {
        apply::receive(&tx, p, s, inc, &ctx).unwrap();
    }
    tx.commit().unwrap();
    apply::apply_ready(&mut c, &ctx).unwrap()
}

/// 派生数据：每个任务的 `(id, status, computed_progress, progress_source)`，与全部搜索文档（不含时间）。
fn derived(w: &World) -> (Vec<String>, Vec<String>) {
    w.svc
        .store()
        .read(|tx| {
            let tasks = tx
                .prepare(
                    "SELECT id || '|' || status || '|' || computed_progress || '|' || progress_source
                       FROM work_items WHERE project_id = 'PA' ORDER BY id",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let docs = tx
                .prepare(
                    "SELECT entity_type || '|' || entity_id || '|' || entity_key || '|' || title || '|' || body
                       FROM search_docs WHERE project_id = 'PA' ORDER BY entity_type, entity_id",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok::<_, rusqlite::Error>((tasks, docs))
        })
        .unwrap()
}

/// 全文索引里能搜到的 `(种类, 编号)`。
fn found(w: &World, phrase: &str) -> Vec<String> {
    let sql = format!(
        "SELECT d.entity_type || ' ' || d.entity_key FROM search_fts f JOIN search_docs d ON d.doc_id = f.rowid
          WHERE search_fts MATCH '\"{phrase}\"' AND d.project_id = 'PA' ORDER BY 1"
    );
    w.svc
        .store()
        .read(|tx| {
            tx.prepare(&sql)?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap()
}

fn child(title: &str, parent: &str) -> CreateItem {
    CreateItem {
        parent_key: Some(parent.into()),
        ..item(title)
    }
}

/// A 上：父任务带两个子任务，一个完成、一个带检查项开工了，另有一条进度与一条记录。
fn work_on_a(a: &World) {
    let parent = a.task("接力的父任务");
    let r = a
        .create_as(
            &agent(),
            Some("S1"),
            vec![
                child("先做完的子任务", &parent),
                CreateItem {
                    checklist: ["第一步", "第二步"]
                        .into_iter()
                        .map(|t| NewChecklist {
                            title: t.into(),
                            evidence_required: false,
                            weight: None,
                        })
                        .collect(),
                    ..child("做到一半的子任务", &parent)
                },
            ],
        )
        .unwrap();
    let done = r.result["items"][0]["key"].as_str().unwrap().to_owned();
    let half = r.result["items"][1]["key"].as_str().unwrap().to_owned();
    a.s1(p(&done, Operation::Complete)).unwrap();
    a.s1(p(&half, Operation::Start)).unwrap();
    a.svc
        .add_progress(
            &agent(),
            &a.target(Some("S1")),
            ProgressRequest::task(&half, "接力进度：数据库迁移写完了"),
        )
        .unwrap();
    a.svc
        .create_record(
            &agent(),
            &a.target(Some("S1")),
            RecordRequest {
                detail: "两台电脑接力时只用一台".into(),
                ..RecordRequest::new("DECISION", "接力决定", "按顺序接力")
            },
        )
        .unwrap();
}

/// 主路径：A 的修改交给 B，B 的进度、搜索文档与 A 逐行相同；正反两种到达顺序结果一样；重复交付什么都不变。
#[test]
fn derived_data_on_the_receiving_machine_matches_the_sender_in_any_arrival_order() {
    let a = world("sync-derive-a");
    let forward = world("sync-derive-b1");
    let reverse = world("sync-derive-b2");
    join(&a, 1);
    join(&forward, 2);
    join(&reverse, 3);
    work_on_a(&a);
    let records = sent(&a, 0);
    assert!(records.len() >= 5, "{}", records.len());

    let r = deliver(&forward, &records);
    assert_eq!((r.staged, r.paused), (0, false), "{r:?}");
    let mut backwards: Vec<_> = records.iter().rev().cloned().collect();
    // 倒序到达：后面的事务先因外键暂存，前面的到了再应用。
    let r = deliver(&reverse, &backwards[..1]);
    assert_eq!(
        r.applied, 0,
        "a later transaction waits for what it refers to"
    );
    let r = deliver(&reverse, &backwards.split_off(1));
    assert_eq!(r.staged, 0, "{r:?}");

    let expected = derived(&a);
    assert!(
        expected.0.iter().any(|t| t.ends_with("|50.0|CHILDREN")),
        "the parent is half done on A: {:?}",
        expected.0
    );
    assert_eq!(derived(&forward), expected);
    assert_eq!(derived(&reverse), expected);
    for w in [&forward, &reverse] {
        assert_eq!(
            found(w, "做到一半"),
            ["PROGRESS ATM-T-0003", "WORK_ITEM ATM-T-0003"]
        );
        assert_eq!(found(w, "数据库迁移"), ["PROGRESS ATM-T-0003"]);
        assert_eq!(found(w, "只用一台"), ["RECORD ATM-D-001"]);
    }

    // 重复交付：已应用的跳过，派生数据不变。
    let r = deliver(&forward, &records);
    assert_eq!(r.applied, 0);
    assert_eq!(derived(&forward), expected);
}

/// 复核生效状态的投影关着（`GATE_PROJECTION`，ATM-D-796）：两台各自离线，A 把任务完成，B 同时在它上面记了一个
/// 阻塞。合并之后两边的原始头都是 A 的 DONE：两边的本机行都保持原始状态 DONE（不投成 VERIFYING），彼此一致，
/// 进度 100；B 记的阻塞照常到了 A。
#[test]
fn a_merged_done_with_an_active_blocker_keeps_its_raw_state_on_both_machines() {
    let a = world("sync-derive-gate-a");
    let b = world("sync-derive-gate-b");
    join(&a, 1);
    join(&b, 2);
    let key = a.task("两边各改一下");
    a.s1(p(&key, Operation::Start)).unwrap();
    let r = deliver(&b, &sent(&a, 0));
    assert_eq!(r.staged, 0, "{r:?}");
    let (a0, b0) = (last_seq(&a), last_seq(&b));
    b.svc
        .add_progress(
            &agent(),
            &b.target(Some("S1")),
            ProgressRequest {
                blocker: Some("等外部接口".into()),
                ..ProgressRequest::task(&key, "卡住了")
            },
        )
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    a.s1(p(&key, Operation::Complete)).unwrap();
    assert_eq!(status(&a, &key), "DONE");

    let r = deliver(&b, &sent(&a, a0));
    assert_eq!(r.staged, 0, "{r:?}");
    let r = deliver(&a, &sent(&b, b0));
    assert_eq!(r.staged, 0, "{r:?}");
    for w in [&a, &b] {
        assert_eq!(status(w, &key), "DONE");
        assert_eq!(w.col(&key, "phase"), "DONE");
        assert_ne!(w.col(&key, "completed_at"), serde_json::Value::Null);
        assert_eq!(w.col(&key, "computed_progress").as_f64(), Some(100.0));
        assert_eq!(
            w.count("SELECT count(*) FROM blockers WHERE project_id = 'PA' AND status = 'ACTIVE'"),
            1
        );
    }
    assert_eq!(derived(&a).0, derived(&b).0);
}
