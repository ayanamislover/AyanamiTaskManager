//! 本机写入的捕获（WI-03；规格 `docs/multi-device-sync.md` §2.3.1、§3.4、§4、§6.1.2～§6.1.5）：
//! 镜像与 rev、base 固定在事务开始、改回原值不发、touch、墓碑、M 与 A 单元、引用闭包、范围（守卫④）、
//! HLC 分配与吸收、多项目与流序号、连接标志与保存点、flush 失败的锁存、直接改库、从未开启同步时什么都不做。

mod sync_support;

use atm_store::sync::{self, Flushed, lifecycle};
use atm_store::sync_hooks;
use atm_store::sync_schema::{Merge, UNITS};
use atm_sync_protocol::desk::ids::{Hlc, Rev};
use atm_sync_protocol::desk::record::{Body, OpKind, Row};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use sync_support::*;

fn head_rev(c: &Connection, project: &str, key: &str) -> Option<String> {
    c.query_row(
        "SELECT rev FROM sync_heads WHERE project_id = ?1 AND unit_key = ?2",
        [project, key],
        |r| r.get(0),
    )
    .ok()
}

fn l(op: &atm_sync_protocol::desk::record::Op) -> (Rev, Option<Rev>, Option<Rev>, &Body) {
    match &op.kind {
        OpKind::L { r, b, cr, body } => (*r, *b, *cr, body),
        other => panic!("not L: {other:?}"),
    }
}

fn mirror(op: &atm_sync_protocol::desk::record::Op) -> &serde_json::Map<String, Value> {
    match l(op).3 {
        Body::Mirror(m) => m,
        other => panic!("not inline: {other:?}"),
    }
}

// ---------- 从未开启同步 ----------

#[test]
fn an_unsynced_database_captures_nothing_and_keeps_no_state() {
    // 空间都没加入：所有复制表照写，flush 什么都不做、不建本事务状态。
    let mut c = world("off");
    let tx = c.transaction().unwrap();
    tx.execute_batch(
        "UPDATE work_items SET title = 'x', status = 'DONE', last_evidence_at = 'z' WHERE id = 'W1';
         DELETE FROM work_item_relations;
         UPDATE knowledge_entries SET archived = 1;
         UPDATE projects SET name = 'm';",
    )
    .unwrap();
    assert_eq!(sync::flush(&tx).unwrap(), Flushed::default());
    let hooks = sync_hooks::of(&tx).unwrap();
    assert!(
        !hooks.has_tx_state(),
        "no transaction state on the fast path"
    );
    assert_eq!(sync::tx_hlc(&tx).unwrap(), None, "no space, no hlc");
    tx.commit().unwrap();
    // 加入了空间但项目没开范围：同样什么都不写。
    join(&c);
    write(&mut c, "UPDATE work_items SET title = 'y' WHERE id = 'W1'");
    for t in [
        "sync_dirty",
        "sync_outbox",
        "sync_heads",
        "sync_versions",
        "sync_known",
        "sync_rows",
        "sync_acts",
        "sync_streams",
    ] {
        assert_eq!(count(&c, &format!("SELECT count(*) FROM {t}")), 0, "{t}");
    }
}

// ---------- L 单元：镜像、rev、闭包 ----------

#[test]
fn a_captured_write_becomes_a_record_with_its_mirror_and_closure() {
    let mut c = synced("basic");
    write(&mut c, "UPDATE work_items SET title = 'x' WHERE id = 'W1'");
    let out = outbox(&c);
    assert_eq!(out.len(), 1);
    let o = &out[0];
    assert_eq!(
        (o.project.as_str(), o.part, o.q),
        ("P1", 0, 1),
        "first q of the stream"
    );
    assert_eq!(o.stream, format!("{:04}.{INC}", SITE));
    assert_eq!(o.time_source, "LOCAL");
    assert_eq!((o.rec.q, o.rec.part, o.rec.parts, o.rec.pv), (1, 0, 1, 1));
    assert_eq!(o.rec.ltx, o.ltx);
    assert!(o.rec.ev.is_empty() && o.rec.crit.is_empty());
    let space_hlc: String = c
        .query_row("SELECT hlc FROM sync_space", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        o.rec.hlc.to_string(),
        space_hlc,
        "the record carries the allocated hlc"
    );

    let ops = &o.rec.ops;
    let w1 = op(ops, "wic", &json!("W1")).expect("wic W1");
    let (r, b, cr, _) = l(w1);
    assert_eq!((r.hlc, r.site), (o.rec.hlc, SITE));
    assert_eq!(b, None, "never published: base is null");
    assert_eq!(
        cr,
        Some(r),
        "numbered unit: first version is its creation rev"
    );
    assert_eq!(mirror(w1)["title"], json!("x"));
    assert!(!w1.fw, "own write");
    // 引用闭包：从没同步过的目标作为本机新版本一起发出；wic 带上它的 wis。
    for (t, id) in [
        ("wis", json!("W1")),
        ("obj", json!("OBJ")),
        ("ms", json!("MS")),
        ("agt", json!("claude")),
        ("ses", json!("S1")),
    ] {
        let x = op(ops, t, &id).unwrap_or_else(|| panic!("closure {t} {id}"));
        assert!(!x.fw, "{t}: no head yet, so it is a new local version");
    }
    assert_eq!(
        mirror(op(ops, "ses", &json!("S1")).unwrap())["origin_site"],
        json!(SITE),
        "a local session carries this machine's site"
    );
    assert!(
        op(ops, "wic", &json!("W2")).is_none(),
        "W2 is not referenced"
    );
    // 原始状态：头版本、版本元数据、sync_known、流水位；sync_dirty 已清空。
    assert_eq!(
        head_rev(&c, "P1", "wic|\"W1\"").as_deref(),
        Some(r.to_string().as_str())
    );
    assert_eq!(
        count(
            &c,
            "SELECT count(*) FROM sync_versions WHERE unit_key = 'wic|\"W1\"'"
        ),
        1
    );
    assert_eq!(
        count(&c, "SELECT count(*) FROM sync_known"),
        ops.len() as i64
    );
    assert_eq!(count(&c, "SELECT count(*) FROM sync_dirty"), 0);
    assert_eq!(
        count(
            &c,
            "SELECT applied_q FROM sync_streams WHERE project_id = 'P1'"
        ),
        1
    );

    // 第二次写：目标都已知，只发 W1，base 是上一版。
    write(&mut c, "UPDATE work_items SET title = 'y' WHERE id = 'W1'");
    let out = outbox(&c);
    assert_eq!(out.len(), 2);
    assert_eq!(out[1].q, 2, "q is contiguous in the stream");
    assert_eq!(out[1].rec.ops.len(), 1);
    let (r2, b2, cr2, _) = l(&out[1].rec.ops[0]);
    assert_eq!(b2, Some(r));
    assert_eq!(cr2, Some(r), "cr never changes");
    assert!(r2 > r, "a later local write has a larger rev");
    assert_eq!(
        count(
            &c,
            "SELECT applied_q FROM sync_streams WHERE project_id = 'P1'"
        ),
        2
    );
}

#[test]
fn base_is_fixed_at_transaction_start_and_a_reverted_change_is_not_sent() {
    let mut c = synced("revert");
    write(&mut c, "UPDATE work_items SET title = 'x' WHERE id = 'W1'");
    let before = head_rev(&c, "P1", "wic|\"W1\"").unwrap();
    let n = outbox(&c).len();
    {
        let tx = c.transaction().unwrap();
        tx.execute("UPDATE work_items SET title = 'y' WHERE id = 'W1'", [])
            .unwrap();
        sync::flush(&tx).unwrap();
        tx.execute("UPDATE work_items SET title = 'z' WHERE id = 'W1'", [])
            .unwrap();
        sync::flush(&tx).unwrap();
        // 同一事务里改两次：只发最终版本，b 是事务开始前的头。
        let ops = ops(&tx);
        let last = ops.last().unwrap();
        assert_eq!(mirror(last)["title"], json!("z"));
        assert_eq!(l(last).1.map(|b| b.to_string()), Some(before.clone()));
        assert_eq!(
            count(
                &tx,
                "SELECT count(*) FROM sync_versions WHERE unit_key = 'wic|\"W1\"'"
            ),
            2,
            "the intermediate version is not kept"
        );
        // 改回原值：恢复事务开始时的头版本，记录也撤掉。
        tx.execute("UPDATE work_items SET title = 'x' WHERE id = 'W1'", [])
            .unwrap();
        sync::flush(&tx).unwrap();
        assert_eq!(head_rev(&tx, "P1", "wic|\"W1\"").unwrap(), before);
        assert_eq!(
            outbox(&tx).len(),
            n,
            "nothing left to send for this transaction"
        );
        assert_eq!(
            count(
                &tx,
                "SELECT count(*) FROM sync_versions WHERE unit_key = 'wic|\"W1\"'"
            ),
            1
        );
        tx.commit().unwrap();
    }
    assert_eq!(outbox(&c).len(), n);
}

#[test]
fn touch_sends_an_unchanged_unit_with_a_newer_rev() {
    let mut c = synced("touch");
    write(
        &mut c,
        "UPDATE checklist_items SET title = 'c2' WHERE id = 'CK1'",
    );
    let before = Rev::parse(&head_rev(&c, "P1", "ck|\"CK1\"").unwrap()).unwrap();
    let tx = c.transaction().unwrap();
    sync::touch(&tx, "P1", "ck", &json!("CK1")).unwrap();
    sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    let last = outbox(&c).pop().unwrap();
    let ck = op(&last.rec.ops, "ck", &json!("CK1")).unwrap();
    let (r, b, _, _) = l(ck);
    assert_eq!(b, Some(before));
    assert_eq!(r.digest, before.digest, "same content");
    assert!(r > before, "newer version");
    // 范围没开的单元 touch 不了。
    let tx = c.transaction().unwrap();
    sync::touch(&tx, "P1", "rec", &json!("R1")).unwrap();
    assert_eq!(count(&tx, "SELECT count(*) FROM sync_dirty"), 0);
}

#[test]
fn a_deleted_relation_becomes_a_tombstone() {
    let mut c = synced("tombstone");
    write(
        &mut c,
        "INSERT INTO work_item_relations (project_id, source_id, target_id, relation_type, created_at)
         VALUES ('P1', 'W2', 'W3', 'BLOCKS', 't')",
    );
    let id = json!(["W2", "W3", "BLOCKS"]);
    let key = "rel|[\"W2\",\"W3\",\"BLOCKS\"]";
    let first = Rev::parse(&head_rev(&c, "P1", key).unwrap()).unwrap();
    write(
        &mut c,
        "DELETE FROM work_item_relations WHERE source_id = 'W2' AND target_id = 'W3'",
    );
    let last = outbox(&c).pop().unwrap();
    let rel = op(&last.rec.ops, "rel", &id).unwrap();
    let (r, b, cr, body) = l(rel);
    assert_eq!(body, &Body::Deleted);
    assert_eq!((b, cr), (Some(first), None));
    assert_eq!(
        r.digest,
        atm_sync_protocol::desk::units::unit_digest("rel", &id, None).unwrap()
    );
    let (deleted, m): (bool, Option<String>) = c
        .query_row(
            "SELECT deleted, mirror_json FROM sync_heads WHERE unit_key = ?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(deleted && m.is_none());
}

// ---------- M 与 A ----------

#[test]
fn activity_columns_take_the_maximum_and_facts_keep_their_creation_rev() {
    let mut c = synced("m-and-a");
    write(
        &mut c,
        "UPDATE work_items SET last_evidence_at = 'b' WHERE id = 'W1'",
    );
    write(
        &mut c,
        "UPDATE work_items SET last_evidence_at = 'a' WHERE id = 'W1'",
    );
    let ops = ops(&c);
    let wia: Vec<_> = ops.iter().filter(|o| o.t == "wia").collect();
    assert_eq!(wia.len(), 2);
    match &wia[1].kind {
        OpKind::M { m } => assert_eq!(m, json!({"last_evidence_at": "a"}).as_object().unwrap()),
        other => panic!("{other:?}"),
    }
    let acts: String = c
        .query_row("SELECT mirror_json FROM sync_acts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(acts, r#"{"last_evidence_at":"b"}"#, "column maximum");

    write(
        &mut c,
        "INSERT INTO progress_updates (project_id, id, work_item_id, summary, summary_hash, actor, created_at)
         VALUES ('P1', 'PU2', 'W2', 'p', 'h', 'claude', 't')",
    );
    let last = outbox(&c).pop().unwrap();
    let pu = op(&last.rec.ops, "pu", &json!("PU2")).unwrap();
    let OpKind::A {
        r,
        row: Row::Inline(a),
    } = &pu.kind
    else {
        panic!("{pu:?}")
    };
    let cols: BTreeSet<&str> = a.keys().map(String::as_str).collect();
    let want: BTreeSet<&str> = UNITS
        .iter()
        .find(|u| u.code == "pu")
        .unwrap()
        .columns
        .iter()
        .copied()
        .collect();
    assert_eq!(cols, want);
    let stored: String = c
        .query_row(
            "SELECT r FROM sync_rows WHERE unit_key = 'pu|\"PU2\"'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored, r.to_string());
    // 闭包：pu 引用的任务 W2 从没同步过，一起发出。
    assert!(op(&last.rec.ops, "wic", &json!("W2")).is_some());
}

// ---------- 守卫②（捕获侧）：镜像正好是复制列 ----------

#[test]
fn every_unit_mirror_is_exactly_its_replicated_columns() {
    let mut c = synced("mirror-columns");
    capture(&c, "P1", &["records", "sessions"]);
    capture(&c, "", &["kb"]);
    let tx = c.transaction().unwrap();
    let ids: &[(&str, &str, Value)] = &[
        ("P1", "prj", json!("P1")),
        ("P1", "obj", json!("OBJ")),
        ("P1", "ms", json!("MS")),
        ("P1", "wic", json!("W1")),
        ("P1", "wis", json!("W1")),
        ("P1", "ck", json!("CK1")),
        ("P1", "rel", json!(["W1", "W2", "BLOCKS"])),
        ("P1", "shf", json!("W3")),
        ("P1", "blk", json!("B1")),
        ("P1", "rrn", json!("RR1")),
        ("P1", "rsn", json!("RS1")),
        ("P1", "rec", json!("R1")),
        ("P1", "agt", json!("claude")),
        ("P1", "ses", json!("S1")),
        ("P1", "sesx", json!("S1")),
        ("P1", "ho", json!("HO1")),
        ("P1", "pup", json!("PUP1")),
        ("", "kb", json!("old")),
    ];
    for (p, t, id) in ids {
        sync::touch(&tx, p, t, id).unwrap();
    }
    // A 与 M 单元没有 touch 的意义（只增、取最大），直接标脏。
    tx.execute_batch(
        "INSERT INTO sync_dirty VALUES ('P1', 'pu', '\"PU1\"'), ('P1', 'rr', '\"RR1\"'), ('P1', 'rs', '\"RS1\"');
         UPDATE work_items SET ever_claimed_at = 'x' WHERE id = 'W1';",
    )
    .unwrap();
    sync::flush(&tx).unwrap();
    let ops = ops(&tx);
    let mut seen = BTreeSet::new();
    for o in &ops {
        let u = UNITS.iter().find(|u| u.code == o.t).unwrap();
        let keys: BTreeSet<&str> = match &o.kind {
            OpKind::L {
                body: Body::Mirror(m),
                ..
            } => m.keys().map(String::as_str).collect(),
            OpKind::A {
                row: Row::Inline(a),
                ..
            } => a.keys().map(String::as_str).collect(),
            OpKind::M { m } => m.keys().map(String::as_str).collect(),
            other => panic!("{other:?}"),
        };
        let want: BTreeSet<&str> = if u.code == "kb" {
            ["snapshot", "archived"].into()
        } else {
            u.columns.iter().copied().collect()
        };
        match u.merge {
            Merge::M => assert!(keys.is_subset(&want), "{}: {keys:?}", u.code),
            _ => assert_eq!(keys, want, "{} mirror columns", u.code),
        }
        seen.insert(o.t.as_str());
    }
    let all: BTreeSet<&str> = UNITS
        .iter()
        .map(|u| u.code)
        .filter(|c| *c != "$ev")
        .collect();
    assert_eq!(seen, all, "every unit was captured");
    // 知识：snapshot 去掉本机修订字段、加 origin_id。
    let kb = op(&ops, "kb", &json!("old")).unwrap();
    assert_eq!(
        Value::Object(mirror(kb).clone()),
        json!({"archived": 0, "snapshot": {"title": "T", "weight": 1.0, "origin_id": "K1"}})
    );
    // REAL 列是数字。
    assert_eq!(
        mirror(op(&ops, "ck", &json!("CK1")).unwrap())["weight"],
        json!(1.5)
    );
    // 不复制的列变了不产生 op。
    let n = ops.len();
    tx.execute_batch(
        "UPDATE work_items SET version = version + 1, updated_at = 'u', computed_progress = 3 WHERE id = 'W1';
         UPDATE agent_sessions SET heartbeat_at = 'h', git_head = 'g', connection_state = 'CLOSED' WHERE id = 'S1';",
    )
    .unwrap();
    sync::flush(&tx).unwrap();
    assert_eq!(sync_support::ops(&tx).len(), n);
}

// ---------- 守卫④：范围关闭时不进发件表 ----------

#[test]
fn units_of_a_closed_scope_never_reach_the_outbox() {
    let mut c = synced("scope");
    // records 关着：普通记录不标脏；评审审计记录属于 base，照发；它 supersede 的普通记录不被闭包带出。
    write(&mut c, "UPDATE records SET title = 'x' WHERE id = 'R1'");
    assert!(outbox(&c).is_empty());
    write(
        &mut c,
        "UPDATE records SET supersedes_id = 'R1' WHERE id = 'RA'",
    );
    let ops = ops(&c);
    assert!(op(&ops, "rec", &json!("RA")).is_some());
    assert!(
        op(&ops, "rec", &json!("R1")).is_none(),
        "closure respects the scope"
    );
    // sessions 关着：存根照发，其余列不发。
    write(
        &mut c,
        "UPDATE agent_sessions SET cwd = 'd' WHERE id = 'S1'",
    );
    let n = outbox(&c).len();
    assert_eq!(n, 1);
    write(
        &mut c,
        "UPDATE agent_sessions SET closed_at = 'c' WHERE id = 'S1'",
    );
    assert!(op(&outbox(&c).pop().unwrap().rec.ops, "ses", &json!("S1")).is_some());
    // 标脏之后、flush 之前范围被关掉：flush 时再看一次，不发。
    let tx = c.transaction().unwrap();
    tx.execute("UPDATE work_items SET title = 'late' WHERE id = 'W2'", [])
        .unwrap();
    tx.execute("DELETE FROM sync_scope WHERE project_id = 'P1'", [])
        .unwrap();
    sync::flush(&tx).unwrap();
    assert_eq!(outbox(&tx).len(), n + 1);
    tx.commit().unwrap();
}

// ---------- 多项目、流、HLC ----------

#[test]
fn one_transaction_writes_one_record_per_project_sharing_ltx_and_hlc() {
    let mut c = synced("projects");
    capture(&c, "P2", &["base"]);
    write(
        &mut c,
        "UPDATE work_items SET title = 'x' WHERE project_id = 'P1' AND id = 'W1'; UPDATE projects SET name = 'p2' WHERE id = 'P2';",
    );
    let out = outbox(&c);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].ltx, out[1].ltx);
    assert_eq!(out[0].rec.hlc, out[1].rec.hlc);
    let projects: BTreeSet<&str> = out.iter().map(|o| o.project.as_str()).collect();
    assert_eq!(projects, ["P1", "P2"].into());
    assert!(
        out.iter().all(|o| o.q == 1),
        "each project has its own stream numbering"
    );
    let p2 = out.iter().find(|o| o.project == "P2").unwrap();
    assert_eq!(
        p2.rec.ops.len(),
        1,
        "{:?}",
        p2.rec.ops.iter().map(|o| (&o.t, &o.id)).collect::<Vec<_>>()
    );
    assert_eq!(p2.rec.ops[0].t, "prj");
}

#[test]
fn the_hlc_is_allocated_once_per_transaction_and_absorbing_after_it_is_an_error() {
    let mut c = synced("hlc");
    let tx = c.transaction().unwrap();
    let h = sync::tx_hlc(&tx).unwrap().unwrap();
    assert_eq!(
        sync::tx_hlc(&tx).unwrap(),
        Some(h),
        "same value within the transaction"
    );
    tx.execute("UPDATE work_items SET title = 'x' WHERE id = 'W1'", [])
        .unwrap();
    sync::flush(&tx).unwrap();
    assert_eq!(outbox(&tx)[0].rec.hlc, h, "flush shares the allocated hlc");
    let e = sync::absorb_hlc(&tx, Hlc(1)).unwrap_err();
    assert_eq!(sync::internal_reason(&e), Some("SYNC_HLC_ORDER"));
    tx.commit().unwrap();
    // 吸收一个远在未来的版本：之后本机分配的一定更大。
    let far = Hlc(h.0 + (1 << 40));
    let tx = c.transaction().unwrap();
    sync::absorb_hlc(&tx, far).unwrap();
    sync::absorb_hlc(&tx, Hlc(5)).unwrap();
    tx.commit().unwrap();
    let tx = c.transaction().unwrap();
    let next = sync::tx_hlc(&tx).unwrap().unwrap();
    assert_eq!(next, Hlc(far.0 + 1));
    drop(tx);
    // 回滚的分配一起回滚。
    let stored: String = c
        .query_row("SELECT hlc FROM sync_space", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, far.to_string());
}

// ---------- 连接标志：回滚、忘了 flush、保存点 ----------

fn vetoed(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation)
}

#[test]
fn forgetting_to_flush_is_vetoed_and_a_rollback_does_not_block_the_next_commit() {
    let mut c = synced("hooks");
    {
        let tx = c.transaction().unwrap();
        tx.execute("UPDATE work_items SET title = 'lost' WHERE id = 'W1'", [])
            .unwrap();
        assert!(vetoed(&tx.commit().unwrap_err()));
    }
    {
        let tx = c.transaction().unwrap();
        tx.execute("UPDATE work_items SET title = 'x' WHERE id = 'W1'", [])
            .unwrap();
        sync::flush(&tx).unwrap();
        assert!(sync_hooks::of(&tx).unwrap().has_tx_state());
        tx.rollback().unwrap();
    }
    assert!(outbox(&c).is_empty());
    // 下一笔没有同步变化的事务照常提交，也不带上一笔的状态。
    let tx = c.transaction().unwrap();
    tx.execute("UPDATE work_items SET version = 7 WHERE id = 'W1'", [])
        .unwrap();
    assert!(!sync_hooks::of(&tx).unwrap().has_tx_state());
    tx.commit().unwrap();
    let title: String = c
        .query_row("SELECT title FROM work_items WHERE id = 'W1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(title, "t");
}

/// 库里已经有外部留下的标脏时也一样：忘了 flush 的写入照样被否决，没标脏的照常提交。
#[test]
fn an_outside_mark_does_not_excuse_a_forgotten_flush() {
    let mut c = synced("hooks-outside");
    Connection::open(c.path().unwrap())
        .unwrap()
        .execute("UPDATE work_items SET title = 'raw' WHERE id = 'W2'", [])
        .unwrap();
    let tx = c.transaction().unwrap();
    tx.execute("UPDATE work_items SET title = 'lost' WHERE id = 'W1'", [])
        .unwrap();
    assert!(vetoed(&tx.commit().unwrap_err()));
    c.execute("UPDATE work_items SET version = 7 WHERE id = 'W1'", [])
        .unwrap();
    assert_eq!(count(&c, "SELECT count(*) FROM sync_dirty"), 1);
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

/// 同一事务多次 flush 整体重算：第一次 flush 因引用带进来的从没同步过的目标，第二次不再引用时连同它的头版本、
/// 版本元数据、已知一起撤掉；改回原值的单元恢复事务开始时的头版本。原始状态回到事务开始时。
#[test]
fn a_later_flush_drops_what_the_transaction_no_longer_needs() {
    let mut c = synced("reflush");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE id = 'W1'",
    );
    let before = raw_state(&c);
    let tx = c.transaction().unwrap();
    tx.execute("UPDATE work_items SET parent_id = 'W2' WHERE id = 'W1'", [])
        .unwrap();
    sync::flush(&tx).unwrap();
    assert!(head_rev(&tx, "P1", "wic|\"W2\"").is_some(), "W2 rode along");
    tx.execute("UPDATE work_items SET parent_id = NULL WHERE id = 'W1'", [])
        .unwrap();
    sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    assert_eq!(raw_state(&c), before);
    assert_eq!(count(&c, "SELECT count(*) FROM sync_dirty"), 0);
}

/// R2-P2-01：一次 flush 失败后，之后的 flush 一律报错、提交被否决，直到回滚；回滚后一切照常。
#[test]
fn a_failed_flush_latches_until_rollback() {
    let mut c = synced("latch");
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
        assert!(vetoed(&tx.commit().unwrap_err()));
    }
    assert!(outbox(&c).is_empty());
    write(&mut c, "UPDATE work_items SET title = 'y' WHERE id = 'W1'");
    assert_eq!(outbox(&c).len(), 1);
}

/// 写入超时、flush 做到一半被中断：事务要是已经被 SQLite 滚掉，失败不留给下一个事务；没滚掉的照样锁存。
#[test]
fn an_interrupted_flush_does_not_spoil_the_next_transaction() {
    let mut c = synced("latch-interrupted");
    let (mut gone, mut kept) = (0, 0);
    for steps in 1.. {
        let tx = c.transaction().unwrap();
        tx.execute("UPDATE work_items SET title = 'x' WHERE id = 'W1'", [])
            .unwrap();
        let mut left = steps;
        tx.progress_handler(
            1,
            Some(move || {
                left -= 1;
                left <= 0
            }),
        )
        .unwrap();
        let out = sync::flush(&tx);
        tx.progress_handler(0, None::<fn() -> bool>).unwrap();
        if out.is_ok() {
            break;
        }
        let failed = sync_hooks::of(&tx).unwrap().has_failed();
        assert_eq!(failed, !tx.is_autocommit(), "after {steps} steps");
        *(if failed { &mut kept } else { &mut gone }) += 1;
        drop(tx);
        let tx = c.transaction().unwrap();
        tx.execute("UPDATE work_items SET version = 7 WHERE id = 'W1'", [])
            .unwrap();
        sync::flush(&tx).unwrap();
        assert!(!sync_hooks::of(&tx).unwrap().has_tx_state());
        tx.commit().unwrap();
    }
    assert!(gone > 0 && kept > 0, "{gone} rolled back, {kept} latched");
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
    let mut c = synced("latch-projector");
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
    assert!(vetoed(&tx.commit().unwrap_err()));
}

#[test]
fn a_mark_undone_by_rollback_to_savepoint_does_not_block_a_flushed_commit() {
    let mut c = synced("savepoint");
    let tx = c.transaction().unwrap();
    tx.execute_batch(
        "SAVEPOINT s; UPDATE work_items SET title = 'x' WHERE id = 'W1'; ROLLBACK TO s; RELEASE s;",
    )
    .unwrap();
    assert!(
        sync_hooks::of(&tx).unwrap().is_dirty(),
        "the hook flag survives ROLLBACK TO"
    );
    assert_eq!(sync::flush(&tx).unwrap(), Flushed::default());
    assert!(!sync_hooks::of(&tx).unwrap().is_dirty());
    tx.commit().unwrap();
    assert!(outbox(&c).is_empty());
}

#[test]
fn the_applying_marker_is_released_only_by_its_owner() {
    let mut c = synced("applying");
    let tx = c.transaction().unwrap();
    {
        let outer = sync::applying_guard(&tx).unwrap();
        assert!(outer.is_owner());
        {
            let inner = sync::applying_guard(&tx).unwrap();
            assert!(!inner.is_owner());
        }
        assert_eq!(count(&tx, "SELECT count(*) FROM sync_applying"), 1);
        // 持有期间的写入不标脏（远端数据、投影）。
        tx.execute("UPDATE work_items SET title = 'remote' WHERE id = 'W1'", [])
            .unwrap();
        assert_eq!(count(&tx, "SELECT count(*) FROM sync_dirty"), 0);
        outer.release().unwrap();
    }
    assert_eq!(count(&tx, "SELECT count(*) FROM sync_applying"), 0);
    tx.commit().unwrap();
}

#[test]
fn a_projector_sees_the_captured_units_and_reports_changes() {
    fn changed(_: &Connection, touched: &[sync::Touched]) -> rusqlite::Result<bool> {
        Ok(touched.iter().any(|t| t.unit_type == "wis"))
    }
    let mut c = synced("projector");
    sync_hooks::of(&c).unwrap().set_projector(Some(changed));
    assert_eq!(
        write(&mut c, "UPDATE work_items SET title = 'x' WHERE id = 'W2'"),
        Flushed { changed: true },
        "W2's wis rides along with its wic"
    );
    assert_eq!(
        write(&mut c, "UPDATE work_items SET title = 'y' WHERE id = 'W2'"),
        Flushed { changed: false }
    );
}

// ---------- 出口表：run_write、直接改库 ----------

#[test]
fn a_store_write_job_is_flushed_before_its_commit() {
    let d = dir("run-write");
    let db = d.join("atm.sqlite");
    {
        let c = atm_store::open(&db).unwrap();
        seed(&c, "P1", "AAA", 1);
        join(&c);
        capture(&c, "P1", &["base"]);
    }
    let store = atm_store::Store::open(&db, atm_store::Config::default()).unwrap();
    // 作业只写业务行、没有 flush：run_write 在提交前落账，提交不被否决。
    store
        .write(|tx| tx.execute("UPDATE work_items SET title = 'x' WHERE id = 'W1'", []))
        .unwrap();
    // 作业失败：回滚，什么都不留下；下一笔照常。
    let e = store.write(|tx| {
        tx.execute("UPDATE work_items SET title = 'y' WHERE id = 'W1'", [])?;
        Err::<(), _>(rusqlite::Error::InvalidQuery)
    });
    assert!(e.is_err());
    store
        .write(|tx| tx.execute("UPDATE work_items SET version = 9 WHERE id = 'W1'", []))
        .unwrap();
    let c = Connection::open(&db).unwrap();
    let out = outbox(&c);
    assert_eq!(out.len(), 1);
    assert_eq!(
        mirror(op(&out[0].rec.ops, "wic", &json!("W1")).unwrap())["title"],
        json!("x")
    );
    assert_eq!(count(&c, "SELECT count(*) FROM sync_dirty"), 0);
}

/// §2.1 出口表「直接改库」：没注册钩子的连接写入照常成功，触发器照样标脏，只是没有 flush。之后有钩子的事务只认自己
/// 插入的标脏（评审 R1-P1-01）：只发自己改的单元，外部那一行不读、不删；一轮同步的 `adopt` 收走它，按当前行发出。
#[test]
fn an_atm_write_sends_only_its_own_unit_and_adopt_sends_the_outside_edit() {
    let mut c = synced("outside");
    write(
        &mut c,
        "UPDATE work_items SET title = 'synced' WHERE id IN ('W1', 'W2')",
    );
    let w2_head = head_rev(&c, "P1", "wic|\"W2\"").unwrap();
    let raw = Connection::open(c.path().unwrap()).unwrap();
    assert!(sync_hooks::of(&raw).is_none());
    raw.execute("UPDATE work_items SET title = 'raw' WHERE id = 'W2'", [])
        .unwrap();
    assert_eq!(
        sync::flush(&raw).unwrap(),
        Flushed::default(),
        "nothing to own here"
    );
    // 最后一条记录里正好一个 op：`(身份, 标题, base)`。
    let last = |c: &Connection| {
        let ops = outbox(c).pop().unwrap().rec.ops;
        assert_eq!(ops.len(), 1, "{ops:?}");
        let base = l(&ops[0]).1.map(|b| b.to_string());
        (ops[0].id.clone(), mirror(&ops[0])["title"].clone(), base)
    };
    write(
        &mut c,
        "UPDATE work_items SET title = 'own' WHERE id = 'W1'",
    );
    let (id, title, _) = last(&c);
    assert_eq!((id, title), (json!("W1"), json!("own")));
    assert_eq!(
        count(&c, "SELECT count(*) FROM sync_dirty"),
        1,
        "the outside mark stays"
    );
    let tx = c.transaction().unwrap();
    assert!(lifecycle::adopt(&tx).unwrap());
    sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    assert_eq!(last(&c), (json!("W2"), json!("raw"), Some(w2_head)));
    assert_eq!(count(&c, "SELECT count(*) FROM sync_dirty"), 0);
}

/// 外部工具写的文本可能存成 BLOB（sqlite3 的 `readfile`）：是 UTF-8 就照常作为文字发出。
#[test]
fn a_text_stored_as_a_utf8_blob_is_sent_as_text() {
    let mut c = synced("blob-text");
    write(
        &mut c,
        "UPDATE work_items SET description = CAST('正文' AS BLOB) WHERE id = 'W1'",
    );
    let ops = ops(&c);
    let w1 = op(&ops, "wic", &json!("W1")).unwrap();
    assert_eq!(mirror(w1)["description"], json!("正文"));
    write(
        &mut c,
        "INSERT INTO events (project_id, seq, id, type, actor_type, actor_id, aggregate_type, aggregate_id, payload_json, created_at)
           VALUES ('P1', 900, 'EVB', 'work.created', 'AGENT', 'x', 'WORK_ITEM', 'W1', CAST('{\"n\":1}' AS BLOB), 't')",
    );
    let last = outbox(&c).pop().unwrap();
    assert_eq!(last.rec.ev[0]["payload"], json!({"n": 1}));
    // 不是 UTF-8 的发不出去：报错说得出是哪一行的哪一列。
    let tx = c.transaction().unwrap();
    tx.execute_batch("UPDATE work_items SET description = CAST(x'B9FE' AS TEXT) WHERE id = 'W1'")
        .unwrap();
    let e = sync::flush(&tx).unwrap_err().to_string();
    for part in ["work_items", "\"W1\"", "P1", "description"] {
        assert!(e.contains(part), "{e}");
    }
}

/// 闭包目标有头版本却不在 `sync_known`（例如 WI-09 换空间后）：原样补发头版本，`r`、`b`、`cr`、镜像都不变，
/// 带 `fw: 1`（§6.1.4）；目标所在范围关着时不补发（守卫④）。
#[test]
fn a_target_with_a_head_but_not_known_is_forwarded_unchanged_unless_its_scope_is_closed() {
    let mut c = synced("forward");
    capture(&c, "P1", &["records"]);
    write(&mut c, "UPDATE records SET title = 'r1' WHERE id = 'R1'");
    write(
        &mut c,
        "UPDATE objectives SET title = 'o1' WHERE id = 'OBJ'",
    );
    let r1 = head_rev(&c, "P1", "rec|\"R1\"").unwrap();
    let obj = head_rev(&c, "P1", "obj|\"OBJ\"").unwrap();
    c.execute_batch(
        "DELETE FROM sync_known WHERE unit_key IN ('rec|\"R1\"', 'obj|\"OBJ\"');
         DELETE FROM sync_scope WHERE scope = 'records';",
    )
    .unwrap();
    write(
        &mut c,
        "UPDATE records SET supersedes_id = 'R1' WHERE id = 'RA'; UPDATE milestones SET title = 'm2' WHERE id = 'MS';",
    );
    let last = outbox(&c).pop().unwrap();
    assert!(
        op(&last.rec.ops, "rec", &json!("R1")).is_none(),
        "records scope is closed"
    );
    let fwd = op(&last.rec.ops, "obj", &json!("OBJ")).expect("objective forwarded");
    assert!(fwd.fw);
    let (r, _, cr, body) = l(fwd);
    assert_eq!(r.to_string(), obj);
    assert_eq!(cr.map(|c| c.to_string()), Some(obj.clone()));
    assert!(matches!(body, Body::Mirror(m) if m["title"] == json!("o1")));
    assert_eq!(
        head_rev(&c, "P1", "obj|\"OBJ\"").unwrap(),
        obj,
        "forwarding writes no new version"
    );
    assert_eq!(head_rev(&c, "P1", "rec|\"R1\"").unwrap(), r1);
}

/// M 单元同一事务里先升高、flush、再降低或改回、再 flush（评审 R1-P1-02）：本机原始状态等于
/// 「事务前的值 ⊔ 最终发出的值」，不留只在事务中间出现过的值。
#[test]
fn an_activity_column_raised_then_lowered_in_one_transaction_keeps_raw_state_and_outbox_consistent()
{
    let mut c = synced("m-multi-flush");
    write(
        &mut c,
        "UPDATE work_items SET last_evidence_at = 't0' WHERE id = 'W1'",
    );
    // 第二轮改回 t0：事务前已经是第一轮发出的 t1，取最大仍是 t1；中间的 t2 两轮都不留下。
    for (back, want) in [("t1", "t1"), ("t0", "t1")] {
        let tx = c.transaction().unwrap();
        tx.execute(
            "UPDATE work_items SET last_evidence_at = 't2' WHERE id = 'W1'",
            [],
        )
        .unwrap();
        sync::flush(&tx).unwrap();
        tx.execute(
            "UPDATE work_items SET last_evidence_at = ?1 WHERE id = 'W1'",
            [back],
        )
        .unwrap();
        sync::flush(&tx).unwrap();
        tx.commit().unwrap();
        // 独立折叠全部发出的 wia：逐列取最大。
        let mut folded = serde_json::Map::new();
        for o in ops(&c).iter().filter(|o| o.t == "wia") {
            let OpKind::M { m } = &o.kind else { panic!() };
            for (k, v) in m {
                let bigger = folded
                    .get(k)
                    .is_none_or(|old: &Value| v.as_str() > old.as_str());
                if bigger {
                    folded.insert(k.clone(), v.clone());
                }
            }
        }
        let acts: String = c
            .query_row(
                "SELECT mirror_json FROM sync_acts WHERE unit_key = 'wia|\"W1\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let acts: Value = serde_json::from_str(&acts).unwrap();
        assert_eq!(
            acts,
            Value::Object(folded),
            "raw state == fold of what was sent ({back})"
        );
        assert_eq!(acts["last_evidence_at"], json!(want));
    }
}
