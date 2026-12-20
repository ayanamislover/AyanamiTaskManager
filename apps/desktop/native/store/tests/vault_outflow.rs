//! 密钥库表的外流路径（ADR-020 §2.2，规格 docs/secrets-vault.md §3.3；WI-01）：
//!
//! - 项目导出：最终包里每张 `vault_*` 表都在（包库由迁移新建）且零行；源库里有密钥库数据。阳性对照：往包库里
//!   故意复制一行，检查必须报出来。JSON / CSV 导出里也没有密钥库内容。
//! - 导出临时快照（`exports\.staging`，整库 `VACUUM INTO`，暂时含密钥库密文）：正常结束、导出失败之后都不在；
//!   上一次删不掉的残留由下一次导出清掉（规格只承诺尽力清理，这三种情形各一条）。
//! - 整库备份：`vault_*` 随库进备份（值是密文）；`<数据目录>/vault/` 下的 keyring 不在备份目录里。
//! - 按范围恢复：项目表清单与知识恢复都不含 `vault_`（静态断言）。
//! - ADR-019 账本捕获：触发器生成器的表清单不含 `vault_`（静态断言）。
//! - 项目永久删除：有活动运行时拒绝；授权、申请、目录已清的运行删除，目录未清的运行保留；条目不动。

use atm_store::package::{self, ExportOptions, Format, NOT_PACKAGED, PACKAGED_TABLES, STAGING_DIR};
use atm_store::purge::{PurgeError, purge_project};
use atm_store::restore::{PROJECT_TABLES, PROJECT_TABLES_HANDLED_ELSEWHERE};
use atm_store::vault_schema::{VAULT_PROJECT_TABLES, VAULT_TABLES};
use atm_store::{Config, Store};
use rusqlite::{Connection, params};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const T0: &str = "2026-12-11T00:00:00.000Z";
/// 密钥库行里的哨兵：任何一个出现在不该出现的地方就红。
const NAME: &str = "VAULT_SENTINEL_NAME";
const CIPHER: &[u8] = b"VAULT-SENTINEL-CIPHERTEXT-BYTES";
const GRANT_ARG: &str = "vault-sentinel-grant-arg";

fn dir(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .join("target")
        });
    let d = target.join("store-tests").join(format!("vault-{name}"));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

struct World {
    root: PathBuf,
    store: Store,
}

impl World {
    fn exports(&self) -> PathBuf {
        self.root.join("exports")
    }
}

/// 一个项目 PA（回收站里，可以永久删除）、一个项目 PB，以及每张 `vault_*` 表至少一行。
fn world(name: &str) -> World {
    let root = dir(name);
    let store = Store::open(
        &root.join("atm.sqlite"),
        Config {
            write_budget: Duration::from_secs(30),
            idle_checkpoint: Duration::from_secs(3600),
            ..Config::default()
        },
    )
    .unwrap();
    store
        .write(|tx| {
            tx.execute_batch(&format!(
                "INSERT INTO app_meta (singleton, schema_version, data_root_id, generation, instance_epoch, scope_gen_counter, created_at, updated_at)
                   VALUES (1, 1, 'ROOT', 'G', 'EPOCH-1', 2, '{T0}', '{T0}');
                 INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at) VALUES
                   (1, 'PROJECT', 'PA', 'CREATED', 'EA', '{T0}'),
                   (2, 'PROJECT', 'PB', 'CREATED', 'EB', '{T0}');
                 INSERT INTO projects (id, code, name, lifecycle, meta_version, project_seq, scope_gen, epoch, created_at, updated_at)
                   VALUES ('PA', 'ALPHA', 'Alpha', 'TRASHED', 1, 0, 1, 'EA', '{T0}', '{T0}'),
                          ('PB', 'BRAVO', 'Bravo', 'ACTIVE', 1, 0, 2, 'EB', '{T0}', '{T0}');
                 INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at)
                   VALUES ('PA', 'OBJ', 1, 'o', 'ACTIVE', '{T0}', '{T0}');
                 INSERT INTO vault_local (singleton, lk_active, version_seq, updated_at) VALUES (1, 1, 3, '{T0}');
                 INSERT INTO vault_audit (id, at, principal, action, item_ids_json, result)
                   VALUES ('AU1', '{T0}', 'USER', 'ITEM_CREATE', '[\"IT1\"]', 'OK');
                 INSERT INTO vault_project_access (project_id, granted_at) VALUES ('PA', '{T0}'), ('PB', '{T0}');
                 INSERT INTO vault_sync (item_id, vrev, deleted, pending, origin, updated_at)
                   VALUES ('IT0', '0000000000010000-0001', 1, 0, 'other', '{T0}');"
            ))?;
            tx.execute(
                "INSERT INTO vault_items (id, name, kind, size, mode, lk_ver, nonce, cipher, version, created_at, updated_at)
                 VALUES ('IT1', ?1, 'env', 10, 'LOCAL', 1, x'000102030405060708090a0b', ?2, 1, ?3, ?3)",
                params![NAME, CIPHER, T0],
            )?;
            tx.execute_batch(
                "INSERT INTO vault_project_items (project_id, item_id) VALUES ('PA', 'IT1'), ('PB', 'IT1');
                 INSERT INTO vault_project_groups (project_id, grp) VALUES ('PA', 'G'), ('PB', 'G');",
            )?;
            tx.execute(
                "INSERT INTO vault_item_history (id, item_id, name, kind, reason, lk_ver, nonce, cipher, bytes, created_at, expires_at)
                 VALUES ('H1', 'IT1', ?1, 'env', 'OVERWRITTEN', 1, x'000102030405060708090a0b', ?2, 31, ?3, ?3)",
                params![NAME, CIPHER, T0],
            )?;
            for (gid, project) in [("G1", "PA"), ("G2", "PB")] {
                tx.execute(
                    "INSERT INTO vault_grants (id, project_id, name, program, argv_json, cwd_rel, allow_extra_args, env_json, bindings_json,
                                               confirm_each, timeout_s, def_digest, approved_digest, status, version, created_at, updated_at)
                     VALUES (?1, ?2, 'deploy', 'C:\\Tools\\deploy.exe', ?3, '.', 0, '{}', ?4, 0, 600, 'd', 'd', 'ACTIVE', 2, ?5, ?5)",
                    params![gid, project, format!("[\"{GRANT_ARG}\"]"), format!("[{{\"item\":\"{NAME}\",\"env\":\"TOKEN\",\"as\":\"env\"}}]"), T0],
                )?;
                tx.execute(
                    "INSERT INTO vault_requests (id, project_id, name, argv_json, cwd_rel, secrets_json, reason, state, created_at, expires_at)
                     VALUES (?1, ?2, 'deploy', '[]', '.', ?3, 'needs it', 'PENDING', ?4, ?4)",
                    params![format!("RQ-{project}"), project, format!("[\"{NAME}\"]"), T0],
                )?;
            }
            for (id, state, dir_state) in [
                ("RUN-DONE", "EXITED", "REMOVED"),
                ("RUN-NONE", "DENIED", "NONE"),
                ("RUN-LEFT", "EXITED", "REMOVE_FAILED"),
                ("RUN-PLANNED", "FAILED", "PLANNED"),
                ("RUN-PRESENT", "INTERRUPTED", "PRESENT"),
            ] {
                tx.execute(
                    "INSERT INTO vault_runs (id, grant_id, grant_digest, project_id, state, dir_state, created_at)
                     VALUES (?1, 'G1', 'd', 'PA', ?2, ?3, ?4)",
                    params![id, state, dir_state, T0],
                )?;
            }
            tx.execute(
                "INSERT INTO vault_runs (id, grant_id, grant_digest, project_id, state, dir_state, created_at)
                 VALUES ('RUN-B', 'G2', 'd', 'PB', 'EXITED', 'REMOVED', ?1)",
                [T0],
            )?;
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
    // `<数据目录>/vault/keyring.dpapi`：内容是哨兵，只看它会不会被备份或导出带走。
    fs::create_dir_all(root.join("vault")).unwrap();
    fs::write(root.join("vault").join("keyring.dpapi"), CIPHER).unwrap();
    World { root, store }
}

/// 每张表都有数据（守卫的前提：源库不是空的）。
fn assert_source_has_vault_data(w: &World) {
    let counts = vault_counts(&Connection::open(w.root.join("atm.sqlite")).unwrap());
    for (table, n) in &counts {
        assert!(*n > 0, "the source must hold {table} rows: {counts:?}");
    }
    assert_eq!(counts.len(), VAULT_TABLES.len());
}

/// 库里每张 `vault_` 开头的表与行数（按名字枚举，不信任常量表）。
fn vault_counts(c: &Connection) -> Vec<(String, i64)> {
    let tables: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'vault\\_%' ESCAPE '\\' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    tables
        .into_iter()
        .map(|t| {
            let n = c
                .query_row(&format!("SELECT count(*) FROM \"{t}\""), [], |r| r.get(0))
                .unwrap();
            (t, n)
        })
        .collect()
}

/// 守卫：包库里有全部 `vault_*` 表（区分「无表」与「无数据」，只要求后者）且每张零行。
fn package_vault_violations(db: &Path) -> Vec<String> {
    let counts = vault_counts(&Connection::open(db).unwrap());
    let mut bad: Vec<String> = counts
        .iter()
        .filter(|(_, n)| *n != 0)
        .map(|(t, n)| format!("{t}: {n} rows"))
        .collect();
    for t in VAULT_TABLES {
        if !counts.iter().any(|(name, _)| name == t) {
            bad.push(format!("{t}: table missing"));
        }
    }
    bad
}

fn export(w: &World, project: &str, format: Format) -> package::Result<package::Exported> {
    package::export_project(
        &w.store,
        project,
        format,
        &ExportOptions {
            exports_dir: &w.exports(),
            at: T0,
            app_version: "3.0.0-test",
        },
    )
}

fn unzip_db(package: &Path, to: &Path) {
    let mut a = zip::ZipArchive::new(fs::File::open(package).unwrap()).unwrap();
    let mut e = a.by_name("project.sqlite").unwrap();
    let mut b = Vec::new();
    e.read_to_end(&mut b).unwrap();
    fs::write(to, b).unwrap();
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn staging_entries(w: &World) -> Vec<String> {
    match fs::read_dir(w.exports().join(STAGING_DIR)) {
        Ok(d) => d
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[test]
fn the_final_package_has_every_vault_table_with_zero_rows() {
    let w = world("package");
    assert_source_has_vault_data(&w);
    let exported = export(&w, "PA", Format::Package).unwrap();
    let db = w.root.join("package.sqlite");
    unzip_db(&exported.path, &db);
    assert_eq!(package_vault_violations(&db), Vec::<String>::new());
    let bytes = fs::read(&db).unwrap();
    for needle in [NAME.as_bytes(), CIPHER, GRANT_ARG.as_bytes()] {
        assert!(
            !contains(&bytes, needle),
            "{}",
            String::from_utf8_lossy(needle)
        );
    }

    // 阳性对照：故意把源库的一行复制进包库，守卫必须报出来。
    let c = Connection::open(&db).unwrap();
    c.execute(
        "ATTACH DATABASE ?1 AS src",
        [w.root.join("atm.sqlite").to_str().unwrap()],
    )
    .unwrap();
    c.execute_batch(
        "INSERT INTO main.vault_items SELECT * FROM src.vault_items LIMIT 1; DETACH DATABASE src;",
    )
    .unwrap();
    drop(c);
    assert_eq!(
        package_vault_violations(&db),
        vec!["vault_items: 1 rows".to_owned()]
    );
}

#[test]
fn json_and_csv_exports_carry_no_vault_content() {
    let w = world("json-csv");
    assert_source_has_vault_data(&w);
    for format in [Format::Json, Format::Csv] {
        let out = fs::read(export(&w, "PA", format).unwrap().path).unwrap();
        for needle in [NAME.as_bytes(), CIPHER, GRANT_ARG.as_bytes(), b"vault_"] {
            assert!(
                !contains(&out, needle),
                "{format:?}: {}",
                String::from_utf8_lossy(needle)
            );
        }
    }
}

/// 导出临时快照（整库 `VACUUM INTO`，含密钥库密文）的三种情形。
#[test]
fn the_export_snapshot_is_removed_after_success_failure_and_at_the_next_export() {
    let w = world("staging");
    assert_source_has_vault_data(&w);
    // 1. 正常结束：暂存目录是空的。
    export(&w, "PA", Format::Package).unwrap();
    assert_eq!(staging_entries(&w), Vec::<String>::new());
    // 2. 导出失败（快照已经做完，之后找不到项目）：同样清掉。
    assert!(export(&w, "NO-SUCH-PROJECT", Format::Package).is_err());
    assert_eq!(staging_entries(&w), Vec::<String>::new());
    // 3. 上一次删不掉的残留（这里直接造一个：ATM 起的暂存目录名，里面是一份带密钥库数据的整库快照），
    //    下一次导出开始时被清掉。
    let left = w
        .exports()
        .join(STAGING_DIR)
        .join("01J0000000000000000000000V");
    fs::create_dir_all(&left).unwrap();
    fs::copy(w.root.join("atm.sqlite"), left.join("snapshot.sqlite")).unwrap();
    assert!(contains(
        &fs::read(left.join("snapshot.sqlite")).unwrap(),
        CIPHER
    ));
    export(&w, "PA", Format::Package).unwrap();
    assert_eq!(staging_entries(&w), Vec::<String>::new());
}

/// 整库备份含密钥库的表（值是密文），`<数据目录>/vault/` 下的 keyring 不在备份里。
#[test]
fn a_whole_database_backup_keeps_vault_rows_but_not_the_keyring() {
    let w = world("backup");
    let info =
        atm_store::backup::create_backup(&w.store, &w.root.join("backups"), "MANUAL", T0).unwrap();
    let backup_dir = info.dir.clone();
    let mut files = Vec::new();
    let mut stack = vec![backup_dir.clone()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                files.push(p);
            }
        }
    }
    let db = backup_dir.join("atm.sqlite");
    assert!(files.contains(&db), "{files:?}");
    for f in &files {
        assert_ne!(f.file_name().unwrap(), "keyring.dpapi", "{}", f.display());
    }
    let counts = vault_counts(&Connection::open(&db).unwrap());
    assert!(counts.iter().all(|(_, n)| *n > 0), "{counts:?}");
    // 备份里的密钥库内容只有库行本身（keyring 的哨兵内容不另外出现在库之外的文件里）。
    for f in files.iter().filter(|f| **f != db) {
        assert!(!contains(&fs::read(f).unwrap(), CIPHER), "{}", f.display());
    }
}

#[test]
fn scoped_restore_and_ledger_capture_never_name_a_vault_table() {
    for t in PROJECT_TABLES {
        assert!(!t.starts_with("vault_"), "{t}");
    }
    for (t, _) in PROJECT_TABLES_HANDLED_ELSEWHERE {
        assert!(!t.starts_with("vault_"), "{t}");
    }
    // 知识恢复的表写在 SQL 里：整个恢复模块的源码都不许出现 `vault_`。
    let restore = include_str!("../src/restore.rs");
    assert!(
        !restore.contains("vault_"),
        "restore.rs names a vault table"
    );
    for u in atm_store::sync_schema::UNITS {
        assert!(!u.table.starts_with("vault_"), "{}", u.table);
    }
    for t in atm_store::sync_schema::SYNC_PROJECT_TABLES {
        assert!(!t.starts_with("vault_"), "{t}");
    }
    assert!(!atm_store::sync_schema::triggers_sql().contains("vault_"));
    // 项目包的两张清单同样不含（包里只有迁移建出来的空表）。
    for t in PACKAGED_TABLES {
        assert!(!t.starts_with("vault_"), "{t}");
    }
    for (t, _) in NOT_PACKAGED {
        assert!(!t.starts_with("vault_"), "{t}");
    }
    // 带 project_id 的密钥库表都登记在 VAULT_PROJECT_TABLES 里（三处覆盖守卫靠它）。
    let c = Connection::open_in_memory().unwrap();
    for m in atm_store::MIGRATIONS {
        c.execute_batch(m.sql).unwrap();
    }
    let with_project: Vec<String> = c
        .prepare(
            "SELECT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) c
             WHERE m.type = 'table' AND c.name = 'project_id' AND m.name LIKE 'vault%' ORDER BY m.name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let mut listed: Vec<String> = VAULT_PROJECT_TABLES
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    listed.sort();
    assert_eq!(with_project, listed);
}

fn read_ids(w: &World, sql: &str) -> Vec<String> {
    let sql = sql.to_owned();
    w.store
        .read(move |tx| {
            tx.prepare(&sql)?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap()
}

#[test]
fn purging_a_project_removes_its_grants_and_settled_runs_only() {
    let w = world("purge");
    purge_project(&w.store, "PA", "ALPHA", 0).unwrap();
    assert_eq!(
        read_ids(&w, "SELECT id FROM vault_grants ORDER BY id"),
        vec!["G2"]
    );
    assert_eq!(
        read_ids(&w, "SELECT id FROM vault_requests ORDER BY id"),
        vec!["RQ-PB"]
    );
    assert_eq!(
        read_ids(&w, "SELECT project_id FROM vault_project_access"),
        vec!["PB"]
    );
    // 目录还没清完的运行行留下（项目没了也留），其余删掉；别的项目不动。
    assert_eq!(
        read_ids(&w, "SELECT id FROM vault_runs ORDER BY id"),
        vec!["RUN-B", "RUN-LEFT", "RUN-PLANNED", "RUN-PRESENT"]
    );
    // 条目不属于项目。
    assert_eq!(read_ids(&w, "SELECT id FROM vault_items"), vec!["IT1"]);
    assert_eq!(
        read_ids(&w, "SELECT id FROM vault_item_history"),
        vec!["H1"]
    );
}

#[test]
fn an_active_vault_run_blocks_the_purge_and_changes_nothing() {
    for state in ["WAITING_USER", "STARTING", "RUNNING"] {
        let w = world(&format!("purge-active-{state}"));
        w.store
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO vault_runs (id, grant_id, grant_digest, project_id, state, dir_state, created_at)
                     VALUES ('RUN-LIVE', 'G1', 'd', 'PA', ?1, 'PRESENT', ?2)",
                    params![state, T0],
                )
            })
            .unwrap();
        assert!(
            matches!(
                purge_project(&w.store, "PA", "ALPHA", 0),
                Err(PurgeError::ActiveVaultRun)
            ),
            "{state}"
        );
        assert_eq!(
            read_ids(&w, "SELECT id FROM projects WHERE id = 'PA'"),
            vec!["PA"]
        );
        assert_eq!(
            read_ids(&w, "SELECT id FROM vault_grants ORDER BY id"),
            vec!["G1", "G2"]
        );
        assert_eq!(read_ids(&w, "SELECT id FROM vault_runs").len(), 7);
    }
}
