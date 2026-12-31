//! 捕获用例（WI-03）共用的夹具：一个写满全部复制表的项目、加入机器空间、开范围、读发件表。
#![allow(dead_code)]

use atm_store::sync::outbox;
use atm_sync_protocol::desk::record::{Op, TxRecord};
use rusqlite::Connection;
use std::path::{Path, PathBuf};

pub const T: &str = "2026-12-10T00:00:00.000Z";
pub const INC: &str = "9f3c2a7b10e4d5c6";
pub const SITE: u16 = 3;

pub fn dir(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .join("target")
        });
    let dir = target.join("store-tests").join(format!("capture-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 项目 `id`：每张复制表至少一行，外加一条知识与一条事件。
pub fn seed(c: &Connection, id: &str, code: &str, g: i64) {
    c.execute_batch(&format!(
        "BEGIN;
         INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at) VALUES ({g}, 'PROJECT', '{id}', 'CREATED', 'E', '{T}');
         INSERT INTO projects (id, code, name, lifecycle, scope_gen, epoch, created_at, updated_at) VALUES ('{id}', '{code}', 'n', 'ACTIVE', {g}, 'E', '{T}', '{T}');
         INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at) VALUES ('{id}', 'OBJ', 1, 'o', 'ACTIVE', '{T}', '{T}');
         INSERT INTO milestones (project_id, id, local_no, objective_id, title, status, created_at, updated_at) VALUES ('{id}', 'MS', 1, 'OBJ', 'm', 'ACTIVE', '{T}', '{T}');
         INSERT INTO agents (project_id, id, display_name, client_kind, created_at, updated_at) VALUES ('{id}', 'claude', 'Claude', 'cli', '{T}', '{T}');
         INSERT INTO agent_sessions (project_id, id, agent_id, role, work_state, connection_state, started_at, updated_at)
           VALUES ('{id}', 'S1', 'claude', 'PRIMARY', 'IDLE', 'ONLINE', '{T}', '{T}');
         INSERT INTO work_items (project_id, id, local_no, objective_id, milestone_id, type, title, status, priority, created_at, updated_at, created_by_agent_id, created_by_session_id)
           VALUES ('{id}', 'W1', 1, 'OBJ', 'MS', 'TASK', 't', 'BACKLOG', 'NORMAL', '{T}', '{T}', 'claude', 'S1');
         INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('{id}', 'W2', 2, 'OBJ', 'TASK', 'u', 'BACKLOG', 'NORMAL', '{T}', '{T}');
         INSERT INTO work_items (project_id, id, local_no, objective_id, parent_id, type, title, status, priority, created_at, updated_at)
           VALUES ('{id}', 'W3', 3, 'OBJ', 'W1', 'REVIEW', 'r', 'BACKLOG', 'NORMAL', '{T}', '{T}');
         INSERT INTO work_item_relations (project_id, source_id, target_id, relation_type, created_at) VALUES ('{id}', 'W1', 'W2', 'BLOCKS', '{T}');
         INSERT INTO work_item_shelf (project_id, work_item_id, state, source, at, until) VALUES ('{id}', 'W3', 'SHELVED', 'USER', '{T}', '2027-01-02');
         INSERT INTO checklist_items (project_id, id, work_item_id, title, kind, status, weight, created_at, updated_at)
           VALUES ('{id}', 'CK1', 'W1', 'c', 'ACCEPTANCE', 'TODO', 1.5, '{T}', '{T}');
         INSERT INTO blockers (project_id, id, local_no, work_item_id, severity, title, status, actor, created_at, updated_at)
           VALUES ('{id}', 'B1', 1, 'W1', 'HIGH', 'b', 'ACTIVE', 'claude', '{T}', '{T}');
         INSERT INTO records (project_id, id, local_no, kind, title, summary, importance, status, actor, created_at, updated_at)
           VALUES ('{id}', 'R1', 1, 'FACT', 'r', 's', 'NORMAL', 'ACTIVE', 'claude', '{T}', '{T}');
         INSERT INTO records (project_id, id, local_no, kind, title, summary, importance, status, actor, scope, created_at, updated_at)
           VALUES ('{id}', 'RA', 2, 'VERIFICATION', 'a', 's', 'NORMAL', 'ACTIVE', 'claude', 'REVIEW_AUDIT', '{T}', '{T}');
         INSERT INTO progress_updates (project_id, id, work_item_id, percent, summary, summary_hash, actor, session_id, created_at)
           VALUES ('{id}', 'PU1', 'W1', 50.0, 'half', 'h', 'claude', 'S1', '{T}');
         INSERT INTO review_requests (project_id, id, local_no, review_work_item_id, parent_work_item_id, parent_checklist_id,
             parent_checklist_version, expected_candidate_hashes_json, created_by_agent_id, created_by_session_id, created_at, op_id)
           VALUES ('{id}', 'RR1', 1, 'W3', 'W1', 'CK1', 0, '[]', 'claude', 'S1', '{T}', 'op-rr');
         INSERT INTO review_submissions (project_id, id, local_no, request_id, verdict, reviewed_hashes_json, evidence_json, record_id,
             reviewer_agent_id, reviewer_session_id, review_task_version, parent_checklist_version, created_at, op_id)
           VALUES ('{id}', 'RS1', 1, 'RR1', 'APPROVED', '[]', '[]', 'RA', 'claude', 'S1', 0, 0, '{T}', 'op-rs');
         INSERT INTO handoffs (project_id, id, work_item_id, from_session_id, to_agent_id, summary, next_action, created_at)
           VALUES ('{id}', 'HO1', 'W1', 'S1', 'claude', 's', 'n', '{T}');
         INSERT INTO project_updates (project_id, id, health, summary, from_sequence, to_sequence, status, actor, created_at, updated_at)
           VALUES ('{id}', 'PUP1', 'ON_TRACK', 's', 0, 0, 'DRAFT', 'claude', '{T}', '{T}');
         COMMIT;"
    ))
    .unwrap();
}

pub fn knowledge(c: &Connection) {
    c.execute_batch(
        "BEGIN;
         INSERT INTO knowledge_entries (id, slug, head_revision, version) VALUES ('K1', 'old', 1, 1);
         INSERT INTO knowledge_revisions (entry_id, revision, revision_id, snapshot)
           VALUES ('K1', 1, 'KR1', '{\"id\":\"K1\",\"revision\":1,\"revisionId\":\"KR1\",\"title\":\"T\",\"weight\":1.0}');
         COMMIT;",
    )
    .unwrap();
}

/// 一个新库：项目 P1（全部表）、P2（另一个项目）、一条知识。没有加入机器空间。
pub fn world(name: &str) -> Connection {
    let d = dir(name);
    let c = atm_store::open(&d.join("atm.sqlite")).unwrap();
    seed(&c, "P1", "AAA", 1);
    seed(&c, "P2", "BBB", 2);
    knowledge(&c);
    c
}

/// 加入机器空间（本机 site 3）。
pub fn join(c: &Connection) {
    c.execute(
        &format!(
            "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
             VALUES (1, 'SP', 'pc-000000000001', {SITE}, '{INC}', 1, '0000000000000000', 'ACTIVE', '{T}')"
        ),
        [],
    )
    .unwrap();
}

/// 开范围。
pub fn capture(c: &Connection, project: &str, scopes: &[&str]) {
    for s in scopes {
        c.execute("INSERT INTO sync_scope VALUES (?1, ?2)", [project, s])
            .unwrap();
    }
}

/// 已加入空间、P1 开着 base 的新库。
pub fn synced(name: &str) -> Connection {
    let c = world(name);
    join(&c);
    capture(&c, "P1", &["base"]);
    c
}

#[derive(Debug)]
pub struct Out {
    pub seq: i64,
    pub ltx: String,
    pub project: String,
    pub part: i64,
    pub stream: String,
    pub q: i64,
    pub time_source: String,
    pub rec: TxRecord,
    pub blocks: Vec<Vec<u8>>,
}

pub fn outbox(c: &Connection) -> Vec<Out> {
    c.prepare(
        "SELECT seq, ltx, project_id, part, stream, q, time_source, tx_json FROM sync_outbox ORDER BY seq",
    )
    .unwrap()
    .query_map([], |r| {
        let json: String = r.get(7)?;
        let (rec, blocks) = outbox::wire(&json).unwrap();
        Ok(Out {
            seq: r.get(0)?,
            ltx: r.get(1)?,
            project: r.get(2)?,
            part: r.get(3)?,
            stream: r.get(4)?,
            q: r.get(5)?,
            time_source: r.get(6)?,
            rec,
            blocks,
        })
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

/// 发件表里全部 op（按记录顺序）。
pub fn ops(c: &Connection) -> Vec<Op> {
    outbox(c).into_iter().flat_map(|o| o.rec.ops).collect()
}

/// `(t, id)` 的 op。
pub fn op<'a>(ops: &'a [Op], t: &str, id: &serde_json::Value) -> Option<&'a Op> {
    ops.iter().find(|o| o.t == t && &o.id == id)
}

pub fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// 在一个事务里做 `sql`、flush、提交。
pub fn write(c: &mut Connection, sql: &str) -> atm_store::sync::Flushed {
    let tx = c.transaction().unwrap();
    tx.execute_batch(sql).unwrap();
    let f = atm_store::sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    f
}
