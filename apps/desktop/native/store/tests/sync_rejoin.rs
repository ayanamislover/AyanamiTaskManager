//! 退出之后再来（ADR-021，`atm_store::sync::lifecycle`）：清掉的只是上一个空间的收发记账；重新发布时没改过的条目
//! 沿用原来的版本，改过的才是新版本；取号越过已有的编号。

mod sync_support;

use atm_store::sync::lifecycle::{self, Membership};
use atm_sync_protocol::desk::record::{Body, Op, OpKind};
use rusqlite::Connection;
use serde_json::json;
use sync_support::*;

const NEW_SPACE: &str = "ffffffffffffffffffffffff";

fn member(space: &str, site: u16) -> Membership {
    Membership {
        space_id: space.into(),
        device_id: format!("pc-{site:012x}"),
        site,
        inc: format!("{:016x}", 0xabc0 + u64::from(site)),
    }
}

/// 一个事务：做 `f`、flush、提交。
fn tx<T>(
    c: &mut Connection,
    f: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<T>,
) -> T {
    let tx = c.transaction().unwrap();
    let out = f(&tx).unwrap();
    atm_store::sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    out
}

/// 加入空间并发布 P1、P2 与知识库。
fn enter(c: &mut Connection, space: &str, site: u16) -> bool {
    tx(c, |tx| {
        let kb = lifecycle::join_space(tx, &member(space, site))?;
        for (p, h) in [("P1", "h1"), ("P2", "h2")] {
            lifecycle::subscribe(tx, p, h, Some(site))?;
            lifecycle::publish_existing(tx, p)?;
        }
        lifecycle::subscribe(tx, "", "kb", None)?;
        lifecycle::publish_existing(tx, "")?;
        Ok(kb)
    })
}

/// L 单元的 `(rev, base, 是不是墓碑)`。
fn l(o: &Op) -> (String, Option<String>, bool) {
    match &o.kind {
        OpKind::L { r, b, body, .. } => (
            r.to_string(),
            b.map(|b| b.to_string()),
            matches!(body, Body::Deleted),
        ),
        other => panic!("{other:?}"),
    }
}

/// 发布两次之间：没改过的单元版本号一字不差，退出之后改过的是新版本；都不带 base（收的一方可能第一次见到，带着
/// 它会等上一个小时）。退出之后删掉的关系边以墓碑发出，不会从另一台回来。
#[test]
fn publishing_again_keeps_the_version_of_everything_that_did_not_change() {
    let mut c = world("rejoin-publish");
    write(
        &mut c,
        "INSERT INTO work_item_shelf (project_id, work_item_id, state, source, at)
         VALUES ('P1', 'W2', 'SHELVED', 'USER', 'x')",
    );
    assert!(!enter(&mut c, "0123456789abcdef01234567", 0));
    let first = ops(&c);
    // 在空间里又改过一次：W2 的头版本带着 base。
    write(&mut c, "UPDATE work_items SET title = 'u2' WHERE id = 'W2'");
    let edited = l(op(&ops(&c)[first.len()..], "wic", &json!("W2")).unwrap());
    assert!(edited.1.is_some());

    tx(&mut c, lifecycle::leave);
    write(
        &mut c,
        "UPDATE work_items SET title = 't2', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = 'W1';
         DELETE FROM work_item_relations WHERE project_id = 'P1';
         DELETE FROM work_item_shelf WHERE project_id = 'P1' AND work_item_id = 'W3';",
    );
    let sent = count(&c, "SELECT count(*) FROM sync_outbox");
    let hlc: String = c
        .query_row("SELECT hlc FROM sync_space", [], |r| r.get(0))
        .unwrap();

    assert_eq!(
        tx(&mut c, lifecycle::past),
        Some(("pc-000000000000".into(), 0))
    );
    assert!(enter(&mut c, NEW_SPACE, 0), "the knowledge base was synced");
    let again = outbox(&c);
    assert!(sent > 0 && again.iter().all(|o| o.q as u64 == o.rec.q));
    assert!(
        again.iter().all(|o| o.stream.ends_with("000000000000abc0")),
        "a new stream, nothing of the old space is left"
    );
    let again = ops(&c);
    let p1 = |ops: &[Op], t: &str, id: &str| l(op(ops, t, &json!(id)).unwrap());
    // 没改过的：同一个版本。
    for (t, id) in [("wis", "W1"), ("wic", "W3"), ("prj", "P1"), ("kb", "old")] {
        let (r, b, dead) = p1(&again, t, id);
        assert_eq!((r, dead), (p1(&first, t, id).0, false), "{t} {id}");
        assert_eq!(b, None, "{t} {id}");
    }
    assert_eq!(p1(&again, "wic", "W2"), (edited.0, None, false));
    // 事实同样沿用创建它的版本。
    let fact = |ops: &[Op]| match &op(ops, "pu", &json!("PU1")).unwrap().kind {
        OpKind::A { r, .. } => r.to_string(),
        other => panic!("{other:?}"),
    };
    assert_eq!(fact(&again), fact(&first));
    // 退出之后改的：新版本，比上一个空间里见过的都新。
    let (r, b, _) = p1(&again, "wic", "W1");
    assert!(r > p1(&first, "wic", "W1").0 && r.as_str() > hlc.as_str());
    assert_eq!(b, None);
    let rel = json!(["W1", "W2", "BLOCKS"]);
    let dead: Vec<bool> = again
        .iter()
        .filter(|o| o.t == "rel" && o.id == rel)
        .map(|o| l(o).2)
        .collect();
    assert_eq!(dead, [true, false], "P1's edge is gone, P2's is not");
    // 搁置也一样：拿回来的以墓碑发出，还搁着的按原来的版本。
    assert!(p1(&again, "shf", "W3").2);
    let (r, _, gone) = p1(&again, "shf", "W2");
    assert!(!gone && r == p1(&first, "shf", "W2").0);
    // 之后的普通修改照常带 base。
    write(&mut c, "UPDATE work_items SET title = 'v' WHERE id = 'W3'");
    assert!(
        l(op(&ops(&c)[again.len()..], "wic", &json!("W3")).unwrap())
            .1
            .is_some()
    );
}

/// 退出期间改的，版本的时间是修改的时间，不是重新连上的时间：两边都改过同一处时，后改的胜出，与谁先连上无关。
/// 行上的时间不可信（比原来的版本还早、或在将来）时也不会比原来的旧、比现在新。
#[test]
fn an_edit_made_while_away_carries_the_time_it_was_made() {
    let mut c = world("rejoin-edited");
    enter(&mut c, "0123456789abcdef01234567", 0);
    let first = ops(&c);
    tx(&mut c, lifecycle::leave);
    write(
        &mut c,
        "UPDATE work_items SET title = 'x', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now');
         UPDATE work_items SET updated_at = '2020-01-01T00:00:00.000Z' WHERE id = 'W2';
         UPDATE work_items SET updated_at = '2999-01-01T00:00:00.000Z' WHERE id = 'W3';",
    );
    let edited = count(
        &c,
        "SELECT CAST(round((julianday(updated_at) - 2440587.5) * 86400000.0) AS INTEGER)
           FROM work_items WHERE project_id = 'P1' AND id = 'W1'",
    );
    std::thread::sleep(std::time::Duration::from_millis(50));
    enter(&mut c, NEW_SPACE, 0);
    let now: String = c
        .query_row("SELECT hlc FROM sync_space", [], |r| r.get(0))
        .unwrap();
    let again = ops(&c);
    let rev = |ops: &[Op], id: &str| match &op(ops, "wic", &json!(id)).unwrap().kind {
        OpKind::L { r, .. } => *r,
        other => panic!("{other:?}"),
    };
    let (w1, w2, w3) = (rev(&again, "W1"), rev(&again, "W2"), rev(&again, "W3"));
    assert_eq!(i64::try_from(w1.hlc.physical_ms()).unwrap(), edited);
    assert!(w2 > rev(&first, "W2") && w2.hlc < w1.hlc, "{w2}");
    assert_eq!(w3.hlc.to_string(), now);
}

/// 退出期间记的进展、做的搁置也按当时的时间：另一台在那之后搁置的，不会被晚来的旧进展带回来（4.0 整栈评审 R1-3）。
#[test]
fn work_and_shelving_done_while_away_carry_the_time_they_were_done() {
    let mut c = world("rejoin-shelf");
    enter(&mut c, "0123456789abcdef01234567", 0);
    tx(&mut c, lifecycle::leave);
    write(
        &mut c,
        "INSERT INTO progress_updates (project_id, id, work_item_id, summary, summary_hash, actor, created_at)
           VALUES ('P1', 'AWAY', 'W1', 's', 'h', 'claude', '2026-11-05T00:00:00.000Z');
         INSERT OR REPLACE INTO work_item_shelf (project_id, work_item_id, state, source, at)
           VALUES ('P1', 'W3', 'SHELVED', 'USER', '2026-12-11T00:00:00.000Z');",
    );
    enter(&mut c, NEW_SPACE, 0);
    let ops = ops(&c);
    let ms = |code: &str, id: &str| match &op(&ops, code, &json!(id)).unwrap().kind {
        OpKind::L { r, .. } | OpKind::A { r, .. } => r.hlc.physical_ms(),
        other => panic!("{other:?}"),
    };
    assert_eq!(ms("pu", "AWAY"), 1_793_836_800_000);
    assert_eq!(ms("shf", "W3"), 1_796_947_200_000);
}

/// 上一个空间留下的编号（包括别的电脑的）取号时一律越过，哪怕本机这次换了机器号、或成了项目的原机器。
#[test]
fn numbers_left_from_the_previous_space_are_never_taken_again() {
    let mut c = world("rejoin-numbers");
    enter(&mut c, "0123456789abcdef01234567", 0);
    // 1 号机的条目同步过来过，本机的计数器管不到那一段。
    write(
        &mut c,
        "INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('P1', 'W9', 2000007, 'OBJ', 'TASK', 'theirs', 'BACKLOG', 'NORMAL', '2026-12-10', '2026-12-10')",
    );
    tx(&mut c, lifecycle::leave);
    assert_eq!(tx(&mut c, lifecycle::sites_used), 2);
    // 这次拿到了 1 号。
    let next = |c: &mut Connection, name: &str| {
        tx(c, |tx| {
            atm_store::numbering::next_local_no(tx, "P1", name).map_err(|e| panic!("{e}"))
        })
    };
    tx(&mut c, |tx| {
        lifecycle::join_space(tx, &member(NEW_SPACE, 1))
    });
    assert_eq!(next(&mut c, "work_item"), 2_000_008);
    assert_eq!(
        next(&mut c, "record"),
        2_000_001,
        "no record in that segment"
    );
    // 退出再来，又是 0 号（原机器）：接着原来那一段的最大号，计数器没跟上也一样。
    tx(&mut c, lifecycle::leave);
    write(&mut c, "UPDATE counters SET next_value = 1");
    tx(&mut c, |tx| {
        lifecycle::join_space(tx, &member(NEW_SPACE, 0))
    });
    assert_eq!(next(&mut c, "work_item"), 4);
    assert_eq!(next(&mut c, "record"), 3);
}

/// 时间戳接着上一个空间的走：见过的版本比本机的钟还新（对方的钟快）时，新空间里的修改也不会反而更旧。
#[test]
fn versions_in_the_new_space_are_newer_than_any_seen_before() {
    let mut c = world("rejoin-clock");
    enter(&mut c, "0123456789abcdef01234567", 0);
    tx(&mut c, lifecycle::leave);
    let hlc: String = c
        .query_row("SELECT hlc FROM sync_space", [], |r| r.get(0))
        .unwrap();
    // 高 48 位是毫秒：快一个小时。
    let ahead = format!(
        "{:016x}",
        u64::from_str_radix(&hlc, 16).unwrap() + (3_600_000 << 16)
    );
    c.execute("UPDATE sync_space SET hlc = ?1", [&ahead])
        .unwrap();
    enter(&mut c, NEW_SPACE, 0);
    let sent = ops(&c).len();
    write(&mut c, "UPDATE work_items SET title = 'x' WHERE id = 'W1'");
    let (r, _, _) = l(op(&ops(&c)[sent..], "wic", &json!("W1")).unwrap());
    assert!(r.as_str() > ahead.as_str(), "{r} vs {ahead}");
}

/// 从没同步过的库：没有上一个身份，机器号从 0 起，取号不变。
#[test]
fn a_computer_that_never_synced_starts_from_zero() {
    let mut c = world("rejoin-never");
    assert_eq!(tx(&mut c, lifecycle::past), None);
    assert_eq!(tx(&mut c, lifecycle::sites_used), 0);
    let before = count(&c, "SELECT count(*) FROM counters");
    assert!(!tx(&mut c, |tx| lifecycle::join_space(
        tx,
        &member(NEW_SPACE, 0)
    )));
    assert_eq!(count(&c, "SELECT count(*) FROM counters"), before);
    // 已经在空间里：不能悄悄换掉。
    let t = c.transaction().unwrap();
    assert!(lifecycle::join_space(&t, &member(NEW_SPACE, 0)).is_err());
}

/// 每张 `sync_` 表都归好类：换空间时清掉，或者留下。以后加的表在这里选一边。
#[test]
fn every_sync_table_is_either_of_one_space_or_kept() {
    const KEPT: [&str; 12] = [
        // 条目当初的版本。
        "sync_heads",
        "sync_acts",
        "sync_rows",
        "sync_versions",
        // 给人看的历史。
        "sync_conflicts",
        "sync_conflict_acks",
        "sync_aliases",
        "sync_history_events",
        "sync_excluded_events",
        // 本身就是要换掉的那一行；应用时持有的锁；手机同步的。
        "sync_space",
        "sync_applying",
        "sync_state",
    ];
    let c = world("rejoin-tables");
    let tables: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'sync\\_%' ESCAPE '\\' ORDER BY 1")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let phone = ["sync_processed", "sync_published"];
    let unsorted: Vec<&String> = tables
        .iter()
        .filter(|t| {
            let t = t.as_str();
            !phone.contains(&t) && KEPT.contains(&t) == lifecycle::OF_ONE_SPACE.contains(&t)
        })
        .collect();
    assert!(unsorted.is_empty(), "{unsorted:?}");
}
