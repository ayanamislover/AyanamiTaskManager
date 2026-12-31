//! 本程序之前的 schema 写的整库备份（WI-02 的回归修复）：按范围恢复项目与知识库、把其中一个项目导入为新项目，
//! 都先迁移一份副本再恢复；备份本身不动。比本程序新的 schema 仍然拒绝。

use atm_store::backup::{BackupError, verify_backup};
use atm_store::package::{self, ImportOptions, ImportSource};
use atm_store::restore::{RestoreOptions, restore_knowledge, restore_project};
use atm_store::{Config, MIGRATIONS, Store};
use rusqlite::{Connection, params};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const T0: &str = "2026-12-01T00:00:00.000Z";
const T1: &str = "2026-12-02T00:00:00.000Z";
const T2: &str = "2026-12-03T00:00:00.000Z";
const PIN: &str = "2027-01-01T00:00:00.000Z";

fn dir(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .join("target")
        });
    let d = target.join("store-tests").join(format!("previous-{name}"));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("data")).unwrap();
    d
}

/// 上一个版本的程序留下的数据根：库只应用了第一条迁移，有一个项目（任务、检查项、记录、会话）和知识库。
fn v1_root(d: &Path) -> PathBuf {
    let path = d.join("data").join("atm.sqlite");
    let c = Connection::open(&path).unwrap();
    c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
        .unwrap();
    c.execute_batch(
        "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, sha256 TEXT NOT NULL, applied_at TEXT NOT NULL)",
    )
    .unwrap();
    let v1 = &MIGRATIONS[0];
    c.execute_batch(v1.sql).unwrap();
    c.execute(
        "INSERT INTO schema_migrations VALUES (?1, ?2, ?3, ?4)",
        params![v1.version, v1.name, v1.sha256(), T0],
    )
    .unwrap();
    c.execute_batch(&format!(
        "BEGIN;
         INSERT INTO app_meta (singleton, schema_version, data_root_id, generation, instance_epoch, scope_gen_counter, created_at, updated_at)
           VALUES (1, 1, 'ROOT', 'G', 'EP', 2, '{T0}', '{T0}');
         INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at) VALUES
           (1, 'PROJECT', 'PA', 'CREATED', 'EA', '{T0}'), (2, 'KNOWLEDGE', 'KDB', 'CREATED', 'EK', '{T0}');
         INSERT INTO projects (id, code, name, lifecycle, scope_gen, epoch, created_at, updated_at)
           VALUES ('PA', 'ALPHA', 'Alpha', 'ACTIVE', 1, 'EA', '{T0}', '{T0}');
         INSERT INTO counters (project_id, name, next_value) VALUES ('PA', 'work_item', 3), ('PA', 'record', 2);
         INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at) VALUES ('PA', 'OBJ', 1, 'o', 'ACTIVE', '{T0}', '{T0}');
         INSERT INTO agents (project_id, id, display_name, client_kind, created_at, updated_at) VALUES ('PA', 'claude', 'Claude', 'cli', '{T0}', '{T0}');
         INSERT INTO agent_sessions (project_id, id, agent_id, role, work_state, connection_state, started_at, updated_at, closed_at, close_reason)
           VALUES ('PA', 'S1', 'claude', 'PRIMARY', 'IDLE', 'CLOSED', '{T0}', '{T0}', '{T0}', 'EXPLICIT_END');
         INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('PA', 'W1', 1, 'OBJ', 'TASK', 'first', 'READY', 'NORMAL', '{T0}', '{T0}'),
                  ('PA', 'W2', 2, 'OBJ', 'TASK', 'second', 'DONE', 'HIGH', '{T0}', '{T0}');
         INSERT INTO checklist_items (project_id, id, work_item_id, title, kind, status, created_at, updated_at)
           VALUES ('PA', 'CK1', 'W1', 'check', 'ACCEPTANCE', 'TODO', '{T0}', '{T0}');
         INSERT INTO records (project_id, id, local_no, kind, title, summary, importance, status, actor, created_at, updated_at)
           VALUES ('PA', 'R1', 1, 'DECISION', 'decided', 's', 'NORMAL', 'ACTIVE', 'claude', '{T0}', '{T0}');
         INSERT INTO knowledge_meta (singleton, database_id, generation, sequence, scope_gen) VALUES (1, 'KDB', 'KG', 1, 2);
         INSERT INTO knowledge_revisions (entry_id, revision, revision_id, snapshot) VALUES ('K1', 1, 'K1-R1', '{{\"title\":\"kept\"}}');
         INSERT INTO knowledge_entries (id, slug, head_revision, version) VALUES ('K1', 'kept', 1, 1);
         COMMIT;"
    ))
    .unwrap();
    path
}

/// 一个项目或知识库在 v1 已有列上的全部值。
fn snapshot(c: &Connection, sql: &str) -> Vec<String> {
    c.prepare(sql)
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

const PROJECT_ROWS: &str = "SELECT 'w|' || id || '|' || local_no || '|' || title || '|' || status || '|' || priority FROM work_items WHERE project_id = 'PA'
     UNION ALL SELECT 'c|' || id || '|' || title || '|' || status FROM checklist_items WHERE project_id = 'PA'
     UNION ALL SELECT 'r|' || id || '|' || local_no || '|' || title FROM records WHERE project_id = 'PA'
     UNION ALL SELECT 's|' || id || '|' || connection_state FROM agent_sessions WHERE project_id = 'PA'
     ORDER BY 1";
const KNOWLEDGE_ROWS: &str = "SELECT id || '|' || slug || '|' || head_revision || '|' || archived FROM knowledge_entries ORDER BY 1";

struct World {
    dir: PathBuf,
    store: Store,
    backup: String,
    project_before: Vec<String>,
    knowledge_before: Vec<String>,
}

/// v1 的数据根先做 PRE_MIGRATION 备份（v1 schema），再由本程序打开（迁移），之后改掉一些数据。
fn world(name: &str) -> World {
    let d = dir(name);
    let path = v1_root(&d);
    let (project_before, knowledge_before) = {
        let c = Connection::open(&path).unwrap();
        (snapshot(&c, PROJECT_ROWS), snapshot(&c, KNOWLEDGE_ROWS))
    };
    let backup = atm_store::backup_before_migration(&path, &d.join("backups"), T1)
        .unwrap()
        .unwrap()
        .id;
    let store = Store::open(&path, Config::default()).unwrap();
    store
        .write(|tx| {
            tx.execute_batch(&format!(
                "UPDATE work_items SET title = 'changed', status = 'DONE', version = version + 1 WHERE id = 'W1';
                 INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
                   VALUES ('PA', 'W3', 3, 'OBJ', 'TASK', 'after', 'READY', 'NORMAL', '{T1}', '{T1}');
                 UPDATE knowledge_entries SET archived = 1, version = 2 WHERE id = 'K1';"
            ))
        })
        .unwrap();
    World {
        dir: d,
        store,
        backup,
        project_before,
        knowledge_before,
    }
}

fn opts(w: &World) -> RestoreOptions<'_> {
    let root: &'static Path = Box::leak(w.dir.join("backups").into_boxed_path());
    RestoreOptions {
        backups_root: root,
        at: T2,
        pin_until: PIN,
        budget: Duration::from_secs(60),
    }
}

fn rows(w: &World, sql: &'static str) -> Vec<String> {
    w.store
        .read(move |tx| {
            tx.prepare(sql)?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap()
}

/// 备份目录里的库文件逐字节不变；备份根的暂存里没有留下迁移过的副本。
fn backup_untouched(w: &World, before: &[u8]) {
    let db = w.dir.join("backups").join(&w.backup).join("atm.sqlite");
    assert_eq!(
        fs::read(db).unwrap(),
        before,
        "the backup itself is not migrated"
    );
    let staging = w.dir.join("backups").join(".staging");
    if staging.exists() {
        assert!(
            fs::read_dir(&staging).unwrap().next().is_none(),
            "scratch left behind"
        );
    }
}

#[test]
fn a_project_is_restored_from_a_previous_schema_backup() {
    let w = world("project");
    let vb = verify_backup(&w.store, &w.dir.join("backups"), &w.backup).unwrap();
    assert!(vb.upgrade, "the backup is from the previous schema");
    let bytes = fs::read(w.dir.join("backups").join(&w.backup).join("atm.sqlite")).unwrap();
    restore_project(&w.store, &w.backup, "PA", &opts(&w)).unwrap();
    assert_eq!(rows(&w, PROJECT_ROWS), w.project_before);
    // 新列取迁移给的值（NULL）；库仍是本程序的 schema，触发器都在。
    let (nulls, triggers): (i64, i64) = w
        .store
        .read(|tx| {
            tx.query_row(
                "SELECT (SELECT count(*) FROM work_items WHERE assigned_site IS NOT NULL)
                      + (SELECT count(*) FROM projects WHERE home_site IS NOT NULL)
                      + (SELECT count(*) FROM agent_sessions WHERE origin_site IS NOT NULL),
                        (SELECT count(*) FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'sync\\_%' ESCAPE '\\')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .unwrap();
    assert_eq!(nulls, 0);
    assert!(triggers > 0);
    backup_untouched(&w, &bytes);
    // 知识库没被按范围恢复动过。
    assert_ne!(rows(&w, KNOWLEDGE_ROWS), w.knowledge_before);
}

#[test]
fn the_knowledge_base_is_restored_from_a_previous_schema_backup() {
    let w = world("knowledge");
    let bytes = fs::read(w.dir.join("backups").join(&w.backup).join("atm.sqlite")).unwrap();
    restore_knowledge(&w.store, &w.backup, &opts(&w)).unwrap();
    assert_eq!(rows(&w, KNOWLEDGE_ROWS), w.knowledge_before);
    backup_untouched(&w, &bytes);
}

#[test]
fn a_project_in_a_previous_schema_backup_imports_as_a_new_project() {
    let w = world("import");
    let vb = verify_backup(&w.store, &w.dir.join("backups"), &w.backup).unwrap();
    let got = package::import_project(
        &w.store,
        ImportSource::WholeBackupProject {
            backup: &vb,
            project_id: "PA",
        },
        &ImportOptions {
            exports_dir: &w.dir.join("exports"),
            at: T2,
            code: Some("ALPHA2"),
            source_label: "test",
        },
    )
    .unwrap();
    let new = got.project_id.clone();
    let titles: Vec<String> = w
        .store
        .read(move |tx| {
            tx.prepare("SELECT title FROM work_items WHERE project_id = ?1 ORDER BY local_no")?
                .query_map([&new], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap();
    assert_eq!(titles, ["first", "second"]);
    // 原项目不受影响。
    assert!(
        rows(&w, PROJECT_ROWS)
            .iter()
            .any(|r| r.contains("|changed|"))
    );
}

#[test]
fn a_newer_schema_backup_is_still_refused() {
    let w = world("newer");
    // 让登记的那份备份看起来出自更新的程序：库里多一条本程序不认识的迁移（manifest 与登记照改，只差 schema）。
    let bdir = w.dir.join("backups").join(&w.backup);
    {
        let c = Connection::open(bdir.join("atm.sqlite")).unwrap();
        c.execute(
            "INSERT INTO schema_migrations VALUES (999, 'from_the_future', 'x', 't')",
            [],
        )
        .unwrap();
    }
    let bytes = fs::read(bdir.join("atm.sqlite")).unwrap();
    let sha: String = {
        use sha2::Digest;
        sha2::Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let path = bdir.join("manifest.json");
    let mut m: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    m["db"]["sha256"] = serde_json::json!(sha);
    m["db"]["sizeBytes"] = serde_json::json!(bytes.len());
    fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
    let (id, size) = (w.backup.clone(), bytes.len() as i64);
    w.store
        .write(move |tx| {
            tx.execute(
                "UPDATE backups SET sha256 = ?2, size_bytes = ?3 WHERE id = ?1",
                params![id, sha, size],
            )
        })
        .unwrap();
    assert!(matches!(
        verify_backup(&w.store, &w.dir.join("backups"), &w.backup),
        Err(BackupError::SchemaMismatch)
    ));
    assert!(matches!(
        restore_project(&w.store, &w.backup, "PA", &opts(&w)),
        Err(BackupError::SchemaMismatch)
    ));
    assert!(
        rows(&w, PROJECT_ROWS)
            .iter()
            .any(|r| r.contains("|changed|"))
    );
}

/// 迁移副本做好之后、业务恢复之前失败（附件暂存目录的位置被一个文件占着）：副本照样删掉，备份本身不动。
#[test]
fn the_migrated_copy_is_removed_when_the_restore_fails_early() {
    let w = world("early-failure");
    let bytes = fs::read(w.dir.join("backups").join(&w.backup).join("atm.sqlite")).unwrap();
    let blocker = w
        .dir
        .join("data")
        .join("artifacts")
        .join(".restore-staging");
    fs::create_dir_all(blocker.parent().unwrap()).unwrap();
    fs::write(&blocker, b"not a directory").unwrap();
    restore_project(&w.store, &w.backup, "PA", &opts(&w)).unwrap_err();
    backup_untouched(&w, &bytes);
    // 知识库不碰附件：用零预算让恢复事务失败。
    let short = RestoreOptions {
        budget: Duration::ZERO,
        ..opts(&w)
    };
    restore_knowledge(&w.store, &w.backup, &short).unwrap_err();
    backup_untouched(&w, &bytes);
}
