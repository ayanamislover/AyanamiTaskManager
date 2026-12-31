//! 整库备份与按范围恢复的验收（W1e）。
//!
//! 时间线照 05 M-06 / 10 R4 / P2-07：备份 → 继续写 → 恢复，检查工作数据回退、序号与编号不回退、
//! 身份不回退、回执原地变墓碑、全局流打撤销标记、其他范围不受影响、失败时什么都不变。

use atm_store::backup::{
    BackupError, CREATING_DIR, PENDING_SCAN_LIMIT, PendingCount, SWEEP_MAX_ENTRIES, WITHDRAWN_DIR,
    Withdrawal, artifacts_root, attachment_lock_waiters, create_backup, prune_backup,
    sweep_withdrawn, verify_backup, withdrawn_pending,
};
use atm_store::events::{NewEvent, append_event, next_number};
use atm_store::restore::{
    PROJECT_TABLES, PROJECT_TABLES_HANDLED_ELSEWHERE, RestoreOptions, SWAP_EXIT_CODE, ScopeRef,
    ScopeRestored, SwapStep, current_generation, ensure_generation, finish_attachment_swaps,
    inject_swap_exit, inject_swap_fault, restore_knowledge, restore_project,
    with_project_attachments,
};
use atm_store::search::{
    Doc, Scope, check_fts, match_docs, rebuild_knowledge_fts, terms, upsert_doc,
};
use atm_store::{Config, Store};
use rusqlite::{OptionalExtension, Transaction, params};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const T0: &str = "2026-10-03T00:00:00.000Z";
const T1: &str = "2026-10-03T01:00:00.000Z";
const T2: &str = "2026-10-03T02:00:00.000Z";
const T3: &str = "2026-10-03T03:00:00.000Z";

struct World {
    store: Store,
    backups: PathBuf,
}

fn world(name: &str) -> World {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .join("target")
        });
    let dir = target.join("store-tests").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let store = Store::open(
        &dir.join("atm.sqlite"),
        Config {
            write_budget: Duration::from_secs(30),
            ..Config::default()
        },
    )
    .unwrap();
    store
        .write(|tx| {
            tx.execute_batch(&format!(
                "INSERT INTO app_meta (singleton, schema_version, data_root_id, generation, instance_epoch, scope_gen_counter, created_at, updated_at)
                   VALUES (1, 1, 'ROOT', 'G', 'EPOCH-1', 3, '{T0}', '{T0}');
                 INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at) VALUES
                   (1, 'PROJECT', 'PA', 'CREATED', 'EA', '{T0}'),
                   (2, 'PROJECT', 'PB', 'CREATED', 'EB', '{T0}'),
                   (3, 'KNOWLEDGE', 'KDB', 'CREATED', 'EK', '{T0}');
                 INSERT INTO knowledge_meta (singleton, database_id, generation, sequence, scope_gen) VALUES (1, 'KDB', 'KG0', 0, 3);"
            ))?;
            for (id, g, e) in [("PA", 1, "EA"), ("PB", 2, "EB")] {
                tx.execute(
                    "INSERT INTO projects (id, code, name, lifecycle, health, meta_version, scope_gen, epoch, created_at, updated_at)
                     VALUES (?1, ?1, ?1, 'ACTIVE', 'ON_TRACK', 0, ?2, ?3, ?4, ?4)",
                    params![id, g, e, T0],
                )?;
                tx.execute(
                    "INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at) VALUES (?1, 'OBJ', 1, 'o', 'ACTIVE', ?2, ?2)",
                    params![id, T0],
                )?;
                tx.execute("INSERT INTO counters (project_id, name, next_value) VALUES (?1, 'work_item', 1)", [id])?;
                tx.execute(
                    "INSERT INTO agents (project_id, id, display_name, client_kind, created_at, updated_at) VALUES (?1, 'claude', 'Claude', 'cli', ?2, ?2)",
                    params![id, T0],
                )?;
            }
            session(tx, "PA", "S0", None, T0)?;
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
    World {
        store,
        backups: dir.join("backups"),
    }
}

fn session(
    tx: &Transaction<'_>,
    project: &str,
    id: &str,
    predecessor: Option<&str>,
    at: &str,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO agent_sessions (project_id, id, agent_id, role, work_state, connection_state, started_at, updated_at, predecessor_session_id)
         VALUES (?1, ?2, 'claude', 'PRIMARY', 'IDLE', 'ONLINE', ?3, ?3, ?4)",
        params![project, id, at, predecessor],
    )
    .map(|_| ())
}

/// 一次典型的项目写入：取编号、建任务、记事件（带全局镜像）、写搜索文档、写回执。
/// 返回任务 id。`claim` 给出时由该 session 领取，并把它的工作指针指向这个任务。
fn task(w: &World, project: &str, word: &str, op: &str, claim: Option<&str>, at: &str) -> String {
    let (project, word, op, claim, at) = (
        project.to_string(),
        word.to_string(),
        op.to_string(),
        claim.map(str::to_string),
        at.to_string(),
    );
    w.store
        .write(move |tx| {
            let no = next_number(tx, &project, "work_item").unwrap();
            let id = format!("{project}-W{no}");
            tx.execute(
                "INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, claimed_by_session_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'OBJ', 'TASK', ?4, 'BACKLOG', 'NORMAL', ?5, ?6, ?6)",
                params![project, id, no, word, claim, at],
            )?;
            if let Some(s) = &claim {
                tx.execute(
                    "UPDATE agent_sessions SET current_work_item_id = ?3, work_state = 'WORKING' WHERE project_id = ?1 AND id = ?2",
                    params![project, s, id],
                )?;
            }
            append_event(
                tx,
                &NewEvent {
                    project_id: &project,
                    kind: "work.created",
                    actor_type: "AGENT",
                    actor_id: "claude",
                    session_id: claim.as_deref(),
                    aggregate_type: "WORK_ITEM",
                    aggregate_id: &id,
                    correlation_id: None,
                    op_id: Some(&op),
                    payload_json: "{}",
                    at: &at,
                },
            )
            .unwrap();
            let key = format!("{project}-T-{no:04}");
            upsert_doc(
                tx,
                &Doc { project_id: &project, entity_type: "WORK_ITEM", entity_id: &id, entity_key: &key, title: &word, body: "", updated_at: &at },
            )?;
            receipt(tx, "PROJECT", &project, ("SESSION", "S0"), &op, None, at.as_str())?;
            Ok::<_, rusqlite::Error>(id)
        })
        .unwrap()
}

fn receipt(
    tx: &Transaction<'_>,
    kind: &str,
    scope: &str,
    ns: (&str, &str),
    op: &str,
    call: Option<(&str, &str, &str)>,
    at: &str,
) -> rusqlite::Result<()> {
    // GLOBAL 回执没有世代（P1-01）。
    let g: Option<i64> = if kind == "GLOBAL" {
        None
    } else {
        tx.query_row("SELECT max(gen) FROM scope_generations", [], |r| r.get(0))?
    };
    tx.execute(
        "INSERT INTO idempotency_receipts (scope_kind, scope_id, ns_kind, ns_id, op_id, operation, fp_v, fp_family, fingerprint,
                                           receipt_json, scope_generation, created_at, call_principal_kind, call_principal_id, call_operation)
         VALUES (?1, ?2, ?3, ?4, ?5, 'op', 2, 'canon-v2', 'fp', '{}', ?6, ?7, ?8, ?9, ?10)",
        params![kind, scope, ns.0, ns.1, op, g, at, call.map(|c| c.0), call.map(|c| c.1), call.map(|c| c.2)],
    )
    .map(|_| ())
}

fn call(w: &World, project: &str, principal: &str, op: &str) {
    let (project, principal, op) = (project.to_string(), principal.to_string(), op.to_string());
    w.store
        .write(move |tx| {
            receipt(
                tx,
                "PROJECT",
                &project,
                ("CALL", &principal),
                &op,
                Some(("AGENT", &principal, "begin")),
                T0,
            )
        })
        .unwrap();
}

fn q<T: rusqlite::types::FromSql + Send + 'static>(
    w: &World,
    sql: &str,
    p: Vec<String>,
) -> Option<T> {
    let sql = sql.to_string();
    w.store
        .read(move |tx| {
            tx.query_row(&sql, rusqlite::params_from_iter(p), |r| r.get(0))
                .optional()
        })
        .unwrap()
}

fn i(w: &World, sql: &str, p: &[&str]) -> i64 {
    q::<i64>(w, sql, p.iter().map(|s| s.to_string()).collect()).unwrap_or(-1)
}

fn s(w: &World, sql: &str, p: &[&str]) -> Option<String> {
    q::<Option<String>>(w, sql, p.iter().map(|s| s.to_string()).collect()).flatten()
}

fn receipt_state(w: &World, op: &str) -> (String, Option<i64>) {
    let op = op.to_string();
    w.store
        .read(move |tx| {
            tx.query_row(
                "SELECT state, tombstoned_by_gen FROM idempotency_receipts WHERE op_id = ?1",
                [op],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .unwrap()
}

fn opts(w: &World) -> RestoreOptions<'_> {
    RestoreOptions {
        backups_root: &w.backups,
        at: T3,
        pin_until: "2026-10-04T00:00:00.000Z",
        budget: Duration::from_secs(60),
    }
}

fn backup(w: &World) -> String {
    create_backup(&w.store, &w.backups, "MANUAL", T1)
        .unwrap()
        .id
}

fn search(w: &World, word: &str, project: &'static str) -> usize {
    let t = terms(word).unwrap();
    w.store
        .read(move |tx| match_docs(tx, &t, &Scope::Project(project), 50))
        .unwrap()
        .len()
}

fn attachment(w: &World, project: &str, name: &str, body: &str) {
    let dir = artifacts_root(w.store.path()).join(project);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), body).unwrap();
}

fn files(dir: &Path) -> Vec<(String, String)> {
    let mut out: Vec<_> = fs::read_dir(dir)
        .map(|it| {
            it.filter_map(|e| e.ok())
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().into_owned(),
                        fs::read_to_string(e.path()).unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// 去掉 `\\?\`：store 内部按钉住的真实位置读写，那是完整写法（peer W6 r4 P2-01）；用例按普通写法比。
fn plain(p: &Path) -> PathBuf {
    p.to_str()
        .and_then(|s| s.strip_prefix(r"\\?\"))
        .map_or_else(|| p.to_path_buf(), PathBuf::from)
}

/// 记录下来的移动，路径按 [`plain`] 比。
fn plain_ops(ops: Vec<atm_install_state::durable::Op>) -> Vec<atm_install_state::durable::Op> {
    use atm_install_state::durable::Op;
    ops.into_iter()
        .map(|op| match op {
            Op::Move { from, to, flags } => Op::Move {
                from: plain(&from),
                to: plain(&to),
                flags,
            },
            other => other,
        })
        .collect()
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// 备份里登记的附件路径，以及其中一个文件的内容。
fn backed_up(w: &World, id: &str, file: &str) -> (Vec<String>, String) {
    let vb = verify_backup(&w.store, &w.backups, id).unwrap();
    let paths = vb.attachments.iter().map(|f| f.path.clone()).collect();
    let body = fs::read_to_string(vb.artifacts_dir().join(file)).unwrap();
    (paths, body)
}

fn healthy(w: &World) {
    w.store
        .write(|tx| {
            let ok: String = tx.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
            assert_eq!(ok, "ok");
            let fk: i64 =
                tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(fk, 0, "dangling references after restore");
            let guard: i64 =
                tx.query_row("SELECT count(*) FROM restore_guard", [], |r| r.get(0))?;
            assert_eq!(guard, 0);
            let attached: i64 = tx.query_row(
                "SELECT count(*) FROM pragma_database_list WHERE name = 'bk'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(attached, 0, "the backup must be detached");
            check_fts(tx)?;
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
}

#[test]
fn a_project_restore_rewinds_work_but_not_numbers_identity_or_other_scopes() {
    let w = world("restore-timeline");
    let w1 = task(&w, "PA", "alpha", "op-1", Some("S0"), T0);
    task(&w, "PB", "bravo", "op-pb-1", None, T0);
    call(&w, "PA", "S0", "begin-1");
    attachment(&w, "PA", "a.txt", "v1");
    let b = backup(&w);
    let global_at_backup = i(&w, "SELECT global_seq FROM app_meta", &[]);
    let pa_seq_at_backup = i(&w, "SELECT project_seq FROM projects WHERE id = 'PA'", &[]);

    // 备份之后：新 session S1 接替 S0，建任务并开工；PB 继续写；附件改动；一次导入。
    w.store
        .write(|tx| session(tx, "PA", "S1", Some("S0"), T2))
        .unwrap();
    let w2 = task(&w, "PA", "beta", "op-2", Some("S1"), T2);
    task(&w, "PB", "charlie", "op-pb-2", None, T2);
    call(&w, "PA", "S1", "begin-2");
    // 备份之后的 GLOBAL 回执（quick.create、begin 的 NONE 分支）：不属于 PA，恢复 PA 不碰它们。
    w.store
        .write(|tx| {
            receipt(
                tx,
                "GLOBAL",
                "GLOBAL",
                ("ACTOR", "USER"),
                "quick-1",
                None,
                T2,
            )?;
            receipt(
                tx,
                "GLOBAL",
                "GLOBAL",
                ("CALL", "S1"),
                "begin-global",
                Some(("AGENT", "S1", "begin")),
                T2,
            )
        })
        .unwrap();
    attachment(&w, "PA", "a.txt", "v2");
    attachment(&w, "PA", "b.txt", "new");
    w.store
        .write(|tx| {
            tx.execute("INSERT INTO import_history (source_sha256, project_id, result_json, imported_at) VALUES ('sha-x', 'PA', '{}', ?1)", [T2])
        })
        .unwrap();
    // lineage（R3）：S2 是 S0 的同 role 后继，指向 S0 领取的 W1，保留；
    // R1 跨 role、S3 比前序还早开始，都不算 lineage，指向 W1 要清掉。
    w.store
        .write(|tx| {
            session(tx, "PA", "S2", Some("S0"), T2)?;
            session(tx, "PA", "S3", Some("S0"), "2026-10-02T00:00:00.000Z")?;
            tx.execute(
                "INSERT INTO agent_sessions (project_id, id, agent_id, role, work_state, connection_state, started_at, updated_at, predecessor_session_id)
                 VALUES ('PA', 'R1', 'claude', 'REVIEWER', 'IDLE', 'ONLINE', ?1, ?1, 'S0')",
                [T2],
            )?;
            tx.execute(
                "UPDATE agent_sessions SET current_work_item_id = 'PA-W1', work_state = 'WORKING' WHERE id IN ('S2', 'S3', 'R1')",
                [],
            )?;
            tx.execute("UPDATE projects SET health = 'AT_RISK' WHERE id = 'PA'", [])
        })
        .unwrap();
    let pa_seq_before = i(&w, "SELECT project_seq FROM projects WHERE id = 'PA'", &[]);
    let pb_before = (
        i(&w, "SELECT project_seq FROM projects WHERE id = 'PB'", &[]),
        i(&w, "SELECT scope_gen FROM projects WHERE id = 'PB'", &[]),
    );
    let receipts_before = i(&w, "SELECT count(*) FROM idempotency_receipts", &[]);
    let epoch_before = s(&w, "SELECT epoch FROM projects WHERE id = 'PA'", &[]);

    let out = restore_project(&w.store, &b, "PA", &opts(&w)).unwrap();
    assert_eq!(
        out.generation, 4,
        "a new generation above every existing one"
    );
    assert_eq!(
        (out.seq_before, out.seq_after),
        (pa_seq_before, pa_seq_before)
    );
    assert_eq!(
        (out.tombstoned, out.revived, out.imports_removed),
        (2, 0, 1)
    );
    assert_eq!(out.pointers_cleared, ["R1", "S1", "S3"]);

    // 工作数据回到备份时的样子。
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM work_items WHERE project_id = 'PA'",
            &[]
        ),
        1
    );
    assert_eq!(
        s(&w, "SELECT id FROM work_items WHERE project_id = 'PA'", &[]).as_deref(),
        Some(w1.as_str())
    );
    assert_eq!(
        (search(&w, "alpha", "PA"), search(&w, "beta", "PA")),
        (1, 0)
    );
    assert_eq!(
        i(
            &w,
            "SELECT max(seq) FROM events WHERE project_id = 'PA' AND type = 'work.created'",
            &[]
        ),
        pa_seq_at_backup
    );

    assert_eq!(
        s(&w, "SELECT health FROM projects WHERE id = 'PA'", &[]).as_deref(),
        Some("ON_TRACK"),
        "project meta comes from the backup"
    );
    assert_eq!(
        s(
            &w,
            "SELECT current_work_item_id FROM agent_sessions WHERE id = 'S2'",
            &[]
        )
        .as_deref(),
        Some("PA-W1"),
        "a same-role successor of the claimant keeps its pointer"
    );

    // 序号与编号不回退（R5）：下一个任务号是 3，不是 2。
    assert!(
        i(&w, "SELECT project_seq FROM projects WHERE id = 'PA'", &[]) > pa_seq_before,
        "restore events come after"
    );
    let next = w
        .store
        .write(|tx| next_number(tx, "PA", "work_item"))
        .unwrap();
    assert_eq!(next, 3);

    // 世代与 epoch。
    assert_eq!(
        i(&w, "SELECT scope_gen FROM projects WHERE id = 'PA'", &[]),
        4
    );
    assert_ne!(
        s(&w, "SELECT epoch FROM projects WHERE id = 'PA'", &[]),
        epoch_before
    );
    assert_eq!(
        s(
            &w,
            "SELECT reason || ':' || backup_id || ':' || seq_before FROM scope_generations WHERE gen = 4",
            &[]
        ),
        Some(format!("RESTORED:{b}:{pa_seq_before}"))
    );
    assert_eq!(
        i(&w, "SELECT version FROM projects WHERE id = 'PA'", &[]),
        1
    );

    // 回执：备份里的有效，之后的原地变墓碑；行数不变，调用索引四列原样（P2-07）。
    assert_eq!(receipt_state(&w, "op-1"), ("VALID".into(), None));
    assert_eq!(receipt_state(&w, "op-2"), ("TOMBSTONED".into(), Some(4)));
    assert_eq!(receipt_state(&w, "begin-1"), ("VALID".into(), None));
    assert_eq!(receipt_state(&w, "begin-2"), ("TOMBSTONED".into(), Some(4)));
    assert_eq!(receipt_state(&w, "quick-1"), ("VALID".into(), None));
    assert_eq!(receipt_state(&w, "begin-global"), ("VALID".into(), None));
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM idempotency_receipts WHERE scope_kind = 'GLOBAL' AND scope_generation IS NULL",
            &[]
        ),
        2
    );
    assert_eq!(
        i(&w, "SELECT count(*) FROM idempotency_receipts", &[]),
        receipts_before
    );
    assert_eq!(
        s(&w, "SELECT call_principal_kind || call_principal_id || call_operation FROM idempotency_receipts WHERE op_id = 'begin-2'", &[]).as_deref(),
        Some("AGENTS1begin")
    );

    // 其他项目不受影响。
    assert_eq!(receipt_state(&w, "op-pb-2"), ("VALID".into(), None));
    assert_eq!(
        (
            i(&w, "SELECT project_seq FROM projects WHERE id = 'PB'", &[]),
            i(&w, "SELECT scope_gen FROM projects WHERE id = 'PB'", &[])
        ),
        pb_before
    );
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM work_items WHERE project_id = 'PB'",
            &[]
        ),
        2
    );

    // 全局流：PA 在备份点之后的行标上本次世代，之前的和 PB 的不动；本次恢复自己的事件不算撤销。
    let g = global_at_backup.to_string();
    assert!(
        i(
            &w,
            "SELECT count(*) FROM global_feed WHERE project_id = 'PA' AND global_seq > ?1 AND type = 'work.created'",
            &[&g]
        ) >= 1
    );
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM global_feed WHERE project_id = 'PA' AND global_seq > ?1 AND type = 'work.created' AND undone_by_restore_gen IS NOT 4",
            &[&g]
        ),
        0
    );
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM global_feed WHERE global_seq <= ?1 AND undone_by_restore_gen IS NOT NULL",
            &[&g]
        ),
        0
    );
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM global_feed WHERE project_id = 'PB' AND undone_by_restore_gen IS NOT NULL",
            &[]
        ),
        0
    );
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM global_feed WHERE type = 'project.restored' AND undone_by_restore_gen IS NULL",
            &[]
        ),
        1
    );
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM global_feed WHERE type = 'backup.restored' AND aggregate_id = ?1",
            &[&b]
        ),
        1
    );

    // 身份不回退：S1 还在；它的工作指针指向被撤销的任务，已清掉并记事件；S0 的指针不动（R4′）。
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM agent_sessions WHERE project_id = 'PA'",
            &[]
        ),
        5,
        "sessions created after the backup are kept"
    );
    assert_eq!(
        s(
            &w,
            "SELECT current_work_item_id FROM agent_sessions WHERE id = 'S1'",
            &[]
        ),
        None
    );
    assert_eq!(
        s(
            &w,
            "SELECT work_state FROM agent_sessions WHERE id = 'S1'",
            &[]
        )
        .as_deref(),
        Some("IDLE")
    );
    assert_eq!(
        s(
            &w,
            "SELECT current_work_item_id FROM agent_sessions WHERE id = 'S0'",
            &[]
        ),
        Some(w1.clone())
    );
    assert_eq!(
        s(
            &w,
            "SELECT payload_json ->> '$.workItemId' FROM events WHERE type = 'session.work_pointer_cleared' AND session_id = 'S1'",
            &[]
        ),
        Some(w2.clone())
    );

    // 导入记录、附件回到备份时的样子。
    assert_eq!(i(&w, "SELECT count(*) FROM import_history", &[]), 0);
    assert_eq!(
        files(&artifacts_root(w.store.path()).join("PA")),
        [("a.txt".to_string(), "v1".to_string())]
    );

    // PRE_RESTORE 已登记且可用；选中的备份已固定。
    assert_eq!(
        s(
            &w,
            "SELECT kind FROM backups WHERE id = ?1",
            &[&out.pre_restore_backup_id]
        )
        .as_deref(),
        Some("PRE_RESTORE")
    );
    verify_backup(&w.store, &w.backups, &out.pre_restore_backup_id).unwrap();
    assert!(s(&w, "SELECT pinned_until FROM backups WHERE id = ?1", &[&b]).is_some());
    healthy(&w);
}

#[test]
fn consecutive_restores_keep_earlier_tombstones_and_revive_what_the_backup_holds() {
    let w = world("restore-twice");
    task(&w, "PA", "one", "op-1", None, T0);
    let b1 = backup(&w);
    task(&w, "PA", "two", "op-2", None, T1);
    let b2 = backup(&w);
    task(&w, "PA", "three", "op-3", None, T2);
    attachment(&w, "PA", "late.txt", "after b2");

    let first = restore_project(&w.store, &b1, "PA", &opts(&w)).unwrap();
    assert_eq!(first.tombstoned, 2);
    let at_first = s(
        &w,
        "SELECT tombstoned_at FROM idempotency_receipts WHERE op_id = 'op-2'",
        &[],
    );

    assert_eq!(mark(&w, "PA-W2"), Some(first.generation));
    let again = restore_project(&w.store, &b1, "PA", &opts(&w)).unwrap();
    assert_eq!(
        (mark(&w, "PA-W2"), mark(&w, "PA-W3")),
        (Some(first.generation), Some(first.generation)),
        "restoring the same backup again keeps the first marks"
    );
    assert!(again.generation > first.generation);
    assert_ne!(again.epoch, first.epoch);
    assert_eq!((again.tombstoned, again.revived), (0, 0));
    assert_eq!(
        receipt_state(&w, "op-2"),
        ("TOMBSTONED".into(), Some(first.generation)),
        "an earlier tombstone keeps its generation"
    );
    assert_eq!(
        s(
            &w,
            "SELECT tombstoned_at FROM idempotency_receipts WHERE op_id = 'op-2'",
            &[]
        ),
        at_first
    );

    // b2 里 op-2 是有效的：恢复到 b2 让它重新生效；op-3 仍是第一次恢复留下的墓碑。
    let third = restore_project(&w.store, &b2, "PA", &opts(&w)).unwrap();
    assert_eq!((third.tombstoned, third.revived), (0, 1));
    assert_eq!(receipt_state(&w, "op-2"), ("VALID".into(), None));
    assert_eq!(
        receipt_state(&w, "op-3"),
        ("TOMBSTONED".into(), Some(first.generation))
    );
    assert_eq!(
        mark(&w, "PA-W3"),
        Some(first.generation),
        "an earlier undo mark keeps its generation"
    );
    assert!(
        files(&artifacts_root(w.store.path()).join("PA")).is_empty(),
        "files added after the backup are moved out"
    );
    assert_eq!((search(&w, "two", "PA"), search(&w, "three", "PA")), (1, 0));
    // op-2 的事件又在项目流里了，它的全局镜像也不再标为撤销。
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM global_feed g JOIN events e ON e.id = g.event_id WHERE e.op_id = 'op-2' AND g.undone_by_restore_gen IS NULL",
            &[]
        ),
        1
    );
    assert_eq!(
        i(&w, "SELECT count(*) FROM idempotency_receipts", &[]),
        3,
        "restores never insert or delete receipts"
    );
    let gens: Vec<i64> = vec![first.generation, again.generation, third.generation];
    assert!(gens.windows(2).all(|p| p[0] < p[1]));
    healthy(&w);
}

/// 失败前后的状态指纹：各表行数、几个高水位、附件与暂存目录，以及两个项目逐列的业务摘要
/// （W1 peer r4 P2-05：只比行数时，同样行数下正文变了看不出来）。
type Fingerprint = (
    Vec<(String, i64)>,
    Vec<i64>,
    Vec<(String, String)>,
    bool,
    Vec<(String, Vec<String>)>,
    Vec<(String, Vec<String>)>,
);

fn fingerprint(w: &World) -> Fingerprint {
    let counts = w
        .store
        .read(|tx| {
            let names: Vec<String> = tx
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '%fts%' ORDER BY name")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            names
                .into_iter()
                .map(|n| Ok((n.clone(), tx.query_row(&format!("SELECT count(*) FROM {n}"), [], |r| r.get(0))?)))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap();
    let marks = vec![
        i(w, "SELECT scope_gen_counter FROM app_meta", &[]),
        i(w, "SELECT global_seq FROM app_meta", &[]),
        i(w, "SELECT project_seq FROM projects WHERE id = 'PA'", &[]),
        i(w, "SELECT scope_gen FROM projects WHERE id = 'PA'", &[]),
        i(
            w,
            "SELECT count(*) FROM idempotency_receipts WHERE state = 'TOMBSTONED'",
            &[],
        ),
        i(
            w,
            "SELECT count(*) FROM global_feed WHERE undone_by_restore_gen IS NOT NULL",
            &[],
        ),
    ];
    let root = artifacts_root(w.store.path());
    (
        counts,
        marks,
        files(&root.join("PA")),
        root.join(".restore-staging").join("PA").exists(),
        business(w, "PA", &[]),
        business(w, "PB", &[]),
    )
}

#[test]
fn a_failed_restore_changes_nothing() {
    let w = world("restore-fails");
    task(&w, "PA", "one", "op-1", None, T0);
    attachment(&w, "PA", "a.txt", "v1");
    let b = backup(&w);
    task(&w, "PA", "two", "op-2", None, T1);
    attachment(&w, "PA", "a.txt", "v2");

    // 失败方式一：时长预算耗尽，事务中途被中断。
    let before = fingerprint(&w);
    let short = RestoreOptions {
        budget: Duration::ZERO,
        ..opts(&w)
    };
    let e = restore_project(&w.store, &b, "PA", &short).unwrap_err();
    assert!(
        matches!(e, BackupError::Sqlite(_) | BackupError::Write { .. }),
        "{e:?}"
    );
    let mut after = fingerprint(&w);
    // PRE_RESTORE 备份在事务之外，已经做了、也登记了：这是预期的，不算恢复的改动。
    let backups_row = after.0.iter_mut().find(|(n, _)| n == "backups").unwrap();
    backups_row.1 -= 1;
    assert_eq!(after, before);

    // 失败方式二：备份里的回执在当前库对不上（时间线不同），在搬完工作数据之后才发现。
    w.store
        .write(|tx| {
            tx.execute(
                "UPDATE idempotency_receipts SET receipt_json = '{\"x\":1}' WHERE op_id = 'op-1'",
                [],
            )
        })
        .unwrap();
    let before = fingerprint(&w);
    let e = restore_project(&w.store, &b, "PA", &opts(&w)).unwrap_err();
    assert!(matches!(e, BackupError::TimelineMismatch(_)), "{e:?}");
    let mut after = fingerprint(&w);
    after.0.iter_mut().find(|(n, _)| n == "backups").unwrap().1 -= 1;
    assert_eq!(after, before);
    healthy(&w);
}

#[test]
fn a_knowledge_restore_rewinds_entries_and_tombstones_later_receipts() {
    let w = world("restore-knowledge");
    let rev = |entry: &str, n: i64, title: &str| {
        let (entry, title) = (entry.to_string(), title.to_string());
        w.store
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO knowledge_revisions (entry_id, revision, revision_id, snapshot) VALUES (?1, ?2, ?3, json_object('title', ?4, 'bodyMarkdown', ''))",
                    params![entry, n, format!("{entry}-R{n}"), title],
                )?;
                tx.execute(
                    "INSERT INTO knowledge_entries (id, slug, head_revision, version) VALUES (?1, ?1, ?2, ?2)
                     ON CONFLICT (id) DO UPDATE SET head_revision = excluded.head_revision, version = excluded.version",
                    params![entry, n],
                )?;
                tx.execute("UPDATE knowledge_meta SET sequence = sequence + 1", [])?;
                receipt(tx, "KNOWLEDGE", "KDB", ("ACTOR", "USER"), &format!("k-{entry}-{n}"), None, T0)?;
                rebuild_knowledge_fts(tx)
            })
            .unwrap();
    };
    rev("K1", 1, "first title");
    let b = backup(&w);
    rev("K1", 2, "second title");
    rev("K2", 1, "other entry");
    let pa_gen = i(&w, "SELECT scope_gen FROM projects WHERE id = 'PA'", &[]);

    let out = restore_knowledge(&w.store, &b, &opts(&w)).unwrap();
    assert_eq!((out.seq_before, out.seq_after, out.tombstoned), (3, 4, 2));
    assert_eq!(
        i(
            &w,
            "SELECT head_revision FROM knowledge_entries WHERE id = 'K1'",
            &[]
        ),
        1
    );
    assert_eq!(i(&w, "SELECT count(*) FROM knowledge_entries", &[]), 1);
    assert_eq!(i(&w, "SELECT count(*) FROM knowledge_revisions", &[]), 1);
    assert_eq!(receipt_state(&w, "k-K1-1"), ("VALID".into(), None));
    assert_eq!(
        receipt_state(&w, "k-K1-2"),
        ("TOMBSTONED".into(), Some(out.generation))
    );
    assert_eq!(
        receipt_state(&w, "k-K2-1"),
        ("TOMBSTONED".into(), Some(out.generation))
    );
    assert_eq!(
        i(&w, "SELECT scope_gen FROM knowledge_meta", &[]),
        out.generation
    );
    assert_ne!(
        s(&w, "SELECT generation FROM knowledge_meta", &[]).as_deref(),
        Some("KG0")
    );
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM knowledge_fts WHERE knowledge_fts MATCH '\"first title\"'",
            &[]
        ),
        1,
        "the index follows the restored head"
    );
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM knowledge_fts WHERE knowledge_fts MATCH '\"second title\"'",
            &[]
        ),
        0
    );
    assert_eq!(
        i(&w, "SELECT scope_gen FROM projects WHERE id = 'PA'", &[]),
        pa_gen,
        "projects are a different scope"
    );
    healthy(&w);
}

#[test]
fn backups_are_verified_before_use() {
    let w = world("restore-verify");
    task(&w, "PA", "one", "op-1", None, T0);
    attachment(&w, "PA", "a.txt", "v1");
    let fresh = |w: &World| create_backup(&w.store, &w.backups, "MANUAL", T1).unwrap();

    assert!(matches!(
        verify_backup(&w.store, &w.backups, "NOPE"),
        Err(BackupError::NotFound(_))
    ));
    verify_backup(&w.store, &w.backups, &fresh(&w).id).unwrap();

    let b = fresh(&w);
    // 大小不变、库也不坏：改写文件头的 application_id（偏移 68），只有哈希能发现。
    let db = b.dir.join("atm.sqlite");
    let mut bytes = fs::read(&db).unwrap();
    bytes[68] ^= 0x5a;
    fs::write(&db, &bytes).unwrap();
    assert!(
        matches!(
            verify_backup(&w.store, &w.backups, &b.id),
            Err(BackupError::Corrupt(_))
        ),
        "database file changed"
    );

    let b = fresh(&w);
    let m = b.dir.join("manifest.json");
    let text = fs::read_to_string(&m)
        .unwrap()
        .replace(&b.sha256, &"0".repeat(64));
    fs::write(&m, text).unwrap();
    assert!(
        matches!(
            verify_backup(&w.store, &w.backups, &b.id),
            Err(BackupError::Corrupt(_))
        ),
        "manifest changed"
    );

    let b = fresh(&w);
    fs::write(b.dir.join("artifacts").join("PA").join("a.txt"), "tampered").unwrap();
    assert!(
        matches!(
            verify_backup(&w.store, &w.backups, &b.id),
            Err(BackupError::Corrupt(_))
        ),
        "attachment changed"
    );

    // 只改 manifest 里的附件摘要（目录里的仍是对的）。
    let b = fresh(&w);
    let m = b.dir.join("manifest.json");
    let text = fs::read_to_string(&m)
        .unwrap()
        .replace(&b.attachments_sha256, &"1".repeat(64));
    fs::write(&m, text).unwrap();
    assert!(
        matches!(
            verify_backup(&w.store, &w.backups, &b.id),
            Err(BackupError::Corrupt(_))
        ),
        "manifest attachment digest changed"
    );

    // 只改目录行里的附件摘要（manifest 与文件都对）。
    let b = fresh(&w);
    let id = b.id.clone();
    w.store
        .write(move |tx| {
            tx.execute(
                "UPDATE backups SET attachments_manifest_sha256 = 'bad' WHERE id = ?1",
                [id],
            )
        })
        .unwrap();
    assert!(
        matches!(
            verify_backup(&w.store, &w.backups, &b.id),
            Err(BackupError::Corrupt(_))
        ),
        "catalog attachment digest changed"
    );

    let b = fresh(&w);
    w.store
        .write(|tx| tx.execute("UPDATE app_meta SET instance_epoch = 'EPOCH-2'", []))
        .unwrap();
    assert!(
        matches!(
            verify_backup(&w.store, &w.backups, &b.id),
            Err(BackupError::TimelineMismatch(_))
        ),
        "after a whole restore"
    );
    w.store
        .write(|tx| tx.execute("UPDATE app_meta SET instance_epoch = 'EPOCH-1'", []))
        .unwrap();

    let b = fresh(&w);
    w.store
        .write(|tx| {
            tx.execute(
                "INSERT INTO schema_migrations VALUES (99, 'x', 'y', 'z')",
                [],
            )
        })
        .unwrap();
    assert!(matches!(
        verify_backup(&w.store, &w.backups, &b.id),
        Err(BackupError::SchemaMismatch)
    ));
    w.store
        .write(|tx| tx.execute("DELETE FROM schema_migrations WHERE version = 99", []))
        .unwrap();

    // 备份之后才建的项目不在备份里。
    let b = fresh(&w);
    w.store
        .write(|tx| {
            tx.execute("INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at) VALUES (10, 'PROJECT', 'PC', 'CREATED', 'EC', ?1)", [T2])?;
            tx.execute("INSERT INTO projects (id, code, name, lifecycle, scope_gen, epoch, created_at, updated_at) VALUES ('PC', 'PC', 'PC', 'ACTIVE', 10, 'EC', ?1, ?1)", [T2])
        })
        .unwrap();
    assert!(matches!(
        restore_project(&w.store, &b.id, "PC", &opts(&w)),
        Err(BackupError::ScopeMissing(_))
    ));
}

#[test]
fn a_write_queued_before_a_restore_is_refused_after_it() {
    let w = world("restore-barrier");
    task(&w, "PA", "one", "op-1", None, T0);
    let b = backup(&w);
    let pa = w
        .store
        .read(|tx| current_generation(tx, ScopeRef::Project("PA")))
        .unwrap()
        .unwrap();
    let pb = w
        .store
        .read(|tx| current_generation(tx, ScopeRef::Project("PB")))
        .unwrap()
        .unwrap();
    let k = w
        .store
        .read(|tx| current_generation(tx, ScopeRef::Knowledge))
        .unwrap()
        .unwrap();
    restore_project(&w.store, &b, "PA", &opts(&w)).unwrap();

    let (stale, other, knowledge) = w
        .store
        .write(move |tx| {
            Ok::<_, rusqlite::Error>((
                ensure_generation(tx, ScopeRef::Project("PA"), pa)?,
                ensure_generation(tx, ScopeRef::Project("PB"), pb)?,
                ensure_generation(tx, ScopeRef::Knowledge, k)?,
            ))
        })
        .unwrap();
    assert_eq!(
        stale,
        Err(ScopeRestored {
            expected: pa,
            current: Some(4)
        })
    );
    assert_eq!(
        (other, knowledge),
        (Ok(()), Ok(())),
        "other scopes keep their generation"
    );
}

/// 任务 `work` 的 work.created 全局镜像上的撤销标记。
fn mark(w: &World, work: &str) -> Option<i64> {
    q::<Option<i64>>(
        w,
        "SELECT undone_by_restore_gen FROM global_feed WHERE type = 'work.created' AND aggregate_id = ?1",
        vec![work.to_string()],
    )
    .flatten()
}

#[test]
fn a_lagging_generation_counter_cannot_reuse_a_generation() {
    let w = world("restore-counter");
    task(&w, "PA", "one", "op-1", None, T0);
    let b = backup(&w);
    w.store
        .write(|tx| tx.execute("UPDATE app_meta SET scope_gen_counter = 1", []))
        .unwrap();
    let out = restore_project(&w.store, &b, "PA", &opts(&w)).unwrap();
    assert_eq!(out.generation, 4, "generations 2 and 3 are taken");
    healthy(&w);
}

#[test]
fn a_backup_with_damaged_pages_is_refused_even_when_its_hash_was_recorded() {
    use sha2::{Digest, Sha256};
    let w = world("restore-damaged");
    for n in 0..40 {
        task(&w, "PA", &format!("word{n}"), &format!("op-{n}"), None, T0);
    }
    let b = create_backup(&w.store, &w.backups, "MANUAL", T1).unwrap();
    // 备份写出来时就已损坏：页面被改，但目录与 manifest 记下的正是损坏后的哈希。
    let db = b.dir.join("atm.sqlite");
    let mut bytes = fs::read(&db).unwrap();
    let page = 4096;
    for byte in &mut bytes[page * 2..page * 6] {
        *byte = 0xA5;
    }
    fs::write(&db, &bytes).unwrap();
    let sha: String = Sha256::digest(&bytes)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect();
    let manifest = b.dir.join("manifest.json");
    let text = fs::read_to_string(&manifest)
        .unwrap()
        .replace(&b.sha256, &sha);
    fs::write(&manifest, text).unwrap();
    let (id, new_sha) = (b.id.clone(), sha.clone());
    w.store
        .write(move |tx| {
            tx.execute(
                "UPDATE backups SET sha256 = ?2 WHERE id = ?1",
                [id, new_sha],
            )
        })
        .unwrap();
    let e = verify_backup(&w.store, &w.backups, &b.id).unwrap_err();
    assert!(
        matches!(&e, BackupError::Corrupt(m) if m.starts_with("quick_check")),
        "{e:?}"
    );
}

#[test]
fn every_table_with_a_project_column_is_accounted_for() {
    let w = world("restore-coverage");
    let tables: Vec<String> = w
        .store
        .read(|tx| {
            tx.prepare(
                "SELECT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) c
                 WHERE m.type = 'table' AND c.name = 'project_id' ORDER BY m.name",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()
        })
        .unwrap();
    let listed: Vec<&str> = PROJECT_TABLES
        .iter()
        .copied()
        .chain(PROJECT_TABLES_HANDLED_ELSEWHERE.iter().map(|(t, _)| *t))
        // 多机同步的本机状态：按范围恢复不碰（`sync_schema::SYNC_PROJECT_TABLES` 的说明）。
        .chain(atm_store::sync_schema::SYNC_PROJECT_TABLES.iter().copied())
        // 密钥库：按范围恢复不碰（`vault_schema::VAULT_PROJECT_TABLES` 的说明）。
        .chain(
            atm_store::vault_schema::VAULT_PROJECT_TABLES
                .iter()
                .copied(),
        )
        .collect();
    for t in &tables {
        assert!(
            listed.contains(&t.as_str()),
            "{t} has project_id but no restore decision"
        );
    }
    for t in &listed {
        assert!(
            tables.iter().any(|x| x == t),
            "{t} is listed but has no project_id column"
        );
    }
    assert_eq!(listed.len(), tables.len(), "no table is listed twice");
}

#[test]
fn an_attachment_swap_interrupted_after_commit_is_finished_on_the_next_start() {
    let w = world("restore-swap");
    let root = artifacts_root(w.store.path());
    attachment(&w, "PA", "a.txt", "live");
    let generation = i(&w, "SELECT scope_gen FROM projects WHERE id = 'PA'", &[]);
    // 模拟：恢复已提交（库里的世代就是标记里的），换入之前进程退出。
    let staging = root.join(".restore-staging");
    fs::create_dir_all(staging.join("PA")).unwrap();
    fs::write(staging.join("PA").join("a.txt"), "restored").unwrap();
    fs::write(staging.join("PA.gen"), generation.to_string()).unwrap();
    // 另一份标记的世代不在库里：那次恢复回滚了，暂存要丢弃。
    fs::create_dir_all(staging.join("PB")).unwrap();
    fs::write(staging.join("PB").join("x.txt"), "never").unwrap();
    fs::write(staging.join("PB.gen"), "999").unwrap();
    attachment(&w, "PB", "x.txt", "keep");

    assert_eq!(finish_attachment_swaps(&w.store).unwrap(), 2);
    assert_eq!(
        files(&root.join("PA")),
        [("a.txt".to_string(), "restored".to_string())]
    );
    assert_eq!(
        files(&root.join("PB")),
        [("x.txt".to_string(), "keep".to_string())]
    );
    assert!(
        fs::read_dir(&staging).unwrap().next().is_none(),
        "staging is empty afterwards"
    );
    assert_eq!(
        finish_attachment_swaps(&w.store).unwrap(),
        0,
        "running it again does nothing"
    );
}

/// P1-05：库已提交、附件换入失败，而且故障一直在。收尾完成之前，备份、再次恢复、读附件都拒绝，
/// 不会认证一份「恢复后的库 + 恢复前的附件」；故障排除后，备份先把换入做完，再备份完整的目标状态。
#[test]
fn a_restore_whose_attachments_did_not_swap_blocks_backups_until_finished() {
    let w = world("restore-swap-blocked");
    let root = artifacts_root(w.store.path());
    task(&w, "PA", "alpha", "op-1", None, T0);
    attachment(&w, "PA", "a.txt", "v1");
    let b = backup(&w);
    task(&w, "PA", "late", "op-2", None, T2);
    attachment(&w, "PA", "a.txt", "v2");
    attachment(&w, "PA", "b.txt", "new");
    // 与 .restore-old 同名的普通文件：换入时建不了旧目录，失败一直持续。
    fs::write(root.join(".restore-old"), "blocker").unwrap();

    let generation = match restore_project(&w.store, &b, "PA", &opts(&w)) {
        Err(BackupError::AttachmentsPending {
            project,
            generation,
            ..
        }) => {
            assert_eq!(project, "PA");
            generation
        }
        other => panic!("expected AttachmentsPending, got {other:?}"),
    };
    // 库已经回到备份点；附件还是恢复前的。
    assert_eq!(
        i(&w, "SELECT scope_gen FROM projects WHERE id = 'PA'", &[]),
        generation
    );
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM work_items WHERE project_id = 'PA' AND title = 'late'",
            &[]
        ),
        0
    );
    assert_eq!(
        files(&root.join("PA")),
        pairs(&[("a.txt", "v2"), ("b.txt", "new")])
    );

    let backups = i(&w, "SELECT count(*) FROM backups", &[]);
    assert!(matches!(
        create_backup(&w.store, &w.backups, "MANUAL", T3),
        Err(BackupError::AttachmentsPending { .. })
    ));
    assert!(matches!(
        restore_project(&w.store, &b, "PA", &opts(&w)),
        Err(BackupError::AttachmentsPending { .. })
    ));
    assert!(matches!(
        with_project_attachments(&w.store, "PA", |_| Ok(())),
        Err(BackupError::AttachmentsPending { .. })
    ));
    assert_eq!(i(&w, "SELECT count(*) FROM backups", &[]), backups);
    // 再次恢复没有覆盖未完成的暂存。
    assert_eq!(
        files(&root.join(".restore-staging").join("PA")),
        pairs(&[("a.txt", "v1")])
    );

    fs::remove_file(root.join(".restore-old")).unwrap();
    let after = create_backup(&w.store, &w.backups, "MANUAL", T3).unwrap();
    assert_eq!(files(&root.join("PA")), pairs(&[("a.txt", "v1")]));
    assert_eq!(
        backed_up(&w, &after.id, "PA/a.txt"),
        (vec!["PA/a.txt".to_string()], "v1".to_string())
    );
    assert!(!root.join(".restore-staging").join("PA.gen").exists());
    assert_eq!(
        plain(&with_project_attachments(&w.store, "PA", |a| Ok(a.dir.to_path_buf())).unwrap()),
        root.join("PA")
    );
}

/// P1-05：换入的每一步之后中断（出错，或进程在这一步退出），下一次收尾都走到同一个终态，
/// 不留暂存、旧目录和标记；之后的备份里只有目标状态的附件，没有恢复用的内部目录。
#[test]
fn a_swap_interrupted_at_any_step_finishes_on_the_next_call() {
    for step in SwapStep::ALL {
        let w = world(&format!("restore-swap-step-{step:?}"));
        let root = artifacts_root(w.store.path());
        attachment(&w, "PA", "a.txt", "v1");
        let b = backup(&w);
        attachment(&w, "PA", "a.txt", "v2");
        attachment(&w, "PA", "b.txt", "new");
        inject_swap_fault(w.store.path(), step);
        let err = restore_project(&w.store, &b, "PA", &opts(&w)).unwrap_err();
        assert!(
            matches!(err, BackupError::AttachmentsPending { .. }),
            "{step:?}: {err:?}"
        );
        // 不做任何修补，直接再收尾一次（等同重启后的那次调用）。
        assert_eq!(finish_attachment_swaps(&w.store).unwrap(), 1, "{step:?}");
        assert_eq!(
            files(&root.join("PA")),
            pairs(&[("a.txt", "v1")]),
            "{step:?}"
        );
        assert!(
            !root.join(".restore-staging").join("PA.gen").exists(),
            "{step:?}"
        );
        assert!(
            !root.join(".restore-staging").join("PA").exists(),
            "{step:?}"
        );
        assert!(
            fs::read_dir(root.join(".restore-old"))
                .map(|d| d.count() == 0)
                .unwrap_or(true),
            "{step:?}: old attachments left behind"
        );
        let after = create_backup(&w.store, &w.backups, "MANUAL", T3).unwrap();
        assert_eq!(
            backed_up(&w, &after.id, "PA/a.txt"),
            (vec!["PA/a.txt".to_string()], "v1".to_string()),
            "{step:?}"
        );
    }
}

/// 恢复用的内部目录（暂存、旧版本）不属于任何项目，不进备份。
#[test]
fn restore_internals_are_not_backed_up() {
    let w = world("restore-internals");
    let root = artifacts_root(w.store.path());
    attachment(&w, "PA", "a.txt", "v1");
    fs::create_dir_all(root.join(".restore-old").join("PA-9")).unwrap();
    fs::write(root.join(".restore-old").join("PA-9").join("x.txt"), "old").unwrap();
    fs::create_dir_all(root.join(".restore-staging").join("PB")).unwrap();
    fs::write(
        root.join(".restore-staging").join("PB").join("y.txt"),
        "staged",
    )
    .unwrap();
    let id = backup(&w);
    assert_eq!(
        backed_up(&w, &id, "PA/a.txt"),
        (vec!["PA/a.txt".to_string()], "v1".to_string())
    );
}

/// 等到 `what` 停在这个库的附件锁上。不靠固定的时间窗口：没有锁、或者操作不等锁就直接做完时，这里超时失败。
/// 等 `what` 停在附件锁上。上限只防挂死，不判快慢：机器很忙时（并行用例加变异编译）走到锁前可能要几十秒。
/// 两个附件用例里线程之间的握手也一样，不设超时：对方 panic 时发送端被丢弃，`recv` 立即返回错误。
fn wait_for_lock(w: &World, what: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while !attachment_lock_waiters(w.store.path()).contains(&what) {
        assert!(
            std::time::Instant::now() < deadline,
            "{what} never waited for the attachment lock"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn read_pair(dir: &Path) -> std::io::Result<(String, String)> {
    Ok((
        fs::read_to_string(dir.join("a.txt"))?,
        fs::read_to_string(dir.join("b.txt"))?,
    ))
}

/// P1-r2-02：一次附件访问（读 a、停住、再读 b）没结束之前，恢复不能换目录；
/// 访问结束后恢复照常完成，之后的访问看到的是完整的目标状态。
#[test]
fn a_restore_waits_for_an_attachment_access_in_progress() {
    let w = std::sync::Arc::new(world("restore-access-read"));
    attachment(&w, "PA", "a.txt", "v1");
    attachment(&w, "PA", "b.txt", "v1");
    let b = backup(&w);
    attachment(&w, "PA", "a.txt", "v2");
    attachment(&w, "PA", "b.txt", "v2");

    let before = i(&w, "SELECT scope_gen FROM projects WHERE id = 'PA'", &[]);
    let (inside_tx, inside_rx) = std::sync::mpsc::channel();
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let reader = {
        let w = w.clone();
        std::thread::spawn(move || {
            with_project_attachments(&w.store, "PA", |access| {
                let a = fs::read_to_string(access.dir.join("a.txt"))?;
                inside_tx.send(()).unwrap();
                gate_rx.recv().unwrap();
                let b = fs::read_to_string(access.dir.join("b.txt"))?;
                Ok((access.generation, a, b))
            })
            .unwrap()
        })
    };
    inside_rx.recv().unwrap();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let restorer = {
        let (w, b) = (w.clone(), b.clone());
        std::thread::spawn(move || {
            let r = restore_project(&w.store, &b, "PA", &opts(&w));
            done_tx.send(()).unwrap();
            r.map(|o| o.generation)
        })
    };
    // 访问还没结束：恢复必须停在附件锁上（确认它真的走到了锁前，而不是还在准备），也还没完成。
    wait_for_lock(&w, "restore_project");
    assert!(
        done_rx.try_recv().is_err(),
        "the restore swapped attachments under an access in progress"
    );
    gate_tx.send(()).unwrap();
    assert_eq!(
        reader.join().unwrap(),
        (Some(before), "v2".to_string(), "v2".to_string()),
        "one access saw a mix of versions or generations"
    );
    let generation = restorer.join().unwrap().unwrap();
    assert!(generation > before);
    assert_eq!(
        with_project_attachments(&w.store, "PA", |access| Ok((
            access.generation,
            read_pair(access.dir)?
        )))
        .unwrap(),
        (Some(generation), ("v1".to_string(), "v1".to_string()))
    );
    assert_eq!(
        with_project_attachments(&w.store, "NOPE", |access| Ok(access.generation)).unwrap(),
        None
    );
}

/// P1-r2-02：附件写入（先写 a、停住、再写 b）没结束之前，备份不能开始复制附件；
/// 备份里是写入完成后的完整一份。
#[test]
fn a_backup_waits_for_an_attachment_write_in_progress() {
    let w = std::sync::Arc::new(world("restore-access-write"));
    attachment(&w, "PA", "a.txt", "v1");
    attachment(&w, "PA", "b.txt", "v1");

    let (inside_tx, inside_rx) = std::sync::mpsc::channel();
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let writer = {
        let w = w.clone();
        std::thread::spawn(move || {
            with_project_attachments(&w.store, "PA", |access| {
                fs::write(access.dir.join("a.txt"), "v3")?;
                inside_tx.send(()).unwrap();
                gate_rx.recv().unwrap();
                fs::write(access.dir.join("b.txt"), "v3")
            })
            .unwrap()
        })
    };
    inside_rx.recv().unwrap();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let backer = {
        let w = w.clone();
        std::thread::spawn(move || {
            let id = create_backup(&w.store, &w.backups, "MANUAL", T3)
                .unwrap()
                .id;
            done_tx.send(()).unwrap();
            id
        })
    };
    wait_for_lock(&w, "create_backup");
    assert!(
        done_rx.try_recv().is_err(),
        "the backup copied attachments under a write in progress"
    );
    gate_tx.send(()).unwrap();
    writer.join().unwrap();
    let id = backer.join().unwrap();
    let vb = verify_backup(&w.store, &w.backups, &id).unwrap();
    assert_eq!(
        read_pair(&vb.artifacts_dir().join("PA")).unwrap(),
        ("v3".to_string(), "v3".to_string())
    );
}

/// 写线程的作业里拿附件锁会和「持锁等写线程」的恢复互等，所以直接拒绝，不等锁。
#[test]
fn attachment_operations_are_refused_inside_a_write_job() {
    let w = std::sync::Arc::new(world("restore-access-reentrant"));
    // 不拒绝时这里会互等死锁：在另一个线程里跑，等不到结果就判失败，不让用例挂住。
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let w = w.clone();
        std::thread::spawn(move || {
            let inner = w.clone();
            let refused = w.store.write(move |_tx| {
                let access = with_project_attachments(&inner.store, "PA", |_| Ok(()));
                let backup = create_backup(&inner.store, &inner.backups, "MANUAL", T3);
                Ok::<_, rusqlite::Error>((
                    matches!(access, Err(BackupError::Reentrant(_))),
                    matches!(backup, Err(BackupError::Reentrant(_))),
                ))
            });
            let _ = tx.send(refused.map_err(|e| format!("{e:?}")));
        });
    }
    let refused = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("an attachment operation inside a write job deadlocked")
        .unwrap();
    assert_eq!(refused, (true, true));
}

/// 一个项目的业务列摘要（W1 peer r4 P2-05）：每张带 project_id 列的表（加上 projects 自己那一行），
/// 每行按「列名=值」序列化，行排序后逐表列出。比行数严格：同样行数下正文变了也看得出来。
/// `skip` 列出允许不同的 (表, 列)。
fn business(
    w: &World,
    project: &str,
    skip: &'static [(&'static str, &'static str)],
) -> Vec<(String, Vec<String>)> {
    let project = project.to_string();
    w.store
        .read(move |tx| {
            let mut tables: Vec<String> = tx
                .prepare(
                    "SELECT m.name FROM sqlite_master m
                     WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite_%' AND m.name NOT LIKE '%fts%'
                       AND EXISTS (SELECT 1 FROM pragma_table_info(m.name) WHERE name = 'project_id')
                     ORDER BY m.name",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            tables.push("projects".into());
            let mut out = Vec::new();
            for t in tables {
                let filter = if t == "projects" { "id" } else { "project_id" };
                let mut stmt = tx.prepare(&format!("SELECT * FROM {t} WHERE {filter} = ?1"))?;
                let names: Vec<String> =
                    stmt.column_names().iter().map(|s| s.to_string()).collect();
                let mut rows: Vec<String> = stmt
                    .query_map([&project], |r| {
                        let mut cells = Vec::new();
                        for (i, n) in names.iter().enumerate() {
                            if skip.contains(&(t.as_str(), n.as_str())) {
                                continue;
                            }
                            let v = match r.get_ref(i)? {
                                rusqlite::types::ValueRef::Null => "NULL".to_string(),
                                rusqlite::types::ValueRef::Integer(x) => x.to_string(),
                                rusqlite::types::ValueRef::Real(x) => format!("{x:?}"),
                                rusqlite::types::ValueRef::Text(b) => {
                                    format!("{:?}", String::from_utf8_lossy(b))
                                }
                                rusqlite::types::ValueRef::Blob(b) => format!("blob{b:?}"),
                            };
                            cells.push(format!("{n}={v}"));
                        }
                        Ok(cells.join("|"))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                rows.sort();
                out.push((t, rows));
            }
            Ok::<_, rusqlite::Error>(out)
        })
        .unwrap()
}

/// 恢复本身每次新生成的两个 id：`project.restored` 事件的 id、PRE_RESTORE 备份的 id。
/// 一次不中断的恢复与一次中断后收尾的恢复只在这两个值（以及世代的 epoch）上不同，替换成占位符再比。
fn after_restore(w: &World, project: &'static str) -> Vec<(String, Vec<String>)> {
    let ids: Vec<(String, String)> = w
        .store
        .read(move |tx| {
            tx.prepare(
                "SELECT id, json_extract(payload_json, '$.preRestoreBackupId') FROM events
                 WHERE project_id = ?1 AND type = 'project.restored'",
            )?
            .query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()
        })
        .unwrap();
    business(w, project, PER_RUN)
        .into_iter()
        .map(|(t, rows)| {
            let rows = rows
                .into_iter()
                .map(|mut row| {
                    for (event, pre) in &ids {
                        row = row
                            .replace(event, "<RESTORED_EVENT>")
                            .replace(pre, "<PRE_RESTORE>");
                    }
                    row
                })
                .collect();
            (t, rows)
        })
        .collect()
}

const EXIT_DB: &str = "ATM_RESTORE_EXIT_DB";
const EXIT_BACKUPS: &str = "ATM_RESTORE_EXIT_BACKUPS";
const EXIT_BACKUP_ID: &str = "ATM_RESTORE_EXIT_BACKUP_ID";
const EXIT_STEP: &str = "ATM_RESTORE_EXIT_STEP";

/// 每次恢复新分配的世代 epoch。
const PER_RUN: &[(&str, &str)] = &[("projects", "epoch")];

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            fs::copy(e.path(), &target).unwrap();
        }
    }
}

/// 子进程用例的场景：PA、PB 各有工作数据，PA 有附件；备份之后 PA 又写了一笔、换了附件。
/// 只建一次，之后每一格都复制整个目录，所以各格的起点逐字节相同。
fn exit_template() -> (PathBuf, String) {
    let w = world("restore-exit-template");
    task(&w, "PA", "one", "op-1", None, T0);
    task(&w, "PB", "keep", "op-k", None, T0);
    attachment(&w, "PA", "a.txt", "v1");
    let b = backup(&w);
    task(&w, "PA", "two", "op-2", None, T1);
    attachment(&w, "PA", "a.txt", "v2");
    attachment(&w, "PA", "b.txt", "new");
    let dir = w.store.path().parent().unwrap().to_path_buf();
    drop(w);
    (dir, b)
}

fn exit_case(template: &Path, name: &str) -> World {
    let dir = template.with_file_name(name);
    let _ = fs::remove_dir_all(&dir);
    copy_dir(template, &dir);
    World {
        store: Store::open(&dir.join("atm.sqlite"), Config::default()).unwrap(),
        backups: dir.join("backups"),
    }
}

/// W1 peer r4 P2-05：恢复在提交前、提交后以及换入的每一步，进程真的退出（不是同进程里返回错误）。
/// 重开之后收尾一次：提交前退出的，项目逐列原样；提交后退出的，结果与一次不中断的恢复逐列相同。
/// 其他项目在任何情况下都逐列不变，之后可以照常备份。
#[test]
fn a_process_that_exits_at_any_restore_step_is_finished_on_reopen() {
    let (template, b) = exit_template();
    let reference = {
        let w = exit_case(&template, "restore-exit-reference");
        restore_project(&w.store, &b, "PA", &opts(&w)).unwrap();
        after_restore(&w, "PA")
    };
    for step in SwapStep::EXIT_POINTS {
        let w = exit_case(&template, &format!("restore-exit-{step:?}"));
        let pa_before = business(&w, "PA", &[]);
        let pb_before = business(&w, "PB", &[]);
        let path = w.store.path().to_path_buf();
        let backups = w.backups.clone();
        drop(w);

        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "restore_exit_child",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(EXIT_DB, &path)
            .env(EXIT_BACKUPS, &backups)
            .env(EXIT_BACKUP_ID, &b)
            .env(EXIT_STEP, format!("{step:?}"))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(
            status.code(),
            Some(SWAP_EXIT_CODE),
            "{step:?}: the child must exit at that step"
        );

        let w = World {
            store: Store::open(&path, Config::default()).unwrap(),
            backups,
        };
        assert_eq!(finish_attachment_swaps(&w.store).unwrap(), 1, "{step:?}");
        let root = artifacts_root(&path);
        if step == SwapStep::BeforeCommit {
            assert_eq!(
                business(&w, "PA", &[]),
                pa_before,
                "{step:?}: nothing was committed"
            );
            assert_eq!(
                files(&root.join("PA")),
                pairs(&[("a.txt", "v2"), ("b.txt", "new")]),
                "{step:?}"
            );
        } else {
            assert_eq!(
                after_restore(&w, "PA"),
                reference,
                "{step:?}: same as an uninterrupted restore"
            );
            assert_eq!(
                files(&root.join("PA")),
                pairs(&[("a.txt", "v1")]),
                "{step:?}"
            );
        }
        assert_eq!(
            business(&w, "PB", &[]),
            pb_before,
            "{step:?}: other projects untouched"
        );
        assert!(
            fs::read_dir(root.join(".restore-staging"))
                .map(|d| d.count() == 0)
                .unwrap_or(true),
            "{step:?}: staging left behind"
        );
        assert!(
            fs::read_dir(root.join(".restore-old"))
                .map(|d| d.count() == 0)
                .unwrap_or(true),
            "{step:?}: old attachments left behind"
        );
        healthy(&w);
        create_backup(&w.store, &w.backups, "MANUAL", T3).unwrap();
    }
}

/// 上一条用例的子进程：打开库，注入「走到这一步就退出」，执行恢复。
#[test]
#[ignore = "run as a child process by a_process_that_exits_at_any_restore_step_is_finished_on_reopen"]
fn restore_exit_child() {
    let (Some(path), Some(backups), Some(id), Some(step)) = (
        std::env::var_os(EXIT_DB),
        std::env::var_os(EXIT_BACKUPS),
        std::env::var(EXIT_BACKUP_ID).ok(),
        std::env::var(EXIT_STEP).ok(),
    ) else {
        return;
    };
    let step = SwapStep::EXIT_POINTS
        .into_iter()
        .find(|s| format!("{s:?}") == step)
        .expect("known step");
    let w = World {
        store: Store::open(Path::new(&path), Config::default()).unwrap(),
        backups: PathBuf::from(backups),
    };
    inject_swap_exit(w.store.path(), step);
    let r = restore_project(&w.store, &id, "PA", &opts(&w));
    // 走到这里说明注入点没有触发。
    eprintln!("restore finished without reaching {step:?}: {r:?}");
    std::process::exit(3);
}

/// 04 L-011 / C-L07：范围恢复保持项目当前的生命周期，不取备份里的值；恢复失败也不把 TRASHED 变成 ACTIVE。
#[test]
fn l011_restores_keep_the_current_lifecycle() {
    let w = world("restore-lifecycle");
    task(&w, "PA", "one", "op-1", None, T0);
    let set = |lifecycle: &str| {
        let sql = format!("UPDATE projects SET lifecycle = '{lifecycle}' WHERE id = 'PA'");
        w.store.write(move |tx| tx.execute_batch(&sql)).unwrap();
    };
    let lifecycle = || s(&w, "SELECT lifecycle FROM projects WHERE id = 'PA'", &[]).unwrap();
    // 备份时 ARCHIVED，当前 ACTIVE：恢复后仍 ACTIVE。
    set("ARCHIVED");
    let archived_backup = backup(&w);
    set("ACTIVE");
    restore_project(&w.store, &archived_backup, "PA", &opts(&w)).unwrap();
    assert_eq!(lifecycle(), "ACTIVE");
    // 备份时 ACTIVE，当前 ARCHIVED / TRASHED：恢复后保持当前值。
    let active_backup = backup(&w);
    for current in ["ARCHIVED", "TRASHED"] {
        set(current);
        restore_project(&w.store, &active_backup, "PA", &opts(&w)).unwrap();
        assert_eq!(lifecycle(), current);
    }
    // 失败的恢复：TRASHED 不变。
    let short = RestoreOptions {
        budget: Duration::ZERO,
        ..opts(&w)
    };
    restore_project(&w.store, &active_backup, "PA", &short).unwrap_err();
    assert_eq!(lifecycle(), "TRASHED");
}

/// W2 peer r2 P1-02：撤回只删没固定、没有恢复引用的备份；隔离区里的残留按登记行放回或删掉。
#[test]
fn withdrawal_only_removes_unused_backups_and_sweeps_leftovers() {
    let w = world("withdrawal");
    let dirs = || {
        let mut v: Vec<String> = fs::read_dir(&w.backups)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    let rows = || {
        let all: String = q(
            &w,
            "SELECT coalesce(group_concat(id), '') FROM backups",
            vec![],
        )
        .unwrap();
        let mut v: Vec<String> = all
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        v.sort();
        v
    };

    // 没人用过：行与目录都删掉，隔离区不留。
    let unused = create_backup(&w.store, &w.backups, "PRE_ARCHIVE", T1).unwrap();
    assert_eq!(
        prune_backup(&w.store, &w.backups, &unused.id, T2).unwrap(),
        Withdrawal::Withdrawn
    );
    assert!(!unused.dir.exists());
    assert_eq!(dirs(), rows());

    // 被恢复选中：固定期间留着；固定解除后仍有恢复引用，也留着。
    let used = create_backup(&w.store, &w.backups, "PRE_ARCHIVE", T1).unwrap();
    restore_project(&w.store, &used.id, "PA", &opts(&w)).unwrap();
    assert_eq!(
        prune_backup(&w.store, &w.backups, &used.id, T2).unwrap(),
        Withdrawal::Kept("PINNED")
    );
    w.store
        .write(|tx| tx.execute("UPDATE backups SET pinned_until = NULL", []))
        .unwrap();
    assert_eq!(
        prune_backup(&w.store, &w.backups, &used.id, T2).unwrap(),
        Withdrawal::Kept("RESTORE_REFERENCE")
    );
    verify_backup(&w.store, &w.backups, &used.id).unwrap();
    assert_eq!(dirs(), rows());

    // 隔离区：登记着的放回原处，没登记的删掉，清完隔离区本身也不留。
    let parked = create_backup(&w.store, &w.backups, "MANUAL", T2).unwrap();
    let quarantine = w.backups.join(WITHDRAWN_DIR);
    fs::create_dir_all(quarantine.join("ORPHAN")).unwrap();
    fs::write(quarantine.join("ORPHAN").join("atm.sqlite"), b"x").unwrap();
    fs::rename(&parked.dir, quarantine.join(&parked.id)).unwrap();
    assert_eq!(withdrawn_pending(&w.backups), (2, PendingCount::Exact));
    assert!(sweep_withdrawn(&w.store, &w.backups).unwrap().clean());
    assert_eq!(withdrawn_pending(&w.backups), (0, PendingCount::Exact));
    assert!(!quarantine.exists());
    verify_backup(&w.store, &w.backups, &parked.id).unwrap();
    assert_eq!(dirs(), rows());
    assert_eq!(
        prune_backup(&w.store, &w.backups, &unused.id, T2).unwrap(),
        Withdrawal::Kept("NOT_REGISTERED")
    );
}

/// ATM-T-1388：复制出来的数据目录里，登记的路径还指着原来那份数据目录的备份。核对、恢复与修剪都只用自己备份目录里的那一份。
#[test]
fn a_copied_data_directory_uses_its_own_backups() {
    let w = world("prune-copied");
    let backup = create_backup(&w.store, &w.backups, "MANUAL", T1).unwrap();
    let copy = w.backups.with_file_name("copy");
    fs::create_dir_all(&copy).unwrap();
    let db = copy.join("atm.sqlite");
    let target = db.to_string_lossy().into_owned();
    rusqlite::Connection::open(w.store.path())
        .unwrap()
        .execute("VACUUM INTO ?1", [target])
        .unwrap();
    let store = Store::open(&db, Config::default()).unwrap();
    let backups = copy.join("backups");
    // 没有把备份一起复制过来：没有东西可删，也不去碰原来的。
    fs::create_dir_all(&backups).unwrap();
    assert!(matches!(
        prune_backup(&store, &backups, &backup.id, T2).unwrap(),
        Withdrawal::Kept(_)
    ));
    assert!(matches!(
        verify_backup(&store, &backups, &backup.id),
        Err(BackupError::Corrupt(_))
    ));
    // 复制过来了：核对与删除都是自己的那一份，原来的那份在不在都一样。
    let own = backups.join(&backup.id);
    copy_dir(&backup.dir, &own);
    let away = w.backups.with_file_name("away");
    fs::rename(&w.backups, &away).unwrap();
    verify_backup(&store, &backups, &backup.id).unwrap();
    fs::rename(&away, &w.backups).unwrap();
    assert_eq!(
        prune_backup(&store, &backups, &backup.id, T2).unwrap(),
        Withdrawal::Withdrawn
    );
    assert!(!own.exists());
    verify_backup(&w.store, &w.backups, &backup.id).unwrap();
}

/// W4 关口 P2-W4A-02：撤回的「目录隔离 → 删登记行 → 删不成就放回」与清理时的放回，都按共享的持久化契约落盘
/// （WRITE_THROUGH，经 `durable` 记录与注入）；遇占用立即留下（FILES_IN_USE），不等重试预算。
#[test]
fn withdrawal_moves_go_through_the_shared_contract() {
    use atm_install_state::durable::{self, MOVEFILE_WRITE_THROUGH, Op};
    let w = world("withdrawal-durable");
    let quarantine = w.backups.join(WITHDRAWN_DIR);
    let registered = |id: &str| -> i64 {
        q(
            &w,
            "SELECT count(*) FROM backups WHERE id = ?1",
            vec![id.to_owned()],
        )
        .unwrap()
    };

    // 正常撤回：一次落盘的目录移动，之后登记行才删。
    let unused = create_backup(&w.store, &w.backups, "PRE_ARCHIVE", T1).unwrap();
    let (result, ops) = durable::record(|| prune_backup(&w.store, &w.backups, &unused.id, T2));
    let ops = plain_ops(ops);
    assert_eq!(result.unwrap(), Withdrawal::Withdrawn);
    assert_eq!(
        ops,
        [Op::Move {
            from: unused.dir.clone(),
            to: quarantine.join(&unused.id),
            flags: MOVEFILE_WRITE_THROUGH,
        }]
    );
    assert_eq!(registered(&unused.id), 0);

    // 占用：立即留下，不重试；目录与登记行都在。
    let busy = create_backup(&w.store, &w.backups, "PRE_ARCHIVE", T1).unwrap();
    // 「不重试」直接数移动的次数：原来按耗时（< 2 s）判，整套并行跑时会被负载拖过线。
    let moves = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = moves.clone();
    let kept = durable::inject(
        Box::new(move |op| {
            matches!(op, Op::Move { .. }).then(|| {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::io::Error::from_raw_os_error(32)
            })
        }),
        || prune_backup(&w.store, &w.backups, &busy.id, T2),
    );
    assert_eq!(kept.unwrap(), Withdrawal::Kept("FILES_IN_USE"));
    assert_eq!(
        moves.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "占用时不重试"
    );
    assert!(busy.dir.is_dir());
    assert_eq!(registered(&busy.id), 1);

    // 登记行没删成（这里用触发器让 DELETE 什么都不做）：隔离过去的目录落盘地放回原处。
    w.store
        .write(|tx| {
            tx.execute_batch(
                "CREATE TRIGGER keep_backups BEFORE DELETE ON backups BEGIN SELECT RAISE(IGNORE); END;",
            )
        })
        .unwrap();
    let (result, ops) = durable::record(|| prune_backup(&w.store, &w.backups, &busy.id, T2));
    let ops = plain_ops(ops);
    assert_eq!(result.unwrap(), Withdrawal::Kept("RESTORE_REFERENCE"));
    assert_eq!(
        ops,
        [
            Op::Move {
                from: busy.dir.clone(),
                to: quarantine.join(&busy.id),
                flags: MOVEFILE_WRITE_THROUGH,
            },
            Op::Move {
                from: quarantine.join(&busy.id),
                to: busy.dir.clone(),
                flags: MOVEFILE_WRITE_THROUGH,
            },
        ]
    );
    assert!(busy.dir.is_dir());
    w.store
        .write(|tx| tx.execute_batch("DROP TRIGGER keep_backups;"))
        .unwrap();

    // 清理：隔离区里登记着的放回备份根，同样落盘。
    fs::create_dir_all(&quarantine).unwrap();
    fs::rename(&busy.dir, quarantine.join(&busy.id)).unwrap();
    let (left, ops) = durable::record(|| sweep_withdrawn(&w.store, &w.backups));
    let ops = plain_ops(ops);
    assert!(left.unwrap().clean());
    assert_eq!(
        ops,
        [Op::Move {
            from: quarantine.join(&busy.id),
            to: w.backups.join(&busy.id),
            flags: MOVEFILE_WRITE_THROUGH,
        }]
    );
    verify_backup(&w.store, &w.backups, &busy.id).unwrap();
}

/// W4 关口第二轮评审建议纳入的组合（codex 的独立补验）：撤回先落盘移走、登记行在；DELETE 报错（触发器），
/// 放回又遇占用失败——原来的 SQL 错误照报，目录留在隔离区、登记行在；解除之后 sweep 落盘放回，备份完好。
#[test]
fn a_delete_error_with_a_failed_put_back_is_recovered_by_the_sweep() {
    use atm_install_state::durable::{self, MOVEFILE_WRITE_THROUGH, Op};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let w = world("w4g2-delete-putback");
    let backup = create_backup(&w.store, &w.backups, "PRE_ARCHIVE", T1).unwrap();
    let parked = w.backups.join(WITHDRAWN_DIR).join(&backup.id);
    w.store.write(|tx| tx.execute_batch("CREATE TRIGGER fail_delete BEFORE DELETE ON backups BEGIN SELECT RAISE(ABORT, 'deletion failure'); END;")).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let db = w.store.path().to_path_buf();
    let id = backup.id.clone();
    let source = backup.dir.clone();
    let destination = parked.clone();
    let result = durable::inject(
        Box::new(move |op| {
            if let Op::Move { from, to, flags } = op {
                assert_eq!(*flags, MOVEFILE_WRITE_THROUGH);
                let n = observed.fetch_add(1, Ordering::SeqCst);
                let c = rusqlite::Connection::open(&db).unwrap();
                let rows: i64 = c
                    .query_row("SELECT count(*) FROM backups WHERE id=?1", [&id], |r| {
                        r.get(0)
                    })
                    .unwrap();
                assert_eq!(rows, 1, "DELETE must not precede the first move");
                if n == 0 {
                    assert_eq!(
                        (plain(from), plain(to)),
                        (source.clone(), destination.clone())
                    );
                    assert!(source.is_dir() && !destination.exists());
                    None
                } else {
                    assert_eq!(
                        (plain(from), plain(to)),
                        (destination.clone(), source.clone())
                    );
                    assert!(destination.is_dir() && !source.exists());
                    Some(std::io::Error::from_raw_os_error(32))
                }
            } else {
                None
            }
        }),
        || prune_backup(&w.store, &w.backups, &backup.id, T2),
    );
    assert!(result.unwrap_err().to_string().contains("deletion failure"));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(parked.is_dir() && !backup.dir.exists());
    let rows: i64 = q(
        &w,
        "SELECT count(*) FROM backups WHERE id=?1",
        vec![backup.id.clone()],
    )
    .unwrap();
    assert_eq!(rows, 1);
    w.store
        .write(|tx| tx.execute_batch("DROP TRIGGER fail_delete"))
        .unwrap();
    let (left, ops) = durable::record(|| sweep_withdrawn(&w.store, &w.backups));
    let ops = plain_ops(ops);
    assert!(left.unwrap().clean());
    assert_eq!(
        ops,
        [Op::Move {
            from: parked,
            to: backup.dir.clone(),
            flags: MOVEFILE_WRITE_THROUGH
        }]
    );
    verify_backup(&w.store, &w.backups, &backup.id).unwrap();
}

/// peer W6 r3 P1-01，备份根一侧（同一类问题）：备份根里的隔离区或「正在创建」是 junction 时，创建、撤回、清扫
/// 都在删任何东西之前拒绝——清扫原来会把链接目标里名字像备份 id 的目录当成撤回残留删掉。备份根经上层的
/// junction 到达时照常工作，登记的仍是调用方给的路径。
#[cfg(windows)]
#[test]
fn linked_layers_in_the_backups_root_are_refused_before_any_removal() {
    fn junction(link: &Path, target: &Path) {
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(made.success(), "mklink /J {}", link.display());
    }
    fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                out.extend(files(&p));
            } else {
                out.push((p.clone(), fs::read(&p).unwrap()));
            }
        }
        out.sort();
        out
    }
    let w = world("restore-backups-links");
    let first = create_backup(&w.store, &w.backups, "MANUAL", T1).unwrap();
    let outside = w.backups.parent().unwrap().join("outside-backups");
    let _ = fs::remove_dir_all(&outside);
    // 名字像备份 id、像「正在创建」标记的：在备份根外面就不是 ATM 的。
    fs::create_dir_all(outside.join("01J0000000000000000000000B")).unwrap();
    fs::write(
        outside.join("01J0000000000000000000000B").join("keep.txt"),
        b"keep",
    )
    .unwrap();
    fs::write(outside.join("01J0000000000000000000000C"), b"").unwrap();
    let before = files(&outside);
    for layer in [WITHDRAWN_DIR, CREATING_DIR] {
        let link = w.backups.join(layer);
        let _ = fs::remove_dir_all(&link);
        junction(&link, &outside);
        let linked = |r: Result<(), BackupError>, what: &str| {
            assert!(
                matches!(r, Err(BackupError::LinkedPath(_))),
                "{layer} {what}: {r:?}"
            )
        };
        linked(
            create_backup(&w.store, &w.backups, "MANUAL", T2).map(|_| ()),
            "backup",
        );
        linked(sweep_withdrawn(&w.store, &w.backups).map(|_| ()), "sweep");
        linked(
            prune_backup(&w.store, &w.backups, &first.id, T2).map(|_| ()),
            "prune",
        );
        fs::remove_dir(&link).unwrap(); // 只删链接本身
        assert_eq!(files(&outside), before, "{layer}");
    }
    verify_backup(&w.store, &w.backups, &first.id).unwrap();

    // 备份根以上的链接：整个数据根搬了地方，照常创建、撤回；登记的是经由链接的路径。
    let alias = w
        .backups
        .parent()
        .unwrap()
        .with_file_name("restore-backups-links-alias");
    let _ = fs::remove_dir(&alias);
    junction(&alias, w.backups.parent().unwrap());
    let via = alias.join("backups");
    let second = create_backup(&w.store, &via, "MANUAL", T2).unwrap();
    assert_eq!(second.dir, via.join(&second.id));
    verify_backup(&w.store, &w.backups, &second.id).unwrap();
    assert_eq!(
        prune_backup(&w.store, &via, &second.id, T2).unwrap(),
        Withdrawal::Withdrawn
    );
    assert!(!w.backups.join(&second.id).exists());
    fs::remove_dir(&alias).unwrap();
    assert_eq!(files(&outside), before);
}

/// peer W6 r3：提交之后、换入之前，暂存目录被换成指向外面的 junction：不换入（换进去的会是一个指向别处的附件
/// 目录），报 AttachmentsPending；live 目录和外面一个字节都不变。拿掉链接、放回暂存后收尾照常走完。
#[cfg(windows)]
#[test]
fn a_staged_directory_replaced_by_a_link_is_not_swapped_in() {
    fn junction(link: &Path, target: &Path) {
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(made.success(), "mklink /J {}", link.display());
    }
    let w = world("restore-staged-link");
    let root = artifacts_root(w.store.path());
    fs::create_dir_all(root.join("PA")).unwrap();
    fs::write(root.join("PA").join("a.txt"), b"v1").unwrap();
    let backup = create_backup(&w.store, &w.backups, "MANUAL", T1).unwrap();
    fs::write(root.join("PA").join("a.txt"), b"v2").unwrap();
    inject_swap_fault(w.store.path(), SwapStep::AfterCommit);
    let opts = RestoreOptions {
        backups_root: &w.backups,
        at: T2,
        pin_until: T3,
        budget: Duration::from_secs(30),
    };
    assert!(restore_project(&w.store, &backup.id, "PA", &opts).is_err());
    let staged = root.join(".restore-staging").join("PA");
    assert!(staged.is_dir());
    let outside = root.parent().unwrap().join("outside-staged");
    let _ = fs::remove_dir_all(&outside);
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("a.txt"), b"outside").unwrap();
    let kept = root.parent().unwrap().join("kept-staged");
    let _ = fs::remove_dir_all(&kept);
    fs::rename(&staged, &kept).unwrap();
    junction(&staged, &outside);
    let r = finish_attachment_swaps(&w.store);
    assert!(
        matches!(r, Err(BackupError::AttachmentsPending { .. })),
        "{r:?}"
    );
    assert_eq!(fs::read(root.join("PA").join("a.txt")).unwrap(), b"v2");
    assert_eq!(fs::read(outside.join("a.txt")).unwrap(), b"outside");
    fs::remove_dir(&staged).unwrap(); // 只删链接本身
    fs::rename(&kept, &staged).unwrap();
    assert_eq!(finish_attachment_swaps(&w.store).unwrap(), 1);
    assert_eq!(fs::read(root.join("PA").join("a.txt")).unwrap(), b"v1");
}

/// W8g（W2 peer r3 P2-01）：一轮清扫最多处理 [`SWEEP_MAX_ENTRIES`] 条，没轮到的留到下一轮；恢复选中的那份即使
/// 在隔离区里排在这一轮之外，也先单独放回，照样校验、恢复成功；一轮一轮清下去最终清干净。
#[test]
fn a_sweep_round_is_bounded_and_the_chosen_backup_is_reinstated_anyway() {
    let w = world("sweep-bounded");
    let b = create_backup(&w.store, &w.backups, "MANUAL", T1).unwrap();
    let quarantine = w.backups.join(WITHDRAWN_DIR);
    let orphans = SWEEP_MAX_ENTRIES + 8;
    // 名字排在 ULID 之前：NTFS 按名字枚举，这一轮先轮到的是孤儿。
    for i in 0..orphans {
        let d = quarantine.join(format!("00ORPHAN{i:03}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("atm.sqlite"), b"x").unwrap();
    }
    fs::rename(&b.dir, quarantine.join(&b.id)).unwrap();
    assert_eq!(
        withdrawn_pending(&w.backups),
        (orphans + 1, PendingCount::Exact)
    );

    restore_project(&w.store, &b.id, "PA", &opts(&w)).unwrap();
    assert!(
        b.dir.join("atm.sqlite").is_file(),
        "the chosen backup is back"
    );
    // 恢复里那一轮只清了 SWEEP_MAX_ENTRIES 条孤儿。别的文件系统列目录不保证次序：选中的那份可能也占掉这一轮的一条。
    let (left, count) = withdrawn_pending(&w.backups);
    let expected = orphans - SWEEP_MAX_ENTRIES;
    assert_eq!(count, PendingCount::Exact);
    assert!(
        left == expected || (cfg!(not(windows)) && left == expected + 1),
        "{left}"
    );

    let round = sweep_withdrawn(&w.store, &w.backups).unwrap();
    assert_eq!((round.left, round.more), (0, false), "{round:?}");
    assert_eq!(withdrawn_pending(&w.backups), (0, PendingCount::Exact));
    verify_backup(&w.store, &w.backups, &b.id).unwrap();

    // 一轮正好碰上预算：多出来的那些标 more，下一轮接着清。
    for i in 0..(SWEEP_MAX_ENTRIES + 1) {
        fs::create_dir_all(quarantine.join(format!("00LEFT{i:03}"))).unwrap();
    }
    let round = sweep_withdrawn(&w.store, &w.backups).unwrap();
    assert_eq!((round.left, round.more), (0, true), "{round:?}");
    assert!(sweep_withdrawn(&w.store, &w.backups).unwrap().clean());
}

/// 诊断的数目有界并且如实：数全了是 EXACT；某一处超过 [`PENDING_SCAN_LIMIT`] 只数到上限、标 TRUNCATED；
/// 读不出来（不是不存在）标 SCAN_FAILED，不当成 0。
#[test]
fn the_pending_count_is_bounded_and_says_how_it_was_counted() {
    let w = world("sweep-pending-count");
    assert_eq!(withdrawn_pending(&w.backups), (0, PendingCount::Exact));
    let quarantine = w.backups.join(WITHDRAWN_DIR);
    for i in 0..(PENDING_SCAN_LIMIT + 5) {
        fs::create_dir_all(quarantine.join(format!("{i:05}"))).unwrap();
    }
    fs::create_dir_all(w.backups.join(CREATING_DIR)).unwrap();
    fs::write(
        w.backups
            .join(CREATING_DIR)
            .join("01J0000000000000000000000Q"),
        b"",
    )
    .unwrap();
    assert_eq!(
        withdrawn_pending(&w.backups),
        (PENDING_SCAN_LIMIT + 1, PendingCount::Truncated)
    );
    fs::remove_dir_all(&quarantine).unwrap();
    // 隔离区的位置上是个文件：读不出来。
    fs::write(&quarantine, b"not a directory").unwrap();
    assert_eq!(withdrawn_pending(&w.backups), (1, PendingCount::ScanFailed));
}

// ---------- ADR-019 §2.1 出口表「按范围恢复」、N7（WI-03） ----------

#[test]
fn a_synced_project_or_knowledge_base_cannot_be_restored_by_scope() {
    let w = world("restore-synced");
    task(&w, "PA", "one", "op-1", None, T0);
    task(&w, "PB", "uno", "op-b", None, T0);
    let b = backup(&w);
    task(&w, "PA", "two", "op-2", None, T1);
    w.store
        .write(|tx| {
            tx.execute_batch(&format!(
                "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
                   VALUES (1, 'SP', 'pc-000000000001', 1, '0123456789abcdef', 1, '0000000000000000', 'ACTIVE', '{T0}');
                 INSERT INTO sync_scope VALUES ('PA', 'base'), ('', 'kb');"
            ))
        })
        .unwrap();
    // 拒绝在任何副作用之前：不固定备份、不做 PRE_RESTORE 备份，库一个字节都不变。
    let before = fingerprint(&w);
    let e = restore_project(&w.store, &b, "PA", &opts(&w)).unwrap_err();
    assert!(
        matches!(&e, BackupError::SyncRestoreRefused(s) if s == "project PA"),
        "{e:?}"
    );
    let e = restore_knowledge(&w.store, &b, &opts(&w)).unwrap_err();
    assert!(
        matches!(&e, BackupError::SyncRestoreRefused(s) if s == "knowledge"),
        "{e:?}"
    );
    assert_eq!(fingerprint(&w), before);
    // 退出同步（`LEFT`，范围已关）之后可以恢复；没同步的项目照常恢复。
    w.store
        .write(|tx| {
            tx.execute_batch(
                "DELETE FROM sync_scope WHERE project_id = 'PA';
                 INSERT INTO sync_projects (project_id, p_hash, state) VALUES ('PA', 'p', 'LEFT');",
            )
        })
        .unwrap();
    restore_project(&w.store, &b, "PB", &opts(&w)).unwrap();
    restore_project(&w.store, &b, "PA", &opts(&w)).unwrap();
    let n: i64 = i(&w, "SELECT count(*) FROM sync_outbox", &[]);
    assert_eq!(n, 0, "a restore is never captured");
}

/// 按项目恢复：本机的搁置留着，重插的旧进展不算动静。
#[test]
fn a_project_restore_keeps_the_shelf() {
    let w = world("restore-shelf");
    let id = task(&w, "PA", "alpha", "op-1", None, T0);
    let own = id.clone();
    w.store
        .write(move |tx| {
            tx.execute(
                "INSERT INTO progress_updates (project_id, id, work_item_id, summary, summary_hash, actor, created_at)
                 VALUES ('PA', 'U1', ?1, '进展', 'h', 'USER', ?2)",
                params![own, T0],
            )
        })
        .unwrap();
    let b = backup(&w);
    w.store
        .write(move |tx| {
            tx.execute(
                "INSERT INTO work_item_shelf (project_id, work_item_id, state, source, at) VALUES ('PA', ?1, 'SHELVED', 'USER', ?2)",
                params![id, T2],
            )
        })
        .unwrap();
    restore_project(&w.store, &b, "PA", &opts(&w)).unwrap();
    assert_eq!(
        i(
            &w,
            "SELECT count(*) FROM work_item_shelf WHERE state = 'SHELVED'",
            &[]
        ),
        1
    );
}
