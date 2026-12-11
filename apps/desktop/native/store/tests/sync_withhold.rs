//! 暂扣（WI-03 评审 R2、R3；ADR-019 §2.1「直接改库」不同步）：项目里有外部直接改库留下的标脏，本机之后在这个
//! 项目里的写入照常成功，但镜像、闭包、事件一概不发，每个写过的单元留一行标脏；别的项目照常。同一事务多次 flush
//! 时结果只取决于事务末尾。另有 flush 失败的锁存（R2-P2-01）。

mod sync_support;

use atm_store::sync;
use atm_store::sync_hooks;
use rusqlite::Connection;
use serde_json::json;
use std::path::{Path, PathBuf};
use sync_support::*;

/// P1、P2 都开着 base。
fn setup(name: &str) -> (PathBuf, Connection) {
    let db = dir(name).join("atm.sqlite");
    let c = atm_store::open(&db).unwrap();
    seed(&c, "P1", "AAA", 1);
    seed(&c, "P2", "BBB", 2);
    join(&c);
    capture(&c, "P1", &["base"]);
    capture(&c, "P2", &["base"]);
    (db, c)
}

const EVENT: &str = "INSERT INTO events (project_id, seq, id, type, actor_type, actor_id, session_id, aggregate_type, aggregate_id,
                                         correlation_id, payload_json, created_at, op_id)
                     VALUES ('P1', 900, 'E9', 'work.claimed', 'AGENT', 'claude', 'S1', 'WORK_ITEM', 'W2', NULL,
                             '{\"title\":\"external\"}', '2026-12-10T00:00:00.000Z', 'op')";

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

/// 评审 R2 路径一与 R3-P1-01：外部改了 W2 的标题。之后本机在 P1 里的写入——同一单元的另一列、只改另一组
/// （`wis`）、别的任务、带着当前标题的事件——都照常成功，但一概不发：原始状态一字节不动，每个写过的单元留一行
/// 标脏（W2 的 `wic` 已有外部那一行，不再多留）。P2 照常发出。
#[test]
fn an_external_change_holds_back_everything_the_project_writes() {
    let (db, mut c) = setup("withhold-project");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE id = 'W2'",
    );
    let before = raw_state(&c);
    external(
        &db,
        "UPDATE work_items SET title = 'external' WHERE project_id = 'P1' AND id = 'W2'",
    );
    write(
        &mut c,
        "UPDATE work_items SET description = 'own' WHERE project_id = 'P1' AND id = 'W2'",
    );
    write(
        &mut c,
        "UPDATE work_items SET reported_progress = 40 WHERE project_id = 'P1' AND id = 'W2'",
    );
    write(
        &mut c,
        &format!(
            "UPDATE work_items SET title = 'w3' WHERE project_id = 'P1' AND id = 'W3'; {EVENT}"
        ),
    );
    assert_eq!(raw_state(&c), before, "nothing of P1 published");
    let (title, description): (String, String) = c
        .query_row(
            "SELECT title, description FROM work_items WHERE project_id = 'P1' AND id = 'W2'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((title.as_str(), description.as_str()), ("external", "own"));
    assert_eq!(
        held(&c),
        [
            unit("wic", "W2"),
            unit("wis", "W2"),
            unit("wic", "W3"),
            unit("$ev", "E9")
        ]
    );
    assert_eq!(count(&c, "SELECT count(*) FROM sync_dirty"), 4);

    write(
        &mut c,
        "UPDATE work_items SET title = 'p2' WHERE project_id = 'P2' AND id = 'W2'",
    );
    let out = outbox(&c);
    let last = out.last().unwrap();
    assert_eq!(last.project, "P2");
    assert!(op(&last.rec.ops, "wic", &json!("W2")).is_some());
    for o in &out {
        assert!(!o.rec.to_json().to_string().contains("external"));
    }
}

/// 评审 R2 路径二：外部新建 W9，本机让 W1 引用它。W9 不补发，W1 也不发；暂扣列表里有两者。从没发布过的项目
/// 暂扣时连流水位行都不建。
#[test]
fn a_closure_target_created_externally_holds_back_the_project() {
    // P1 从没发布过：暂扣时也不建流水位行，原始状态保持全空。
    let (db, mut c) = setup("withhold-closure");
    let before = raw_state(&c);
    assert!(before.is_empty());
    external(&db, W9);
    write(
        &mut c,
        "UPDATE work_items SET parent_id = 'W9' WHERE project_id = 'P1' AND id = 'W1'",
    );
    assert_eq!(raw_state(&c), before);
    assert_eq!(head(&c, "wic|\"W9\""), None);
    let h = held(&c);
    for u in [unit("wic", "W9"), unit("wis", "W9"), unit("wic", "W1")] {
        assert!(h.contains(&u), "{u:?} in {h:?}");
    }
}

/// 评审 R3-P1-02 的推演：外部先建了 W9；同一事务里第一次 flush 前新建 W8、让 W1 引用 W8、写一条事件，第二次
/// flush 前再让 W8 引用 W9。项目从事务一开始就暂扣，第一次 flush 什么都不发，所以第二次没有要撤回的；提交、重开
/// 连接后，每个写过的单元和事件都在暂扣列表里。
#[test]
fn every_unit_written_in_a_withheld_project_stays_marked_across_flushes() {
    let (db, mut c) = setup("withhold-multi-flush");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE project_id = 'P1' AND id = 'W1'",
    );
    external(&db, W9);
    let before = raw_state(&c);
    {
        let tx = c.transaction().unwrap();
        tx.execute_batch(&format!(
            "INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
               VALUES ('P1', 'W8', 8, 'OBJ', 'TASK', 'w8', 'BACKLOG', 'NORMAL', '{T}', '{T}');
             UPDATE work_items SET parent_id = 'W8' WHERE project_id = 'P1' AND id = 'W1';
             {EVENT}"
        ))
        .unwrap();
        sync::flush(&tx).unwrap();
        assert_eq!(raw_state(&tx), before, "held from the first flush on");
        tx.execute(
            "UPDATE work_items SET parent_id = 'W9' WHERE project_id = 'P1' AND id = 'W8'",
            [],
        )
        .unwrap();
        sync::flush(&tx).unwrap();
        tx.commit().unwrap();
    }
    drop(c);
    let c = atm_store::open(&db).unwrap();
    assert_eq!(raw_state(&c), before);
    let h = held(&c);
    for u in [
        unit("wic", "W1"),
        unit("wic", "W8"),
        unit("wis", "W8"),
        unit("$ev", "E9"),
    ] {
        assert!(h.contains(&u), "{u:?} in {h:?}");
    }
}

/// 同一事务多次 flush 整体重算：第一次 flush 因引用带进来的从没同步过的目标，第二次不再引用时连同它的头版本、
/// 版本元数据、已知一起撤掉；改回原值的单元恢复事务开始时的头版本。原始状态回到事务开始时。
#[test]
fn a_later_flush_drops_what_the_transaction_no_longer_needs() {
    let (_db, mut c) = setup("withhold-reflush");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE project_id = 'P1' AND id = 'W1'",
    );
    let before = raw_state(&c);
    let tx = c.transaction().unwrap();
    tx.execute(
        "UPDATE work_items SET parent_id = 'W2' WHERE project_id = 'P1' AND id = 'W1'",
        [],
    )
    .unwrap();
    sync::flush(&tx).unwrap();
    assert!(head(&tx, "wic|\"W2\"").is_some(), "W2 rode along");
    tx.execute(
        "UPDATE work_items SET parent_id = NULL WHERE project_id = 'P1' AND id = 'W1'",
        [],
    )
    .unwrap();
    sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    assert_eq!(raw_state(&c), before);
    assert!(held(&c).is_empty());
}

/// 评审 R4-P2-01：同一事务里既写暂扣的 P1，又写 P2 与知识库，两次 flush，提交后重开。P1 的单元与事件、知识库
/// （共享范围，R5-P1-01）全部留标脏、一点不发；P2 的单元与事件照常发出，第二次 flush 的重算不撤掉它们；流水位
/// 只有发出的项目才有。
#[test]
fn one_transaction_spanning_a_withheld_project_and_others_keeps_them_apart() {
    let (db, mut c) = setup("withhold-mixed");
    knowledge(&c);
    capture(&c, "", &["kb"]);
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE project_id = 'P2' AND id = 'W1'",
    );
    external(
        &db,
        "UPDATE work_items SET title = 'external' WHERE project_id = 'P1' AND id = 'W2'",
    );
    let n = outbox(&c).len();
    {
        let tx = c.transaction().unwrap();
        tx.execute_batch(&format!(
            "UPDATE work_items SET title = 'p1a' WHERE project_id = 'P1' AND id = 'W3';
             UPDATE work_items SET title = 'p2a' WHERE project_id = 'P2' AND id = 'W2';
             {EVENT};
             {}",
            EVENT
                .replace("'P1', 900, 'E9'", "'P2', 900, 'E8'")
                .replace("external", "p2 event")
        ))
        .unwrap();
        sync::flush(&tx).unwrap();
        tx.execute_batch(
            "UPDATE work_items SET title = 'p1b' WHERE project_id = 'P1' AND id = 'W1';
             UPDATE work_items SET title = 'p2b' WHERE project_id = 'P2' AND id = 'W3';",
        )
        .unwrap();
        sync::touch(&tx, "", "kb", &json!("old")).unwrap();
        sync::flush(&tx).unwrap();
        tx.commit().unwrap();
    }
    drop(c);
    let c = atm_store::open(&db).unwrap();
    let out = outbox(&c);
    let new: Vec<_> = out[n..].iter().collect();
    assert!(new.iter().all(|o| o.project != "P1"), "nothing of P1");
    let p2: Vec<_> = new.iter().filter(|o| o.project == "P2").collect();
    let p2_ops: Vec<_> = p2.iter().flat_map(|o| o.rec.ops.clone()).collect();
    for id in ["W2", "W3"] {
        assert!(op(&p2_ops, "wic", &json!(id)).is_some(), "P2 {id}");
    }
    assert!(p2.iter().any(|o| o.rec.ev.iter().any(|e| e["id"] == "E8")));
    // 知识库是共享范围：有项目暂扣，它就一并暂扣（评审 R5-P1-01）。
    assert!(
        new.iter().all(|o| !o.project.is_empty()),
        "the knowledge base is held too"
    );
    for o in &new {
        let text = o.rec.to_json().to_string();
        assert!(!text.contains("external") && !text.contains("p1a") && !text.contains("p1b"));
    }
    let projects: std::collections::BTreeSet<String> = sync::withheld(&c)
        .unwrap()
        .into_iter()
        .map(|u| u.0)
        .collect();
    assert_eq!(projects.into_iter().collect::<Vec<_>>(), ["", "P1"]);
    let h = held(&c);
    for u in [
        unit("wic", "W2"),
        unit("wic", "W3"),
        unit("wic", "W1"),
        unit("$ev", "E9"),
    ] {
        assert!(h.contains(&u), "{u:?} in {h:?}");
    }
    assert_eq!(
        count(
            &c,
            "SELECT count(*) FROM sync_streams WHERE project_id = 'P1'"
        ),
        0
    );
    let last_p2: i64 = c
        .query_row(
            "SELECT applied_q FROM sync_streams WHERE project_id = 'P2'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(last_p2, p2.last().unwrap().q);
}

/// 评审 R5-P1-01：知识库是共享范围（作者身份、从项目记录提炼的正文、手工复制都能把项目内容带进来），不追踪
/// 来源：只要有任何项目暂扣，知识库的写入就一并暂扣，与作者是谁、有没有 `publishedBy` 无关；没有暂扣项目时照常
/// 发布。暂扣时写过的知识留行，之后即使所有项目的外部行都清掉，知识库也要等用户处理（TODO(WI-11)）。
#[test]
fn any_withheld_project_withholds_the_knowledge_base() {
    let (db, mut c) = setup("withhold-kb");
    knowledge(&c);
    capture(&c, "", &["kb"]);
    // 每次保存是一条新修订（修订不可改），头指向它；`author` 为 None 时没有 `publishedBy`（用户保存）。
    let mut revision = 1;
    let mut save = |c: &mut Connection, author: Option<&str>, body: &str| {
        revision += 1;
        let tx = c.transaction().unwrap();
        let by = match author {
            Some(p) => format!(
                ", '$.publishedBy', json_object('type', 'AGENT', 'agentId', 'claude', 'sessionId', 'S1', 'projectId', '{p}')"
            ),
            None => String::new(),
        };
        tx.execute(
            &format!(
                "INSERT INTO knowledge_revisions (entry_id, revision, revision_id, snapshot)
                 SELECT 'K1', ?1, 'KR' || ?1, json_set(snapshot, '$.revision', ?1, '$.bodyMarkdown', ?2{by})
                 FROM knowledge_revisions WHERE entry_id = 'K1' AND revision = 1"
            ),
            rusqlite::params![revision, body],
        )
        .unwrap();
        tx.execute(
            "UPDATE knowledge_entries SET head_revision = ?1, version = ?1 WHERE id = 'K1'",
            [revision],
        )
        .unwrap();
        sync::touch(&tx, "", "kb", &json!("old")).unwrap();
        sync::flush(&tx).unwrap();
        tx.commit().unwrap();
    };
    save(&mut c, Some("P2"), "clean");
    let last = outbox(&c).pop().unwrap();
    assert_eq!(last.project, "");
    assert!(op(&last.rec.ops, "kb", &json!("old")).is_some());
    external(
        &db,
        "UPDATE records SET summary = 'external' WHERE project_id = 'P1' AND id = 'RA'",
    );
    let before = raw_state(&c);
    // 用户保存（没有作者），正文来自暂扣项目的记录：照样暂扣。
    save(&mut c, None, "external");
    save(&mut c, Some("P2"), "p2 author");
    assert_eq!(raw_state(&c), before);
    assert!(sync::withheld(&c).unwrap().contains(&(
        String::new(),
        "kb".to_string(),
        "\"old\"".to_string()
    )));
    // 项目 P1 的外部行清掉之后，知识库自己的暂扣行还在，仍然暂扣（等用户处理）。
    external(&db, "DELETE FROM sync_dirty WHERE project_id = 'P1'");
    save(&mut c, Some("P2"), "later");
    assert_eq!(raw_state(&c), before);
}

/// 共享范围只有知识库：复制单元里项目表达式不是本行项目 id 的只有 `kb`。新增别的共享范围时这里变红，提醒把它
/// 加进 `capture::run` 的共享范围规则（评审 R5-P1-01）。
#[test]
fn the_knowledge_base_is_the_only_shared_scope() {
    let shared: Vec<&str> = atm_store::sync_schema::UNITS
        .iter()
        .filter(|u| !(u.project.contains("project_id") || u.project == "{r}.id"))
        .map(|u| u.code)
        .collect();
    assert_eq!(shared, ["kb"]);
}

/// 评审 R5-P2-01：事务稳定性保护的直接验证。正常生产路径里，一个项目在事务中不会从「已发布」变成「暂扣」；这里
/// 用测试注入造出这个情形——事务里插一行 P1 的标脏，再从本连接的归属里拿掉它，让它看起来像外部行。flush 报
/// `SYNC_QUARANTINE_CHANGED`，之后的 flush 报 `SYNC_FLUSH_FAILED`，提交被否决；回滚后业务行与同步状态都回到
/// 事务开始时。
#[test]
fn a_project_turning_withheld_mid_transaction_fails_the_transaction() {
    let (_db, mut c) = setup("withhold-changed");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE project_id = 'P1' AND id = 'W1'",
    );
    let before = raw_state(&c);
    {
        let tx = c.transaction().unwrap();
        tx.execute(
            "UPDATE work_items SET title = 't1' WHERE project_id = 'P1' AND id = 'W1'",
            [],
        )
        .unwrap();
        sync::flush(&tx).unwrap();
        tx.execute(
            "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ('P1', 'wic', '\"W2\"')",
            [],
        )
        .unwrap();
        let hooks = sync_hooks::of(&tx).unwrap();
        hooks.take_marks();
        tx.execute(
            "UPDATE work_items SET title = 't2' WHERE project_id = 'P1' AND id = 'W1'",
            [],
        )
        .unwrap();
        let e = sync::flush(&tx).unwrap_err();
        assert_eq!(sync::internal_reason(&e), Some("SYNC_QUARANTINE_CHANGED"));
        let e = sync::flush(&tx).unwrap_err();
        assert_eq!(sync::internal_reason(&e), Some("SYNC_FLUSH_FAILED"));
        let e = tx.commit().unwrap_err();
        assert!(
            matches!(&e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation),
            "{e:?}"
        );
    }
    assert_eq!(raw_state(&c), before);
    let title: String = c
        .query_row(
            "SELECT title FROM work_items WHERE project_id = 'P1' AND id = 'W1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(title, "synced");
    assert_eq!(count(&c, "SELECT count(*) FROM sync_dirty"), 0);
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
