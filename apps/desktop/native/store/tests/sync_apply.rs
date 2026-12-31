//! 应用器（WI-04，规格 §6.2～§6.4、§6.7.2、§6.10 接收侧）：两台机器之间原样交付发件表。
//! 与参考模型的随机比对在 `sync_apply_model.rs`。

mod apply_support;

use apply_support::*;
use atm_store::sync::apply::{self, Ctx, Incoming, Outcome, Stage};
use atm_store::sync_schema::{Merge, UNITS};
use atm_sync_protocol::desk::ids::{Hlc, Rev};
use atm_sync_protocol::desk::record::{Body, Op, OpKind, TxRecord};
use rusqlite::Connection;
use serde_json::{Map, Value, json};

/// A 上建一个写满全部复制表的项目（经本机写入、flush 发出）。
fn populate(a: &mut Connection) {
    write(
        a,
        &format!(
            "INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at) VALUES ('{P}', 'OBJ', 1, 'o', 'ACTIVE', '{T}', '{T}');
             INSERT INTO milestones (project_id, id, local_no, objective_id, title, status, created_at, updated_at) VALUES ('{P}', 'MS', 1, 'OBJ', 'm', 'ACTIVE', '{T}', '{T}');
             INSERT INTO agents (project_id, id, display_name, client_kind, created_at, updated_at) VALUES ('{P}', 'claude', 'Claude', 'cli', '{T}', '{T}');
             INSERT INTO agent_sessions (project_id, id, agent_id, role, work_state, connection_state, started_at, updated_at, cwd)
               VALUES ('{P}', 'S1', 'claude', 'PRIMARY', 'BUSY', 'ONLINE', '{T}', '{T}', 'R:/x');
             INSERT INTO work_items (project_id, id, local_no, objective_id, milestone_id, type, title, status, priority, created_at, updated_at,
                 created_by_agent_id, created_by_session_id, weight, ever_claimed_at)
               VALUES ('{P}', 'W1', 1, 'OBJ', 'MS', 'TASK', 't', 'IN_PROGRESS', 'NORMAL', '{T}', '{T}', 'claude', 'S1', 2.5, '{T}');
             INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
               VALUES ('{P}', 'W2', 2, 'OBJ', 'TASK', 'u', 'BACKLOG', 'NORMAL', '{T}', '{T}');
             INSERT INTO work_items (project_id, id, local_no, objective_id, parent_id, type, title, status, priority, created_at, updated_at)
               VALUES ('{P}', 'W3', 3, 'OBJ', 'W1', 'REVIEW', 'r', 'BACKLOG', 'NORMAL', '{T}', '{T}');
             INSERT INTO work_item_relations (project_id, source_id, target_id, relation_type, created_at) VALUES ('{P}', 'W1', 'W2', 'BLOCKS', '{T}');
             INSERT INTO work_item_shelf (project_id, work_item_id, state, source, at) VALUES ('{P}', 'W3', 'SHELVED', 'AUTO', '{T}');
             INSERT INTO checklist_items (project_id, id, work_item_id, title, kind, status, weight, created_at, updated_at)
               VALUES ('{P}', 'CK1', 'W1', 'c', 'ACCEPTANCE', 'TODO', 1.5, '{T}', '{T}');
             INSERT INTO blockers (project_id, id, local_no, work_item_id, severity, title, status, actor, created_at, updated_at)
               VALUES ('{P}', 'B1', 1, 'W1', 'HIGH', 'b', 'ACTIVE', 'claude', '{T}', '{T}');
             INSERT INTO records (project_id, id, local_no, kind, title, summary, importance, status, actor, created_at, updated_at)
               VALUES ('{P}', 'R1', 1, 'FACT', 'r', 's', 'NORMAL', 'ACTIVE', 'claude', '{T}', '{T}');
             INSERT INTO records (project_id, id, local_no, kind, title, summary, importance, status, actor, scope, created_at, updated_at)
               VALUES ('{P}', 'RA', 2, 'VERIFICATION', 'a', 's', 'NORMAL', 'ACTIVE', 'claude', 'REVIEW_AUDIT', '{T}', '{T}');
             INSERT INTO progress_updates (project_id, id, work_item_id, percent, summary, summary_hash, actor, session_id, created_at)
               VALUES ('{P}', 'PU1', 'W1', 50.0, 'half', 'h', 'claude', 'S1', '{T}');
             INSERT INTO review_requests (project_id, id, local_no, review_work_item_id, parent_work_item_id, parent_checklist_id,
                 parent_checklist_version, parent_checklist_digest, expected_candidate_hashes_json, created_by_agent_id, created_by_session_id, created_at, op_id)
               VALUES ('{P}', 'RR1', 1, 'W3', 'W1', 'CK1', 0, 'd', '[]', 'claude', 'S1', '{T}', 'op-rr');
             INSERT INTO review_submissions (project_id, id, local_no, request_id, verdict, reviewed_hashes_json, evidence_json, record_id,
                 reviewer_agent_id, reviewer_session_id, review_task_version, parent_checklist_version, created_at, op_id)
               VALUES ('{P}', 'RS1', 1, 'RR1', 'APPROVED', '[]', '[]', 'RA', 'claude', 'S1', 0, 0, '{T}', 'op-rs');
             INSERT INTO handoffs (project_id, id, work_item_id, from_session_id, to_agent_id, summary, next_action, created_at)
               VALUES ('{P}', 'HO1', 'W1', 'S1', 'claude', 's', 'n', '{T}');
             INSERT INTO project_updates (project_id, id, health, summary, from_sequence, to_sequence, status, actor, created_at, updated_at)
               VALUES ('{P}', 'PUP1', 'ON_TRACK', 's', 0, 0, 'DRAFT', 'claude', '{T}', '{T}');
             UPDATE projects SET project_seq = project_seq + 1, name = 'renamed' WHERE id = '{P}';
             INSERT INTO events (project_id, seq, id, type, actor_type, actor_id, aggregate_type, aggregate_id, payload_json, created_at)
               VALUES ('{P}', (SELECT project_seq FROM projects WHERE id = '{P}'), '01JEVENT0000000000000000AA', 'work.created', 'AGENT', 'claude',
                       'WORK_ITEM', 'W1', '{{\"title\":\"t\"}}', '{T}');"
        ),
    );
}

/// 每个有业务表的单元：表与用来比较的复制列（会话的 `origin_site` 各机不同，单独断言）。
fn compared() -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, Vec<&str>)> = Vec::new();
    for u in UNITS {
        if matches!(u.merge, Merge::Event) || matches!(u.code, "kb" | "prj") {
            continue;
        }
        let cols: Vec<&str> = u
            .columns
            .iter()
            .copied()
            .filter(|c| *c != "origin_site")
            .collect();
        match out.iter_mut().find(|(t, _)| *t == u.table) {
            Some((_, have)) => have.extend(cols),
            None => out.push((u.table, cols)),
        }
    }
    out.into_iter()
        .map(|(t, mut cols)| {
            if !["work_item_relations", "work_item_shelf"].contains(&t) && !cols.contains(&"id") {
                cols.insert(0, "id");
            }
            if t == "work_item_relations" {
                cols.splice(0..0, ["source_id", "target_id", "relation_type"]);
            }
            (t, cols.join(", "))
        })
        .collect()
}

#[test]
fn a_project_written_on_one_machine_appears_on_another() {
    let mut a = machine("full-a", 1);
    let mut b = machine("full-b", 2);
    populate(&mut a);
    let r = sync(&a, &mut b);
    assert_eq!((r.applied, r.staged), (1, 0), "{:?}", inbox(&b));
    for (table, cols) in compared() {
        assert_eq!(rows(&a, table, &cols), rows(&b, table, &cols), "{table}");
    }
    assert_eq!(heads(&a), heads(&b));
    // 别机会话：origin_site 记来源机器；不复制的 NOT NULL 列按 §4 补。
    let (origin, conn_state, work): (Option<i64>, String, String) = b
        .query_row(
            "SELECT origin_site, connection_state, work_state FROM agent_sessions WHERE id = 'S1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (origin, conn_state.as_str(), work.as_str()),
        (Some(1), "ONLINE", "BUSY")
    );
    assert_eq!(
        count(&b, "SELECT count(*) FROM projects WHERE name = 'renamed'"),
        1
    );
    // 事件沿用原 ULID，seq 取本机项目序号，载荷补 site；全局镜像也在。
    let (seq, payload): (i64, String) = b
        .query_row(
            "SELECT seq, payload_json FROM events WHERE id = '01JEVENT0000000000000000AA'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(seq, 1);
    assert_eq!(
        serde_json::from_str::<Value>(&payload).unwrap(),
        json!({"title": "t", "site": 1})
    );
    assert_eq!(
        count(
            &b,
            "SELECT count(*) FROM global_feed WHERE event_id = '01JEVENT0000000000000000AA'"
        ),
        1
    );
    // 应用不产生本机写入：B 的发件表是空的，没有标脏。
    assert_eq!(count(&b, "SELECT count(*) FROM sync_outbox"), 0);
    assert_eq!(count(&b, "SELECT count(*) FROM sync_dirty"), 0);
    // 吸收了 HLC：B 之后写同一单元，新版本一定比 A 的新。
    let a_hlc: String = a
        .query_row("SELECT hlc FROM sync_space", [], |r| r.get(0))
        .unwrap();
    let b_hlc: String = b
        .query_row("SELECT hlc FROM sync_space", [], |r| r.get(0))
        .unwrap();
    assert!(b_hlc >= a_hlc);
    // 再交付一遍：幂等。
    let again = sync(&a, &mut b);
    assert_eq!(again.applied, 0);
    for (table, cols) in compared() {
        assert_eq!(rows(&a, table, &cols), rows(&b, table, &cols), "{table}");
    }
}

#[test]
fn a_change_made_on_the_receiver_flows_back() {
    let mut a = machine("back-a", 1);
    let mut b = machine("back-b", 2);
    populate(&mut a);
    sync(&a, &mut b);
    write(
        &mut b,
        "UPDATE work_items SET title = 'from b', status = 'DONE', phase = 'DONE' WHERE id = 'W2'",
    );
    write(
        &mut b,
        &format!("DELETE FROM work_item_relations WHERE project_id = '{P}' AND source_id = 'W1'"),
    );
    let r = sync(&b, &mut a);
    assert_eq!(r.applied, 2, "{:?}", inbox(&a));
    assert_eq!(
        rows(&a, "work_items", "id, title, status"),
        rows(&b, "work_items", "id, title, status")
    );
    assert_eq!(count(&a, "SELECT count(*) FROM work_item_relations"), 0);
    assert_eq!(heads(&a), heads(&b));
    // 本机行由应用改动时 version 照样加一（ADR §2.2）。
    assert_eq!(
        count(&a, "SELECT version FROM work_items WHERE id = 'W2'"),
        1
    );
}

/// 只取某些 seq 的发件记录。
fn pick(c: &Connection, which: &[usize]) -> Vec<(String, Incoming)> {
    let all = sent(c);
    which
        .iter()
        .map(|i| (all[*i].0.clone(), all[*i].1.clone()))
        .collect()
}

fn small_writes(a: &mut Connection) {
    write(
        a,
        &format!(
            "INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at) VALUES ('{P}', 'OBJ', 1, 'o', 'ACTIVE', '{T}', '{T}');"
        ),
    );
    for (i, w) in ["W1", "W2"].iter().enumerate() {
        write(
            a,
            &format!(
                "INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
                   VALUES ('{P}', '{w}', {}, 'OBJ', 'TASK', 't', 'BACKLOG', 'NORMAL', '{T}', '{T}')",
                i + 1
            ),
        );
    }
    write(
        a,
        &format!(
            "INSERT INTO progress_updates (project_id, id, work_item_id, summary, summary_hash, actor, created_at)
               VALUES ('{P}', 'PU1', 'W1', 's', 'h', 'x', '{T}')"
        ),
    );
    write(a, "UPDATE work_items SET title = 't2' WHERE id = 'W2'");
}

#[test]
fn out_of_order_and_repeated_delivery_converge_to_the_same_state() {
    let mut a = machine("order-a", 1);
    small_writes(&mut a);
    let stream = sent(&a)[0].0.clone();
    let mut fwd = machine("order-fwd", 2);
    let mut rev = machine("order-rev", 3);
    deliver(&mut fwd, &pick(&a, &[0, 1, 2, 3, 4]), &ctx());
    let r = deliver(&mut rev, &pick(&a, &[4, 3, 3, 2, 1, 4, 0, 2]), &ctx());
    assert_eq!((r.applied, r.staged), (5, 0), "{:?}", inbox(&rev));
    assert_eq!(heads(&fwd), heads(&rev));
    assert_eq!(heads(&fwd), heads(&a));
    assert_eq!(
        rows(&fwd, "work_items", "id, title"),
        rows(&rev, "work_items", "id, title")
    );
    assert_eq!(streams(&rev, &stream), (5, 5, vec![]));
}

#[test]
fn a_missing_creator_stages_its_dependants_without_holding_back_the_rest() {
    let mut a = machine("stage-a", 1);
    small_writes(&mut a);
    let stream = sent(&a)[0].0.clone();
    let mut b = machine("stage-b", 2);
    // q1 建目标、q2 建 W1、q3 建 W2、q4 W1 的进度、q5 改 W2。缺 q2：q4 等 W1（FK），q3、q5 照常应用。
    let r = deliver(&mut b, &pick(&a, &[0, 2, 3, 4]), &ctx());
    assert_eq!((r.applied, r.staged), (3, 1));
    let staged: Vec<_> = inbox(&b).into_iter().filter(|e| e.2 == "STAGED").collect();
    assert_eq!(
        staged,
        vec![(stream.clone(), 4, "STAGED".into(), Some("FK".into()))]
    );
    let missing: String = b
        .query_row("SELECT missing_json FROM sync_inbox WHERE q = 4", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(missing.contains("\"W1\""), "{missing}");
    // 已接收停在缺口前；已应用停在暂存前，后面的进例外。
    assert_eq!(streams(&b, &stream), (1, 1, vec![3, 5]));
    assert_eq!(count(&b, "SELECT count(*) FROM progress_updates"), 0);
    // 补上 q2：q4 随之应用，水位追平，例外清空。
    let r = deliver(&mut b, &pick(&a, &[1]), &ctx());
    assert_eq!((r.applied, r.staged), (2, 0));
    assert_eq!(streams(&b, &stream), (5, 5, vec![]));
    assert_eq!(heads(&a), heads(&b));
}

fn task_sql(id: &str, no: i64) -> String {
    format!(
        "INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('{P}', '{id}', {no}, 'OBJ', 'TASK', 't', 'BACKLOG', 'NORMAL', '{T}', '{T}')"
    )
}

#[test]
fn concurrent_edits_converge_on_the_newer_and_both_sides_record_the_same_conflict() {
    let mut a = machine("conflict-a", 1);
    let mut b = machine("conflict-b", 2);
    small_writes(&mut a);
    sync(&a, &mut b);
    write(
        &mut a,
        "UPDATE work_items SET title = 'from a' WHERE id = 'W1'",
    );
    std::thread::sleep(std::time::Duration::from_millis(3));
    write(
        &mut b,
        "UPDATE work_items SET title = 'from b' WHERE id = 'W1'",
    );
    sync(&b, &mut a);
    sync(&a, &mut b);
    assert_eq!(heads(&a), heads(&b));
    let title = |c: &Connection| -> String {
        c.query_row("SELECT title FROM work_items WHERE id = 'W1'", [], |r| {
            r.get(0)
        })
        .unwrap()
    };
    assert_eq!(title(&a), "from b");
    assert_eq!(title(&b), "from b");
    let conflicts = |c: &Connection| -> Vec<(String, String, Option<String>)> {
        c.prepare("SELECT id, unit_key, lost_json FROM sync_conflicts ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let on_a = conflicts(&a);
    assert_eq!(on_a, conflicts(&b), "冲突 ID 只由单元与被覆盖版本决定");
    assert_eq!(on_a.len(), 1);
    assert_eq!(on_a[0].1, "wic|\"W1\"");
    assert!(on_a[0].2.as_deref().unwrap().contains("from a"));
    // 「知道了」：B 写 ack 事实，A 应用后也确认了。
    let id = on_a[0].0.clone();
    {
        let tx = b.transaction().unwrap();
        apply::ack_conflict(&tx, P, &id).unwrap();
        atm_store::sync::flush(&tx).unwrap();
        tx.commit().unwrap();
    }
    sync(&b, &mut a);
    assert_eq!(
        count(
            &a,
            &format!("SELECT count(*) FROM sync_conflict_acks WHERE conflict_id = '{id}'")
        ),
        1
    );
}

#[test]
fn a_sequential_edit_is_not_a_conflict() {
    let mut a = machine("seq-a", 1);
    let mut b = machine("seq-b", 2);
    small_writes(&mut a);
    sync(&a, &mut b);
    write(
        &mut b,
        "UPDATE work_items SET title = 'b edit' WHERE id = 'W1'",
    );
    sync(&b, &mut a);
    write(
        &mut a,
        "UPDATE work_items SET title = 'a edit' WHERE id = 'W1'",
    );
    sync(&a, &mut b);
    assert_eq!(count(&a, "SELECT count(*) FROM sync_conflicts"), 0);
    assert_eq!(count(&b, "SELECT count(*) FROM sync_conflicts"), 0);
    assert_eq!(heads(&a), heads(&b));
}

fn rev(hlc: u64, site: u16, d: u8) -> Rev {
    Rev {
        hlc: Hlc(hlc),
        site,
        digest: [d; 32],
    }
}

fn record(q: u64, hlc: u64, ops: Vec<Op>) -> TxRecord {
    TxRecord {
        q,
        hlc: Hlc(hlc),
        ltx: format!("{q:032x}"),
        part: 0,
        parts: 1,
        ops,
        ev: Vec::new(),
        crit: Vec::new(),
        pv: 1,
        extra: Map::new(),
    }
}

fn l_op(t: &str, id: &str, r: Rev, b: Option<Rev>, cr: Option<Rev>, v: Value) -> Op {
    Op {
        t: t.into(),
        id: json!(id),
        kind: OpKind::L {
            r,
            b,
            cr,
            body: Body::Mirror(v.as_object().unwrap().clone()),
        },
        fw: false,
        extra: Map::new(),
    }
}

const STREAM: &str = "0005.00000000000000aa";

fn one(b: &mut Connection, rec: TxRecord, ctx: &Ctx) -> Outcome {
    let tx = b.transaction().unwrap();
    let inc = Incoming {
        blocks: Vec::new(),
        rec,
    };
    let q = inc.rec.q;
    apply::receive(&tx, P, STREAM, &inc, ctx).unwrap();
    let out = apply::try_apply(&tx, P, STREAM, q, ctx).unwrap();
    atm_store::sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    out
}

fn obj(no: i64) -> Value {
    json!({"local_no": no, "title": "o", "description": "", "definition_of_done_json": "[]",
           "status": "ACTIVE", "weight": 1, "created_at": T})
}

#[test]
fn a_version_whose_base_is_unknown_waits_an_hour_then_applies() {
    let mut b = machine("baseline", 2);
    let now = Ctx::now();
    let r0 = rev(1 << 40, 5, 1);
    let r1 = rev((1 << 40) + 1, 5, 2);
    let rec = record(
        2,
        (1 << 40) + 1,
        vec![l_op("obj", "OBJ", r1, Some(r0), Some(r0), obj(1))],
    );
    assert_eq!(one(&mut b, rec, &now), Outcome::Staged(Stage::Baseline));
    // 1 小时后不再因此暂存（只影响冲突提示的准确度）。
    let later = Ctx {
        now_ms: now.now_ms + 3_600_001,
    };
    assert_eq!(apply::apply_ready(&mut b, &later).unwrap().applied, 1);
    assert_eq!(count(&b, "SELECT count(*) FROM objectives"), 1);
}

#[test]
fn a_record_that_needs_an_unknown_capability_stays_staged() {
    let mut b = machine("level", 2);
    let r0 = rev(1 << 40, 5, 1);
    let mut rec = record(
        1,
        1 << 40,
        vec![l_op("obj", "OBJ", r0, None, Some(r0), obj(1))],
    );
    rec.crit = vec!["future".into()];
    assert_eq!(one(&mut b, rec, &Ctx::now()), Outcome::Staged(Stage::Level));
    assert_eq!(count(&b, "SELECT count(*) FROM objectives"), 0);
}

#[test]
fn a_new_task_without_its_status_group_is_incomplete_and_writes_nothing() {
    let mut b = machine("incomplete", 2);
    let r0 = rev(1 << 40, 5, 1);
    let one_obj = record(
        1,
        1 << 40,
        vec![l_op("obj", "OBJ", r0, None, Some(r0), obj(1))],
    );
    assert_eq!(one(&mut b, one_obj, &Ctx::now()), Outcome::Applied);
    let r1 = rev((1 << 40) + 1, 5, 2);
    let wic = json!({"local_no": 1000001, "parent_id": null, "objective_id": "OBJ", "milestone_id": null, "type": "TASK",
        "title": "t", "description": "", "acceptance_json": "[]", "priority": "NORMAL", "sort_key": 0, "target_date": null,
        "weight": 1, "verification_required": 0, "created_by_agent_id": null, "created_by_session_id": null, "created_at": T});
    let rec = record(
        2,
        (1 << 40) + 1,
        vec![l_op("wic", "W9", r1, None, Some(r1), wic)],
    );
    let before = heads(&b);
    assert_eq!(
        one(&mut b, rec, &Ctx::now()),
        Outcome::Staged(Stage::Incomplete)
    );
    assert_eq!(heads(&b), before, "暂存时原始状态一字节不动");
    assert_eq!(count(&b, "SELECT count(*) FROM work_items"), 0);
}

#[test]
fn a_tombstone_for_anything_but_a_relation_is_rejected_on_receive() {
    let b = machine("tombstone", 2);
    let r0 = rev(1 << 40, 5, 1);
    let op = Op {
        t: "obj".into(),
        id: json!("OBJ"),
        kind: OpKind::L {
            r: r0,
            b: None,
            cr: Some(r0),
            body: Body::Deleted,
        },
        fw: false,
        extra: Map::new(),
    };
    let inc = Incoming {
        rec: record(1, 1 << 40, vec![op]),
        blocks: Vec::new(),
    };
    let e = apply::receive(&b, P, STREAM, &inc, &Ctx::now()).unwrap_err();
    assert_eq!(
        atm_store::sync::internal_reason(&e),
        Some("SYNC_RECORD_INVALID")
    );
    assert_eq!(count(&b, "SELECT count(*) FROM sync_inbox"), 0);
}

#[test]
fn a_marked_row_that_disappeared_sends_nothing() {
    // 只有关系边会被硬删、发墓碑；别的 L 单元标了脏、行却不在，跳过它，写入照常提交。
    let mut a = machine("row-missing", 1);
    small_writes(&mut a);
    let n = sent(&a).len();
    write(
        &mut a,
        "UPDATE work_items SET title = 'x' WHERE id = 'W2'; DELETE FROM work_items WHERE id = 'W2';",
    );
    assert_eq!(sent(&a).len(), n);
    assert_eq!(count(&a, "SELECT count(*) FROM sync_dirty"), 0);
}

/// 外部工具（没有钩子的连接）直接改库。
fn outside(c: &Connection, sql: &str) {
    let raw = Connection::open(c.path().unwrap()).unwrap();
    raw.execute_batch(sql).unwrap();
}

/// 一轮同步的第一步：收走已经提交、还没发出的标脏。
fn adopt(c: &mut Connection) -> bool {
    let tx = c.transaction().unwrap();
    let any = atm_store::sync::lifecycle::adopt(&tx).unwrap();
    atm_store::sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    any
}

/// 直接改库留下的标脏一次收完：同一单元标过两次只发一次，行已经删掉的、项目不认识的跳过，两台电脑收敛到相同。
#[test]
fn marks_left_by_outside_edits_are_collected_in_one_go() {
    let mut a = machine("adopt-a", 1);
    let mut b = machine("adopt-b", 2);
    small_writes(&mut a);
    sync(&a, &mut b);
    let n = sent(&a).len();
    outside(
        &a,
        &format!(
            "UPDATE work_items SET title = 'draft' WHERE id = 'W1';
             UPDATE work_items SET title = 'by hand' WHERE id = 'W1';
             {}; DELETE FROM work_items WHERE id = 'W3';
             INSERT INTO sync_dirty VALUES ('GONE', 'wic', '\"W1\"');",
            task_sql("W3", 3)
        ),
    );
    assert!(adopt(&mut a));
    assert_eq!(count(&a, "SELECT count(*) FROM sync_dirty"), 0);
    let out = sent(&a);
    assert_eq!((out.len(), out[n].1.rec.ops.len()), (n + 1, 1));
    sync(&a, &mut b);
    assert_eq!(
        count(
            &b,
            "SELECT count(*) FROM work_items WHERE title = 'by hand'"
        ),
        1
    );
    assert_eq!(heads(&a), heads(&b));
    for (table, cols) in compared() {
        assert_eq!(rows(&a, table, &cols), rows(&b, table, &cols), "{table}");
    }
    assert!(!adopt(&mut a), "nothing is left");
    assert_eq!(sent(&a).len(), n + 1);
}

/// 外部新建的任务，下一轮同步之前先被 ATM 开工：状态那一组带上还没发过的内容那一组，另一台收得到完整的任务。
#[test]
fn a_task_inserted_from_outside_and_then_started_reaches_the_other_machine() {
    let mut a = machine("outside-task-a", 1);
    let mut b = machine("outside-task-b", 2);
    small_writes(&mut a);
    sync(&a, &mut b);
    outside(&a, &task_sql("W3", 3));
    write(
        &mut a,
        &format!(
            "UPDATE work_items SET status = 'IN_PROGRESS', ever_claimed_at = '{T}' WHERE id = 'W3'"
        ),
    );
    assert!(adopt(&mut a));
    let r = sync(&a, &mut b);
    assert_eq!(r.staged, 0, "{:?}", inbox(&b));
    assert_eq!(heads(&a), heads(&b));
    for (table, cols) in compared() {
        assert_eq!(rows(&a, table, &cols), rows(&b, table, &cols), "{table}");
    }
}

/// 收到了、还没应用时，外部工具改了同一个任务的另一组字段：先收走再应用，两边的修改都在。
#[test]
fn an_outside_edit_between_receiving_and_applying_is_kept() {
    let mut a = machine("outside-late-a", 1);
    let mut b = machine("outside-late-b", 2);
    small_writes(&mut a);
    sync(&a, &mut b);
    write(
        &mut b,
        "UPDATE work_items SET status = 'DONE' WHERE id = 'W1'",
    );
    outside(
        &a,
        "UPDATE work_items SET title = 'by hand' WHERE id = 'W1'",
    );
    let (stream, inc) = sent(&b).pop().unwrap();
    let q = inc.rec.q;
    let tx = a.transaction().unwrap();
    apply::receive(&tx, P, &stream, &inc, &ctx()).unwrap();
    let out = apply::try_apply(&tx, P, &stream, q, &ctx()).unwrap();
    assert_eq!(out, Outcome::OutsideEdit);
    tx.commit().unwrap();
    let r = apply::apply_ready(&mut a, &ctx()).unwrap();
    assert_eq!((r.applied, r.staged), (1, 0));
    sync(&a, &mut b);
    for c in [&a, &b] {
        assert_eq!(
            rows(c, "work_items", "id, title, status")[0],
            r#"["W1","by hand","DONE"]"#
        );
    }
    assert_eq!(heads(&a), heads(&b));
}

/// 一批太大要拆成几条记录：每个任务都挂在同一个目标下，上级又都比它晚建。拆在哪里都不会让前后两条互相等。
#[test]
fn a_batch_split_into_several_records_arrives_whole() {
    let mut a = machine("split-a", 1);
    let mut b = machine("split-b", 2);
    let desc = "d".repeat(150 * 1024);
    let tasks: String = (0..60)
        .map(|n| {
            let parent = if n < 59 {
                format!("'N{:02}'", n + 1)
            } else {
                "NULL".into()
            };
            format!(
                "INSERT INTO work_items (project_id, id, local_no, objective_id, parent_id, type, title, description, status, priority, created_at, updated_at)
                   VALUES ('{P}', 'N{n:02}', {}, 'OBJ', {parent}, 'TASK', 't', '{desc}', 'BACKLOG', 'NORMAL', '{T}', '{T}');",
                n + 1
            )
        })
        .collect();
    write(
        &mut a,
        &format!(
            "PRAGMA defer_foreign_keys = ON;
             INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at)
               VALUES ('{P}', 'OBJ', 1, 'o', 'ACTIVE', '{T}', '{T}');
             {tasks}"
        ),
    );
    assert!(sent(&a).len() >= 3);
    let r = sync(&a, &mut b);
    assert_eq!(r.staged, 0, "{:?}", inbox(&b));
    assert_eq!(heads(&a), heads(&b));
}

/// 外部留下的两个会话：S8 建了任务，S9 开了工。下一轮同步之前 S9 在 ATM 里做完它：各条记录都带齐自己要的会话，
/// 不会两条互相等。
#[test]
fn a_task_finished_by_a_session_not_sent_yet_reaches_the_other_machine() {
    let mut a = machine("outside-session-a", 1);
    let mut b = machine("outside-session-b", 2);
    small_writes(&mut a);
    write(
        &mut a,
        &format!(
            "INSERT INTO agents (project_id, id, display_name, client_kind, created_at, updated_at) VALUES ('{P}', 'claude', 'Claude', 'cli', '{T}', '{T}')"
        ),
    );
    sync(&a, &mut b);
    outside(
        &a,
        &format!(
            "INSERT INTO agent_sessions (project_id, id, agent_id, role, work_state, connection_state, started_at, updated_at)
               VALUES ('{P}', 'S8', 'claude', 'PRIMARY', 'IDLE', 'ONLINE', '{T}', '{T}'),
                      ('{P}', 'S9', 'claude', 'PRIMARY', 'IDLE', 'ONLINE', '{T}', '{T}');
             {};
             UPDATE work_items SET created_by_session_id = 'S8', status = 'IN_PROGRESS', ever_claimed_at = '{T}' WHERE id = 'W3';
             UPDATE agent_sessions SET work_state = 'BUSY', current_work_item_id = 'W3' WHERE id = 'S9';",
            task_sql("W3", 3)
        ),
    );
    write(
        &mut a,
        "UPDATE work_items SET status = 'DONE' WHERE id = 'W3';
         UPDATE agent_sessions SET work_state = 'IDLE', current_work_item_id = NULL WHERE id = 'S9';",
    );
    assert!(adopt(&mut a));
    let r = sync(&a, &mut b);
    assert_eq!(r.staged, 0, "{:?}", inbox(&b));
    assert_eq!(heads(&a), heads(&b));
    for (table, cols) in compared() {
        assert_eq!(rows(&a, table, &cols), rows(&b, table, &cols), "{table}");
    }
}

#[test]
fn knowledge_entries_keep_the_origin_id_and_append_revisions() {
    let mut a = machine("kb-a", 1);
    let mut b = machine("kb-b", 2);
    write(
        &mut a,
        "INSERT INTO knowledge_entries (id, slug, head_revision, version) VALUES ('K1', 'errors', 1, 1);
         INSERT INTO knowledge_revisions (entry_id, revision, revision_id, snapshot)
           VALUES ('K1', 1, 'KR1', CAST('{\"id\":\"K1\",\"revision\":1,\"revisionId\":\"KR1\",\"title\":\"T\",\"bodyMarkdown\":\"a\"}' AS BLOB));",
    );
    write(
        &mut a,
        "INSERT INTO knowledge_revisions (entry_id, revision, revision_id, snapshot)
           VALUES ('K1', 2, 'KR2', '{\"id\":\"K1\",\"revision\":2,\"revisionId\":\"KR2\",\"title\":\"T2\",\"bodyMarkdown\":\"b\"}');
         UPDATE knowledge_entries SET head_revision = 2, version = 2 WHERE id = 'K1';",
    );
    // 知识库的记录在项目 ""。
    let pass = |from: &Connection, to: &mut Connection| {
        let ctx = ctx();
        let tx = to.transaction().unwrap();
        for (s, inc) in &sent(from) {
            apply::receive(&tx, "", s, inc, &ctx).unwrap();
        }
        tx.commit().unwrap();
        let r = apply::apply_ready(to, &ctx).unwrap();
        (r.applied, r.staged)
    };
    assert_eq!(pass(&a, &mut b), (2, 0), "{:?}", inbox(&b));
    let (id, head): (String, i64) = b
        .query_row(
            "SELECT id, head_revision FROM knowledge_entries WHERE slug = 'errors'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(id, "K1");
    let snap: String = b
        .query_row(
            "SELECT snapshot FROM knowledge_revisions WHERE entry_id = 'K1' AND revision = ?1",
            [head],
            |r| r.get(0),
        )
        .unwrap();
    let snap: Value = serde_json::from_str(&snap).unwrap();
    assert_eq!(
        (snap["title"].as_str(), snap["id"].as_str()),
        (Some("T2"), Some("K1"))
    );

    // 改了再传回来：那边第一版是外部工具写的，存成 BLOB。
    write(
        &mut b,
        "INSERT INTO knowledge_revisions (entry_id, revision, revision_id, snapshot)
           VALUES ('K1', 3, 'KR3', '{\"id\":\"K1\",\"revision\":3,\"revisionId\":\"KR3\",\"title\":\"T3\",\"bodyMarkdown\":\"c\"}');
         UPDATE knowledge_entries SET head_revision = 3, version = 3 WHERE id = 'K1';",
    );
    assert_eq!(pass(&b, &mut a), (1, 0), "{:?}", inbox(&a));
}

#[test]
fn an_external_mirror_is_staged_until_its_block_arrives() {
    let mut a = machine("block-a", 1);
    // 大镜像外置（§5.11）：描述超过 160 KiB。
    let big = "x".repeat(170 * 1024);
    write(
        &mut a,
        &format!(
            "INSERT INTO objectives (project_id, id, local_no, title, description, status, created_at, updated_at)
               VALUES ('{P}', 'OBJ', 1, 'o', '{big}', 'ACTIVE', '{T}', '{T}');"
        ),
    );
    let (stream, inc) = sent(&a).remove(0);
    assert!(!inc.blocks.is_empty());
    let mut b = machine("block-b", 2);
    let lost = Incoming {
        rec: inc.rec.clone(),
        blocks: vec![None; inc.blocks.len()],
    };
    let r = deliver(&mut b, &[(stream.clone(), lost)], &ctx());
    assert_eq!((r.applied, r.staged), (0, 1));
    assert_eq!(inbox(&b)[0].3.as_deref(), Some("MISSING_BLOCK"));
    // 补读到块：拼回、校验后应用。
    let r = deliver(&mut b, &[(stream, inc)], &ctx());
    assert_eq!((r.applied, r.staged), (1, 0));
    assert_eq!(
        count(&b, "SELECT length(description) FROM objectives"),
        170 * 1024
    );
    assert_eq!(heads(&a), heads(&b));
}

/// 缺块的那个版本已经被更新的版本取代：不再等它，同一条记录里读得出的部分照样落库。
#[test]
fn a_missing_block_is_not_waited_for_once_a_newer_version_is_here() {
    let mut a = machine("superseded-a", 1);
    let big = "x".repeat(170 * 1024);
    write(
        &mut a,
        &format!(
            "INSERT INTO objectives (project_id, id, local_no, title, description, status, created_at, updated_at)
               VALUES ('{P}', 'BIG', 1, 'o', '{big}', 'ACTIVE', '{T}', '{T}'),
                      ('{P}', 'SMALL', 2, 'readable', '', 'ACTIVE', '{T}', '{T}');"
        ),
    );
    write(
        &mut a,
        "UPDATE objectives SET description = 'short' WHERE id = 'BIG'",
    );
    let mut all = sent(&a);
    let (stream, newer) = all.remove(1);
    let (_, inc) = all.remove(0);
    let lost = Incoming {
        blocks: vec![None; inc.blocks.len()],
        rec: inc.rec,
    };
    let mut b = machine("superseded-b", 2);
    let r = deliver(&mut b, &[(stream.clone(), lost)], &ctx());
    assert_eq!((r.applied, r.staged), (0, 1));
    assert_eq!(count(&b, "SELECT count(*) FROM objectives"), 0);
    deliver(&mut b, &[(stream, newer)], &ctx());
    assert_eq!(
        count(
            &b,
            "SELECT count(*) FROM objectives WHERE description = 'short' OR title = 'readable'"
        ),
        2,
        "{:?}",
        inbox(&b)
    );
    assert_eq!(heads(&a), heads(&b));
}

#[test]
#[ignore = "自动改号暂不启用（number::AUTO_RENUMBER = false，用户决定收窄范围）：编号相撞只暂存，见 a_collision_in_my_own_segment_stays_staged_while_auto_renumber_is_off"]
fn a_remote_number_colliding_in_my_segment_is_renumbered_by_me_and_flows_back() {
    // S2 是这个编号段的 owner。A（S1）写了一条用 S2 段编号的任务（克隆或恢复造成），B（S2）先写了同号的另一条。
    let mut a = machine("number-a", 1);
    let mut b = machine("number-b", 2);
    small_writes(&mut a);
    sync(&a, &mut b);
    write(&mut b, &task_sql("WB", 3_000_001));
    std::thread::sleep(std::time::Duration::from_millis(3));
    write(&mut a, &task_sql("WA", 3_000_001));
    let r = sync(&a, &mut b);
    assert_eq!((r.renumbered, r.staged), (1, 0), "{:?}", inbox(&b));
    // cr 较小的（B 先写的 WB）保留；WA 改成本段下一个号，旧号进对照表。
    let no = |c: &Connection, id: &str| -> i64 {
        c.query_row("SELECT local_no FROM work_items WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    };
    assert_eq!(no(&b, "WB"), 3_000_001);
    assert_eq!(no(&b, "WA"), 3_000_002);
    assert_eq!(
        count(
            &b,
            "SELECT count(*) FROM sync_aliases WHERE old_key = 'AAA-S2-T-0001' AND entity_id = 'WA' AND src = 'RENUMBER'"
        ),
        1
    );
    // 改号与 ali 事实发出去，A 能独立落库（改号写入带完整镜像）。
    sync(&b, &mut a);
    assert_eq!(no(&a, "WB"), 3_000_001);
    assert_eq!(no(&a, "WA"), 3_000_002);
    assert_eq!(
        count(
            &a,
            "SELECT count(*) FROM sync_aliases WHERE entity_id = 'WA'"
        ),
        1
    );
    assert_eq!(heads(&a), heads(&b));
}

#[test]
#[ignore = "自动改号暂不启用（number::AUTO_RENUMBER = false，用户决定收窄范围）：编号相撞只暂存，见 a_collision_in_my_own_segment_stays_staged_while_auto_renumber_is_off"]
fn when_my_own_row_is_the_later_one_i_give_up_its_number() {
    let mut a = machine("yield-a", 1);
    let mut b = machine("yield-b", 2);
    small_writes(&mut a);
    sync(&a, &mut b);
    write(&mut a, &task_sql("WA", 3_000_001));
    std::thread::sleep(std::time::Duration::from_millis(3));
    write(&mut b, &task_sql("WB", 3_000_001));
    let r = sync(&a, &mut b);
    assert_eq!((r.renumbered, r.staged), (1, 0), "{:?}", inbox(&b));
    let no = |c: &Connection, id: &str| -> i64 {
        c.query_row("SELECT local_no FROM work_items WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    };
    assert_eq!((no(&b, "WA"), no(&b, "WB")), (3_000_001, 3_000_002));
    sync(&b, &mut a);
    assert_eq!((no(&a, "WA"), no(&a, "WB")), (3_000_001, 3_000_002));
    assert_eq!(heads(&a), heads(&b));
}

#[test]
fn a_collision_outside_my_segment_waits_for_its_owner() {
    // 段 owner 是 S3：B（S2）只暂存，不改号。
    let mut a = machine("owner-a", 1);
    let mut b = machine("owner-b", 2);
    small_writes(&mut a);
    sync(&a, &mut b);
    write(&mut b, &task_sql("WB", 4_000_001));
    write(&mut a, &task_sql("WA", 4_000_001));
    let r = sync(&a, &mut b);
    assert_eq!((r.renumbered, r.staged), (0, 1));
    assert_eq!(
        inbox(&b)
            .iter()
            .filter(|e| e.3.as_deref() == Some("NUMBER"))
            .count(),
        1
    );
}

#[test]
fn concurrent_review_requests_materialize_only_the_effective_one_whatever_the_order() {
    let mut a = machine("review-a", 1);
    let mut b = machine("review-b", 2);
    populate(&mut a);
    sync(&a, &mut b);
    // 两台各自为同一个 REVIEW 任务 W3 建请求（离线时），各自提交。
    let req = |id: &str, no: i64| {
        format!(
            "DELETE FROM review_submissions; DELETE FROM review_requests;
             INSERT INTO review_requests (project_id, id, local_no, review_work_item_id, parent_work_item_id, parent_checklist_id,
                 parent_checklist_version, parent_checklist_digest, expected_candidate_hashes_json, created_by_agent_id, created_by_session_id, created_at, op_id)
               VALUES ('{P}', '{id}', {no}, 'W3', 'W1', 'CK1', 0, 'd', '[]', 'claude', 'S1', '{T}', 'op-{id}');"
        )
    };
    // 本机物化规则下每个 REVIEW 任务只有一行：这里直接换掉本机的行，模拟各自离线建请求。
    {
        let tx = a.transaction().unwrap();
        tx.execute_batch("INSERT INTO sync_applying VALUES (1);")
            .unwrap();
        tx.execute_batch(&req("XX", 99)).unwrap();
        tx.execute_batch("DELETE FROM sync_applying;").unwrap();
        tx.execute_batch(&req("RRA", 2)).unwrap();
        atm_store::sync::flush(&tx).unwrap();
        tx.commit().unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(3));
    {
        let tx = b.transaction().unwrap();
        tx.execute_batch("INSERT INTO sync_applying VALUES (1);")
            .unwrap();
        tx.execute_batch(&req("XX", 99)).unwrap();
        tx.execute_batch("DELETE FROM sync_applying;").unwrap();
        tx.execute_batch(&req("RRB", 2_000_001)).unwrap();
        atm_store::sync::flush(&tx).unwrap();
        tx.commit().unwrap();
    }
    sync(&a, &mut b);
    sync(&b, &mut a);
    // 生效请求 = r 最大的（B 后写），两台相同；两条事实都在 sync_rows。
    assert_eq!(
        rows(&a, "review_requests", "id"),
        vec!["[\"RRB\"]".to_owned()]
    );
    assert_eq!(
        rows(&b, "review_requests", "id"),
        vec!["[\"RRB\"]".to_owned()]
    );
    for c in [&a, &b] {
        assert_eq!(
            count(
                c,
                "SELECT count(*) FROM sync_rows WHERE unit_key LIKE 'rr|%'"
            ),
            3
        );
    }
}

#[test]
#[ignore = "自动改号暂不启用（number::AUTO_RENUMBER = false，用户决定收窄范围）：编号相撞只暂存，见 a_collision_in_my_own_segment_stays_staged_while_auto_renumber_is_off"]
fn a_third_machine_that_saw_both_numbers_converges_after_the_renumber() {
    // C 不是段 owner，也从没见过 WA 这一行：WA 的原事务因相撞暂存，owner（B）的改号事务要能独立落库，
    // 所以它带着 WA 的状态组（`fw`），否则两条事务互相等。
    let mut a = machine("third-a", 1);
    let mut b = machine("third-b", 2);
    let mut c = machine("third-c", 3);
    small_writes(&mut a);
    sync(&a, &mut b);
    sync(&a, &mut c);
    write(&mut b, &task_sql("WB", 3_000_001));
    std::thread::sleep(std::time::Duration::from_millis(3));
    write(&mut a, &task_sql("WA", 3_000_001));
    sync(&b, &mut c);
    let r = sync(&a, &mut c);
    assert_eq!(r.staged, 1, "WA 等 owner 改号：{:?}", inbox(&c));
    sync(&a, &mut b);
    let r = sync(&b, &mut c);
    assert_eq!(r.staged, 0, "{:?}", inbox(&c));
    assert_eq!(
        rows(&c, "work_items", "id, local_no"),
        rows(&b, "work_items", "id, local_no")
    );
    assert_eq!(heads(&b), heads(&c));
}

#[test]
#[ignore = "自动改号暂不启用（number::AUTO_RENUMBER = false，用户决定收窄范围）：编号相撞只暂存，见 a_collision_in_my_own_segment_stays_staged_while_auto_renumber_is_off"]
fn a_renumbered_row_is_rematerialized_even_when_the_staged_record_changes_nothing_else() {
    // 远端只改了 WA 的编号（只有 wic 一个 op），撞上本段的 WB；本机改号后 wic 头已是改号版本，暂存事务的 op
    // 不再胜出，但 WA 这一行仍要按头版本重新物化，否则本机行停在旧编号。
    let mut a = machine("rematerialize-a", 1);
    let mut b = machine("rematerialize-b", 2);
    small_writes(&mut a);
    sync(&a, &mut b);
    write(&mut b, &task_sql("WB", 3_000_001));
    let hlc = (Ctx::now().now_ms as u64 + 1_000_000) << 16;
    let r1 = rev(hlc, 5, 1);
    let r2 = rev(hlc + 1, 5, 2);
    let wic = |no: i64| {
        json!({"local_no": no, "parent_id": null, "objective_id": "OBJ", "milestone_id": null, "type": "TASK",
            "title": "t", "description": "", "acceptance_json": "[]", "priority": "NORMAL", "sort_key": 0, "target_date": null,
            "weight": 1, "verification_required": 0, "created_by_agent_id": null, "created_by_session_id": null, "created_at": T})
    };
    let wis = json!({"status": "BACKLOG", "phase": "BACKLOG", "waiting_on": null, "started_at": null, "completed_at": null,
        "assignee_agent_id": null, "claimed_by_session_id": null, "claim_lease_until": null, "reported_progress": null,
        "blocked_reason": null, "waiting_for": null, "cancel_reason": null, "duplicate_of_id": null,
        "superseded_by_id": null, "assigned_site": null});
    let create = record(
        1,
        hlc,
        vec![
            l_op("wic", "WA", r1, None, Some(r1), wic(3_000_005)),
            l_op("wis", "WA", r1, None, None, wis),
        ],
    );
    let renumber = record(
        2,
        hlc + 1,
        vec![l_op("wic", "WA", r2, Some(r1), Some(r1), wic(3_000_001))],
    );
    let now = Ctx::now();
    assert_eq!(one(&mut b, create, &now), Outcome::Applied);
    assert_eq!(one(&mut b, renumber, &now), Outcome::Staged(Stage::Number));
    let r = apply::apply_ready(&mut b, &now).unwrap();
    assert_eq!((r.renumbered, r.staged), (1, 0), "{:?}", inbox(&b));
    let row: i64 = b
        .query_row("SELECT local_no FROM work_items WHERE id = 'WA'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let head: String = b
        .query_row(
            "SELECT mirror_json FROM sync_heads WHERE unit_key = 'wic|\"WA\"'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let head: Value = serde_json::from_str(&head).unwrap();
    assert_eq!(Some(row), head["local_no"].as_i64());
    assert_ne!(row, 3_000_001);
}

// ---------- 第 1 轮评审 ----------

fn record_sql(id: &str, no: i64) -> String {
    format!(
        "INSERT INTO records (project_id, id, local_no, kind, title, summary, importance, status, actor, created_at, updated_at)
           VALUES ('{P}', '{id}', {no}, 'FACT', 'r', 's', 'NORMAL', 'ACTIVE', 'claude', '{T}', '{T}')"
    )
}

/// R1-3：同一版本换了 `(stream, q)` 再交付（另一化身重编、迟到的旧流）不改原始状态，也不碰业务行：范围关闭期间
/// 本机对这一行的修改保留。
#[test]
fn a_version_delivered_again_leaves_a_local_change_made_while_the_scope_was_closed() {
    let mut a = machine("closed-a", 1);
    let mut b = machine("closed-b", 2);
    write(&mut a, &record_sql("R1", 1));
    sync(&a, &mut b);
    write(
        &mut b,
        &format!("DELETE FROM sync_scope WHERE project_id = '{P}' AND scope = 'records'"),
    );
    write(
        &mut b,
        "UPDATE records SET status = 'SUPERSEDED' WHERE id = 'R1'",
    );
    let again = sent(&a).remove(0).1.rec;
    assert_eq!(one(&mut b, again, &ctx()), Outcome::Applied);
    let status: String = b
        .query_row("SELECT status FROM records WHERE id = 'R1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "SUPERSEDED");
}

/// 自动改号暂不启用：本机是编号段 owner 也不改号。相撞的事务稳定暂存 `NUMBER`（`missing_json` 记着相撞的两方，
/// 留给界面提示），不消耗计数器、不写改号事务与对照、不算进展，再跑一次驱动结果不变。本机行先写、后写两种都一样。
#[test]
fn a_collision_in_my_own_segment_stays_staged_while_auto_renumber_is_off() {
    for mine_first in [true, false] {
        let name = if mine_first { "first" } else { "later" };
        let mut a = machine(&format!("number-off-a-{name}"), 1);
        let mut b = machine(&format!("number-off-b-{name}"), 2);
        small_writes(&mut a);
        sync(&a, &mut b);
        let (first, second) = if mine_first {
            (&mut b, &mut a)
        } else {
            (&mut a, &mut b)
        };
        write(
            first,
            &task_sql(if mine_first { "WB" } else { "WA" }, 3_000_001),
        );
        std::thread::sleep(std::time::Duration::from_millis(3));
        write(
            second,
            &task_sql(if mine_first { "WA" } else { "WB" }, 3_000_001),
        );
        let counters = rows(&b, "counters", "name, next_value");
        let outbox = count(&b, "SELECT count(*) FROM sync_outbox");
        for _ in 0..2 {
            let r = sync(&a, &mut b);
            assert_eq!(
                (r.applied, r.renumbered, r.staged),
                (0, 0, 1),
                "{:?}",
                inbox(&b)
            );
        }
        let (reason, missing): (String, String) = b
            .query_row(
                "SELECT stage_reason, missing_json FROM sync_inbox WHERE state = 'STAGED'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(reason, "NUMBER");
        let missing: Value = serde_json::from_str(&missing).unwrap();
        assert_eq!(
            (
                missing["holder"].as_str(),
                missing["incoming"].as_str(),
                missing["local_no"].as_i64()
            ),
            (Some("WB"), Some("WA"), Some(3_000_001))
        );
        assert_eq!(rows(&b, "counters", "name, next_value"), counters);
        assert_eq!(count(&b, "SELECT count(*) FROM sync_outbox"), outbox);
        assert_eq!(count(&b, "SELECT count(*) FROM sync_aliases"), 0);
        assert_eq!(
            count(&b, "SELECT count(*) FROM work_items WHERE id = 'WA'"),
            0
        );
        assert_eq!(
            count(&b, "SELECT local_no FROM work_items WHERE id = 'WB'"),
            3_000_001
        );
    }
}
