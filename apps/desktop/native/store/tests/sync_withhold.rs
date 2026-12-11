//! 暂扣（WI-03 评审 R2-P1-01；ADR-019 §2.1「直接改库」不同步）：被外部改过的单元，本机之后对它的写入、闭包对它的
//! 补发都不发；依赖它的单元（闭包目标、同一业务行的另一组）一起暂扣；同一事务里多次 flush 结果只取决于事务末尾。
//! 本机写入照常成功。另有 flush 失败的锁存（R2-P2-01）。

mod sync_support;

use atm_store::sync;
use atm_store::sync_hooks;
use rusqlite::Connection;
use serde_json::json;
use std::path::{Path, PathBuf};
use sync_support::*;

fn setup(name: &str) -> (PathBuf, Connection) {
    let db = dir(name).join("atm.sqlite");
    let c = atm_store::open(&db).unwrap();
    seed(&c, "P1", "AAA", 1);
    join(&c);
    capture(&c, "P1", &["base"]);
    (db, c)
}

/// 没注册钩子的连接（外部工具）改库。
fn external(db: &Path, sql: &str) {
    let raw = Connection::open(db).unwrap();
    assert!(sync_hooks::of(&raw).is_none());
    raw.execute_batch(sql).unwrap();
}

const W9: &str = "INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
                  VALUES ('P1', 'W9', 9, 'OBJ', 'TASK', 'external', 'BACKLOG', 'NORMAL', '2026-12-10T00:00:00.000Z', '2026-12-10T00:00:00.000Z')";

fn head(c: &Connection, key: &str) -> Option<String> {
    c.query_row(
        "SELECT rev FROM sync_heads WHERE project_id = 'P1' AND unit_key = ?1",
        [key],
        |r| r.get(0),
    )
    .ok()
}

/// 原始状态（发件表、头版本、版本元数据、已知、M、A、流水位），用来断言「什么都没发生」。
fn raw_state(c: &Connection) -> Vec<String> {
    let mut out = Vec::new();
    for sql in [
        "SELECT ltx || part || tx_json FROM sync_outbox ORDER BY seq",
        "SELECT unit_key || rev || coalesce(mirror_json, '') FROM sync_heads ORDER BY unit_key",
        "SELECT unit_key || rev FROM sync_versions ORDER BY unit_key, rev",
        "SELECT unit_key FROM sync_known ORDER BY unit_key",
        "SELECT unit_key || mirror_json FROM sync_acts ORDER BY unit_key",
        "SELECT unit_key || r FROM sync_rows ORDER BY unit_key",
        "SELECT stream || applied_q FROM sync_streams ORDER BY stream",
    ] {
        let mut st = c.prepare(sql).unwrap();
        let rows = st.query_map([], |r| r.get::<_, String>(0)).unwrap();
        out.extend(rows.map(Result::unwrap));
    }
    out
}

fn held(c: &Connection) -> Vec<(String, String)> {
    sync::withheld(c)
        .unwrap()
        .into_iter()
        .map(|(_, t, id)| (t, id))
        .collect()
}

fn unit(t: &str, id: &str) -> (String, String) {
    (t.to_owned(), format!("\"{id}\""))
}

/// 路径一：外部改了任务标题，本机之后只改同一单元（`wic`）的另一列。整个 `wic` 镜像会带上外部标题，所以这次
/// 写入暂扣：本机写入成功，但不发、头版本不动，`sync_dirty` 只留外部那一行。接收方已有这一行，另一组（`wis`）
/// 照常单独发出，里面没有标题。
#[test]
fn a_later_write_to_an_externally_changed_unit_is_withheld() {
    let (db, mut c) = setup("withhold-same-unit");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE id = 'W2'",
    );
    let before = raw_state(&c);
    let w2 = head(&c, "wic|\"W2\"").unwrap();
    external(&db, "UPDATE work_items SET title = 'raw' WHERE id = 'W2'");
    write(
        &mut c,
        "UPDATE work_items SET description = 'own' WHERE id = 'W2'",
    );
    write(
        &mut c,
        "UPDATE work_items SET title = 'own again' WHERE id = 'W2'",
    );
    assert_eq!(
        raw_state(&c),
        before,
        "nothing published, no raw state moved"
    );
    assert_eq!(head(&c, "wic|\"W2\"").unwrap(), w2);
    let (title, description): (String, String) = c
        .query_row(
            "SELECT title, description FROM work_items WHERE id = 'W2'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((title.as_str(), description.as_str()), ("own again", "own"));
    assert_eq!(held(&c), [unit("wic", "W2")]);
    assert_eq!(
        count(&c, "SELECT count(*) FROM sync_dirty"),
        1,
        "the external mark is evidence enough"
    );

    let n = outbox(&c).len();
    write(
        &mut c,
        "UPDATE work_items SET reported_progress = 40 WHERE id = 'W2'",
    );
    let out = outbox(&c);
    assert_eq!(out.len(), n + 1);
    let ops = &out[n].rec.ops;
    assert!(op(ops, "wis", &json!("W2")).is_some());
    assert!(op(ops, "wic", &json!("W2")).is_none());
    assert!(!out[n].rec.to_json().to_string().contains("raw"));

    // 引用它的单元照常发出：接收方已有 W2，不需要它同时到达。
    write(
        &mut c,
        "UPDATE work_items SET parent_id = 'W2' WHERE id = 'W3'",
    );
    let out = outbox(&c);
    assert_eq!(out.len(), n + 2);
    let ops = &out[n + 1].rec.ops;
    assert!(op(ops, "wic", &json!("W3")).is_some());
    assert!(op(ops, "wic", &json!("W2")).is_none());
    assert!(!out[n + 1].rec.to_json().to_string().contains("raw"));

    // 同一事务里既写了暂扣的 W2、又写了引用它的 W3：W2 接收方已有，W3 照常发出。
    write(
        &mut c,
        "UPDATE work_items SET description = 'own2' WHERE id = 'W2'; UPDATE work_items SET title = 'w3' WHERE id = 'W3'",
    );
    let out = outbox(&c);
    assert_eq!(out.len(), n + 3);
    let ops = &out[n + 2].rec.ops;
    assert!(op(ops, "wic", &json!("W3")).is_some());
    assert!(op(ops, "wic", &json!("W2")).is_none());
}

/// 路径二：外部新建了一个任务，本机让另一个任务引用它。目标从没同步过、内容取自外部写入，不能作为本机新版本
/// 补发；引用它的单元单独发出去，接收方会因为缺父任务一直暂存，所以一起暂扣。不相干的写入照常发出。
#[test]
fn a_closure_target_created_externally_holds_back_what_references_it() {
    let (db, mut c) = setup("withhold-closure");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE id = 'W1'",
    );
    let before = raw_state(&c);
    external(&db, W9);
    write(
        &mut c,
        "UPDATE work_items SET parent_id = 'W9' WHERE id = 'W1'",
    );
    assert_eq!(raw_state(&c), before);
    assert_eq!(head(&c, "wic|\"W9\""), None);
    let h = held(&c);
    for u in [unit("wic", "W9"), unit("wis", "W9"), unit("wic", "W1")] {
        assert!(h.contains(&u), "{u:?} in {h:?}");
    }

    let n = outbox(&c).len();
    write(
        &mut c,
        "UPDATE work_items SET title = 'free' WHERE id = 'W2'",
    );
    let out = outbox(&c);
    assert_eq!(out.len(), n + 1);
    let ops = &out[n].rec.ops;
    assert!(op(ops, "wic", &json!("W2")).is_some());
    assert!(op(ops, "wic", &json!("W9")).is_none());
    assert!(op(ops, "wic", &json!("W1")).is_none());
    assert!(!out[n].rec.to_json().to_string().contains("external"));
}

/// 同一事务多次 flush：第一次发出的单元，第二次改成引用外部新建的行，就整体撤回——发件记录、头版本、版本元数据、
/// 已知集合都回到事务开始时；反过来，第一次暂扣的单元第二次不再依赖它，就照常发出，暂扣时留下的标脏删掉。
#[test]
fn a_later_flush_in_the_same_transaction_can_withdraw_or_release_a_unit() {
    let (db, mut c) = setup("withhold-reflush");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE id = 'W1'",
    );
    external(&db, W9);
    let before = raw_state(&c);
    {
        // W1 有头版本（恢复成事务开始时的头），W2 从没同步过（删掉头、版本元数据与已知）。
        let tx = c.transaction().unwrap();
        tx.execute(
            "UPDATE work_items SET title = 't1' WHERE id IN ('W1', 'W2')",
            [],
        )
        .unwrap();
        sync::flush(&tx).unwrap();
        assert_ne!(
            raw_state(&tx),
            before,
            "the first flush published W1 and W2"
        );
        tx.execute(
            "UPDATE work_items SET parent_id = 'W9' WHERE id IN ('W1', 'W2')",
            [],
        )
        .unwrap();
        sync::flush(&tx).unwrap();
        assert_eq!(raw_state(&tx), before, "the second flush withdrew both");
        tx.commit().unwrap();
    }
    assert_eq!(raw_state(&c), before);
    let h = held(&c);
    assert!(h.contains(&unit("wic", "W1")) && h.contains(&unit("wic", "W2")));

    let (db2, mut c2) = setup("withhold-release");
    write(
        &mut c2,
        "UPDATE work_items SET title = 'synced' WHERE id = 'W1'",
    );
    external(&db2, W9);
    let n = outbox(&c2).len();
    {
        let tx = c2.transaction().unwrap();
        tx.execute(
            "UPDATE work_items SET title = 't2', parent_id = 'W9' WHERE id = 'W1'",
            [],
        )
        .unwrap();
        sync::flush(&tx).unwrap();
        assert_eq!(outbox(&tx).len(), n);
        tx.execute("UPDATE work_items SET parent_id = NULL WHERE id = 'W1'", [])
            .unwrap();
        sync::flush(&tx).unwrap();
        tx.commit().unwrap();
    }
    let out = outbox(&c2);
    assert_eq!(out.len(), n + 1);
    let w1 = op(&out[n].rec.ops, "wic", &json!("W1")).expect("released");
    assert!(format!("{w1:?}").contains("t2"));
    assert!(!held(&c2).contains(&unit("wic", "W1")));
}

/// 同一业务行的各组：接收方还没有这一行时，有一组暂扣就整行暂扣（不发半截，接收方不会因为缺另一组一直暂存）；
/// 接收方已有这一行时，各组分开处理。
#[test]
fn a_new_row_is_never_split_across_withheld_and_sent_groups() {
    let (db, mut c) = setup("withhold-group-new");
    let before = raw_state(&c);
    external(
        &db,
        "UPDATE work_items SET last_evidence_at = 'ext' WHERE id = 'W2'",
    );
    write(
        &mut c,
        "UPDATE work_items SET title = 'own', last_evidence_at = 'own' WHERE id = 'W2'",
    );
    assert_eq!(
        raw_state(&c),
        before,
        "W2 is new to receivers: nothing of it goes"
    );
    let h = held(&c);
    assert!(h.contains(&unit("wia", "W2")));

    let (db, mut c) = setup("withhold-group-known");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE id = 'W2'",
    );
    external(
        &db,
        "UPDATE work_items SET last_evidence_at = 'ext' WHERE id = 'W2'",
    );
    let n = outbox(&c).len();
    write(
        &mut c,
        "UPDATE work_items SET title = 'own', last_evidence_at = 'own' WHERE id = 'W2'",
    );
    let out = outbox(&c);
    assert_eq!(out.len(), n + 1);
    let ops = &out[n].rec.ops;
    assert!(op(ops, "wic", &json!("W2")).is_some());
    assert!(op(ops, "wia", &json!("W2")).is_none());
}

/// 暂扣单元所在项目的本事务事件一起暂扣（事件载荷可能带着暂扣单元的当前值），留一行标脏待处理。
#[test]
fn events_of_a_transaction_with_a_withheld_unit_are_withheld_too() {
    let (db, mut c) = setup("withhold-events");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE id = 'W1'",
    );
    external(&db, W9);
    let before = raw_state(&c);
    write(
        &mut c,
        "UPDATE work_items SET parent_id = 'W9' WHERE id = 'W1';
         INSERT INTO events (project_id, seq, id, type, actor_type, actor_id, session_id, aggregate_type, aggregate_id,
                             correlation_id, payload_json, created_at, op_id)
         VALUES ('P1', 900, 'E9', 'work.moved', 'AGENT', 'claude', 'S1', 'WORK_ITEM', 'W1', NULL, '{\"title\":\"external\"}',
                 '2026-12-10T00:00:00.000Z', 'op')",
    );
    assert_eq!(raw_state(&c), before);
    assert!(held(&c).contains(&unit("$ev", "E9")));
}

/// R2-P2-01：一次 flush 失败后，之后的 flush 一律报错、提交被否决，直到回滚；回滚后一切照常。
#[test]
fn a_failed_flush_latches_until_rollback() {
    let mut c = synced("withhold-latch");
    {
        let tx = c.transaction().unwrap();
        tx.execute_batch(
            "UPDATE work_items SET title = 'x' WHERE id = 'W1'; DELETE FROM sync_space;",
        )
        .unwrap();
        let e = sync::flush(&tx).unwrap_err();
        assert_eq!(sync::internal_reason(&e), Some("SYNC_NO_SPACE"));
        let e = sync::flush(&tx).unwrap_err();
        assert_eq!(sync::internal_reason(&e), Some("SYNC_FLUSH_FAILED"));
        assert!(sync_hooks::of(&tx).unwrap().has_failed());
        let e = tx.commit().unwrap_err();
        assert!(
            matches!(&e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation),
            "{e:?}"
        );
    }
    assert!(outbox(&c).is_empty());
    write(&mut c, "UPDATE work_items SET title = 'y' WHERE id = 'W1'");
    assert_eq!(outbox(&c).len(), 1);
}

/// 投影失败也锁存：捕获已经落库、标志已清，提交仍要被否决。
#[test]
fn a_failing_projector_latches_too() {
    fn boom(_: &Connection, _: &[sync::Touched]) -> rusqlite::Result<bool> {
        Err(rusqlite::Error::InvalidQuery)
    }
    let mut c = synced("withhold-latch-projector");
    sync_hooks::of(&c).unwrap().set_projector(Some(boom));
    let tx = c.transaction().unwrap();
    tx.execute("UPDATE work_items SET title = 'x' WHERE id = 'W1'", [])
        .unwrap();
    assert!(sync::flush(&tx).is_err());
    assert!(
        !sync_hooks::of(&tx).unwrap().is_dirty(),
        "the capture went through"
    );
    let e = sync::flush(&tx).unwrap_err();
    assert_eq!(sync::internal_reason(&e), Some("SYNC_FLUSH_FAILED"));
    let e = tx.commit().unwrap_err();
    assert!(
        matches!(&e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation),
        "{e:?}"
    );
    drop(c);
}
