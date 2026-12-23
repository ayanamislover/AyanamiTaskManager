//! 多台电脑同步的 schema（WI-02，规格 `docs/multi-device-sync.md` §3、§10.0）：
//! 迁移文件与生成器一致、触发器与单元清单一致、触发器行为、连接钩子、从 v1 升级（PRE_MIGRATION、不改已有值）、拒绝降级。

use atm_store::sync_schema::{
    self, GENERATED_BEGIN, GENERATED_END, MIGRATION_NAME, Merge, UNITS, generated_section,
    triggers_sql,
};
use atm_store::{MIGRATIONS, StoreError, open, sync_hooks};
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn dir(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .join("target")
        });
    let dir = target.join("store-tests").join(format!("sync-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const T: &str = "2026-12-10T00:00:00.000Z";

/// 一个项目，带 objective、agent、session、一条任务 W1、一条检查项、一条记录。
fn seed(c: &Connection, id: &str, code: &str, g: i64) {
    c.execute_batch(&format!(
        "INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at) VALUES ({g}, 'PROJECT', '{id}', 'CREATED', 'E', '{T}');
         INSERT INTO projects (id, code, name, lifecycle, scope_gen, epoch, created_at, updated_at) VALUES ('{id}', '{code}', 'n', 'ACTIVE', {g}, 'E', '{T}', '{T}');
         INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at) VALUES ('{id}', 'OBJ', 1, 'o', 'ACTIVE', '{T}', '{T}');
         INSERT INTO agents (project_id, id, display_name, client_kind, created_at, updated_at) VALUES ('{id}', 'claude', 'Claude', 'cli', '{T}', '{T}');
         INSERT INTO agent_sessions (project_id, id, agent_id, role, work_state, connection_state, started_at, updated_at)
           VALUES ('{id}', 'S1', 'claude', 'PRIMARY', 'IDLE', 'ONLINE', '{T}', '{T}');
         INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('{id}', 'W1', 1, 'OBJ', 'TASK', 't', 'BACKLOG', 'NORMAL', '{T}', '{T}');
         INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('{id}', 'W2', 2, 'OBJ', 'TASK', 'u', 'BACKLOG', 'NORMAL', '{T}', '{T}');
         INSERT INTO work_item_relations (project_id, source_id, target_id, relation_type, created_at) VALUES ('{id}', 'W1', 'W2', 'BLOCKS', '{T}');
         INSERT INTO checklist_items (project_id, id, work_item_id, title, kind, status, created_at, updated_at)
           VALUES ('{id}', 'CK1', 'W1', 'c', 'ACCEPTANCE', 'TODO', '{T}', '{T}');
         INSERT INTO records (project_id, id, local_no, kind, title, summary, importance, status, actor, created_at, updated_at)
           VALUES ('{id}', 'R1', 1, 'FACT', 'r', 's', 'NORMAL', 'ACTIVE', 'claude', '{T}', '{T}');"
    ))
    .unwrap();
}

fn dirty(c: &Connection) -> Vec<(String, String, String)> {
    c.prepare("SELECT project_id, unit_type, unit_id FROM sync_dirty ORDER BY project_id, unit_type, unit_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn units(c: &Connection) -> Vec<String> {
    dirty(c).into_iter().map(|(_, u, _)| u).collect()
}

fn clear(c: &Connection) {
    c.execute("DELETE FROM sync_dirty", []).unwrap();
    if let Some(h) = sync_hooks::of(c) {
        h.flushed();
    }
}

// ---------- 迁移文件 ----------

#[test]
fn the_migration_is_the_next_number_and_its_triggers_are_generated() {
    // 同步迁移之后可以再有别的迁移（远端会话只读是 3，密钥库阶段 A 是 4）：按名字找，编号整体不留空。
    let m = MIGRATIONS
        .iter()
        .find(|m| m.name == MIGRATION_NAME)
        .unwrap();
    assert_eq!(m.version, 2);
    for (i, m) in MIGRATIONS.iter().enumerate() {
        assert_eq!(
            m.version,
            i as i64 + 1,
            "migrations are numbered without gaps"
        );
    }
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("migrations")
        .join(format!("{:04}_{MIGRATION_NAME}.sql", m.version));
    let on_disk = std::fs::read_to_string(&file).unwrap();
    assert_eq!(on_disk, m.sql, "{} is the compiled-in text", file.display());
    assert!(!m.sql.contains('\r'), "LF only");
    assert_eq!(m.sql.matches(GENERATED_BEGIN).count(), 1);
    assert_eq!(m.sql.matches(GENERATED_END).count(), 1);
    assert_eq!(
        generated_section(m.sql),
        Some(triggers_sql().as_str()),
        "the trigger section differs from the generator: run `cargo run -p atm-store --example gen_sync_triggers`"
    );
    // 生成段以外没有手写的触发器。
    let outside = m.sql.replace(generated_section(m.sql).unwrap(), "");
    assert!(
        !outside.contains("CREATE TRIGGER"),
        "triggers are generated only"
    );
    assert_eq!(sync_schema::migration_sql(), m.sql);
}

#[test]
fn a_tampered_generated_section_is_detected() {
    // 阳性对照：改掉生成段里的一列，比对必须失败。
    let m = MIGRATIONS
        .iter()
        .find(|m| m.name == MIGRATION_NAME)
        .unwrap();
    let tampered = m.sql.replacen(
        "OLD.status IS NOT NEW.status",
        "OLD.status IS NOT OLD.status",
        1,
    );
    assert_ne!(generated_section(&tampered), Some(triggers_sql().as_str()));
    let missing = m.sql.replacen(GENERATED_END, "", 1);
    assert_eq!(generated_section(&missing), None);
}

/// 远端会话守卫（评审 min-r3）：在多机同步迁移之后的那条迁移里，文本与 `REMOTE_SESSION_GUARD` 逐字一致，
/// 除了它没有别的触发器。
#[test]
fn the_remote_session_guard_is_its_own_migration_after_the_sync_schema() {
    let sync = MIGRATIONS
        .iter()
        .find(|m| m.name == MIGRATION_NAME)
        .unwrap();
    let m = MIGRATIONS
        .iter()
        .find(|m| m.name == sync_schema::REMOTE_SESSION_MIGRATION_NAME)
        .unwrap();
    assert_eq!(m.version, sync.version + 1);
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("migrations")
        .join(format!("{:04}_{}.sql", m.version, m.name));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), m.sql);
    assert!(!m.sql.contains('\r'), "LF only");
    assert!(m.sql.ends_with(sync_schema::REMOTE_SESSION_GUARD));
    assert_eq!(m.sql.matches("CREATE TRIGGER").count(), 2);
    assert!(
        sync_schema::REMOTE_SESSION_GUARD.contains(&format!("'{}'", sync_schema::REMOTE_SESSION))
    );
}

/// 远端会话守卫的行为：同步中的项目里，远端会话行改不了、删不掉（本机会话照常）；应用器持有 `sync_applying`
/// 时能改；项目不在同步里（退出之后、只留在本机）时整项目的管理操作照常能删。
#[test]
fn a_remote_session_is_read_only_outside_the_applier_while_its_project_syncs() {
    let c = world_in_tx("remote-session");
    c.execute_batch(
        "INSERT INTO agent_sessions (project_id, id, agent_id, role, work_state, connection_state, started_at, updated_at, origin_site)
           VALUES ('P1', 'REMOTE', 'claude', 'PRIMARY', 'IDLE', 'ONLINE', '2026-01-01', '2026-01-01', 1),
                  ('P1', 'LOCAL', 'claude', 'PRIMARY', 'IDLE', 'ONLINE', '2026-01-01', '2026-01-01', NULL);
         INSERT INTO sync_scope VALUES ('P1', 'base');",
    )
    .unwrap();
    let refused = |sql: &str| {
        let err = c.execute(sql, []).unwrap_err();
        assert!(
            err.to_string().contains(sync_schema::REMOTE_SESSION),
            "{sql}: {err}"
        );
    };
    refused("UPDATE agent_sessions SET connection_state = 'CLOSED' WHERE id = 'REMOTE'");
    refused("UPDATE agent_sessions SET git_branch = 'main' WHERE id = 'REMOTE'");
    refused("DELETE FROM agent_sessions WHERE id = 'REMOTE'");
    c.execute(
        "UPDATE agent_sessions SET connection_state = 'CLOSED' WHERE id = 'LOCAL'",
        [],
    )
    .unwrap();
    // 应用器照常能改。
    c.execute("INSERT INTO sync_applying VALUES (1)", [])
        .unwrap();
    c.execute(
        "UPDATE agent_sessions SET git_branch = 'feature-a' WHERE id = 'REMOTE'",
        [],
    )
    .unwrap();
    c.execute("DELETE FROM sync_applying", []).unwrap();
    // 不再同步之后（范围删掉）：整项目的本机管理操作能删它。
    clear(&c);
    c.execute("DELETE FROM sync_scope", []).unwrap();
    c.execute("DELETE FROM agent_sessions WHERE id = 'REMOTE'", [])
        .unwrap();
}

// ---------- 触发器与清单一致（守卫②的 schema 侧） ----------

fn trigger_sql(c: &Connection) -> BTreeMap<String, (String, String)> {
    c.prepare("SELECT name, tbl_name, sql FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'sync\\_%' ESCAPE '\\'")
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn table_columns(c: &Connection, table: &str) -> Vec<String> {
    c.prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")
        .unwrap()
        .query_map([table], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// `AFTER UPDATE OF a, b ON t` 里的列。
fn update_of(sql: &str) -> BTreeSet<String> {
    let start = sql.find("AFTER UPDATE OF ").unwrap() + "AFTER UPDATE OF ".len();
    let end = start + sql[start..].find(" ON ").unwrap();
    sql[start..end].split(", ").map(str::to_string).collect()
}

/// 一张表属于哪一类（评审 R7-P1-03 的前提守卫）：`Watched` 的表被外部修改的证据触发器整表覆盖；`Machinery` 是同步
/// 机制自身的表（外部改它们不在支持范围）；`Fts` 是全文索引（虚表上不能建触发器，内容由被覆盖的表派生，发件与
/// 手机快照不读它）。都不是就是 `None`：新加的表必须先归类。
#[derive(Debug, PartialEq, Eq)]
enum Class {
    Watched,
    Machinery,
    Fts,
    /// 本机专用、不出站（`sync_schema::LOCAL_ONLY`，例如密钥库）。
    LocalOnly,
}

fn classify(table: &str) -> Option<Class> {
    if atm_store::sync_schema::WATCHED.contains(&table)
        || atm_store::sync_schema::WATCHED_LATER.contains(&table)
    {
        Some(Class::Watched)
    } else if atm_store::sync_schema::LOCAL_ONLY.contains(&table) {
        Some(Class::LocalOnly)
    } else if table.starts_with("sync_")
        || table == "schema_migrations"
        || table.starts_with("sqlite_")
    {
        Some(Class::Machinery)
    } else if table.ends_with("_fts") || table.contains("_fts_") {
        Some(Class::Fts)
    } else {
        None
    }
}

/// 密钥库上云的桥（`sync/src/desk_vault.rs`）里不能出现的写法：LK 与明文只在密钥库服务与 `atm_vault` 里。
const BRIDGE_NEVER: &[&str] = &[
    "open_item",
    "seal_item",
    "open_sync",
    "seal_sync",
    "keyring",
    "SecretBytes",
    "SecretText",
    "expose_secret",
    "atm_vault",
];

/// 评审 R7-P1-03：「没有证据就没有外部修改」这条前提的守卫。发件（镜像、闭包、事件、派生值）与手机快照、回执读的
/// 任何表、任何列，都在库里某张表上；库里每一张表要么被证据触发器整表覆盖（插入、任何列的更新、删除各一个，
/// 且真的建在库里），要么是同步机制自身或全文索引。新加一张表不归类即红。
#[test]
fn every_table_is_covered_by_the_external_change_evidence() {
    let d = dir("touch-cover");
    let c = open(&d.join("atm.sqlite")).unwrap();
    let tables: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let triggers: BTreeSet<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut unclassified = Vec::new();
    for t in &tables {
        match classify(t) {
            Some(Class::Watched) => {
                for suffix in ["ai", "au", "ad"] {
                    let name = format!("sync_touch_{t}_{suffix}");
                    assert!(triggers.contains(&name), "{name}");
                }
            }
            Some(_) => {}
            None => unclassified.push(t.clone()),
        }
    }
    assert!(
        unclassified.is_empty(),
        "classify these tables: {unclassified:?}"
    );
    // 后来的表：证据触发器逐字出现在建它的迁移里。
    for t in atm_store::sync_schema::WATCHED_LATER {
        let later = atm_store::sync_schema::later_triggers_sql(t);
        assert!(MIGRATIONS.iter().any(|m| m.sql.contains(&later)), "{t}");
    }
    // 清单里的表都真的存在、没有重复。
    let all: BTreeSet<&str> = tables.iter().map(String::as_str).collect();
    let watched: BTreeSet<&str> = atm_store::sync_schema::WATCHED.iter().copied().collect();
    assert_eq!(watched.len(), atm_store::sync_schema::WATCHED.len());
    assert!(
        watched.is_subset(&all),
        "{:?}",
        watched.difference(&all).collect::<Vec<_>>()
    );
    // 全文索引确实是虚表或它的影子表（不是名字碰巧带 `_fts` 的普通表）。
    for t in tables.iter().filter(|t| classify(t) == Some(Class::Fts)) {
        let base = t.split("_fts").next().unwrap();
        let virtual_table = format!("{base}_fts");
        let sql: String = c
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = ?1",
                [&virtual_table],
                |r| r.get(0),
            )
            .unwrap();
        assert!(sql.starts_with("CREATE VIRTUAL TABLE"), "{t}: {sql}");
    }
    // 本机专用的表不在捕获里，也不出站：不在 WATCHED、UNITS 里，出站读取路径不提它们（也不提 `vault_`）。
    // 唯一的例外是密钥库上云的桥（ATM-D-797）：它经密钥库服务拿 VK 密文，可以叫 `vault_` 开头的服务方法，但同样
    // 不提这些表名，也不碰 LK 与明文的接口。
    for t in atm_store::sync_schema::LOCAL_ONLY {
        assert!(!atm_store::sync_schema::WATCHED.contains(t), "{t}");
        assert!(UNITS.iter().all(|u| u.table != *t), "{t}");
    }
    let native = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let bridge = native.join("sync").join("src").join("desk_vault.rs");
    assert!(bridge.is_file(), "{}", bridge.display());
    let mut mentions = Vec::new();
    for dir in [
        "sync/src",
        "store/src/sync",
        "service/src/ui",
        "service/src/read",
    ] {
        for f in rust_files(&native.join(dir)) {
            let text = std::fs::read_to_string(&f).unwrap();
            let words: Vec<&str> = if f == bridge {
                atm_store::sync_schema::LOCAL_ONLY
                    .iter()
                    .copied()
                    .chain(BRIDGE_NEVER.iter().copied())
                    .collect()
            } else {
                std::iter::once("vault_")
                    .chain(atm_store::sync_schema::LOCAL_ONLY.iter().copied())
                    .collect()
            };
            for word in words {
                if text.contains(word) {
                    mentions.push(format!("{}: {word}", f.display()));
                }
            }
        }
    }
    assert!(
        mentions.is_empty(),
        "outbound read paths mention local-only tables: {mentions:#?}"
    );
    // 阳性对照：一张新表、一张名字像同步表以外的表都归不了类；`vault_` 的表也要逐表登记。
    assert_eq!(
        classify("vault_entries"),
        None,
        "vault tables are listed one by one"
    );
    assert_eq!(classify("work_item_notes"), None);
    assert_eq!(classify("sync_touch"), Some(Class::Machinery));
}

#[test]
fn every_replicated_column_is_watched_and_no_other_column_is() {
    let d = dir("watch");
    let c = open(&d.join("atm.sqlite")).unwrap();
    let triggers = trigger_sql(&c);
    let mut watched_by_table: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for u in UNITS {
        let name = u.code.trim_start_matches('$');
        let cols = table_columns(&c, u.table);
        for col in u.columns.iter().chain(u.watch) {
            assert!(
                cols.iter().any(|x| x == col),
                "{}.{col} ({}) exists",
                u.table,
                u.code
            );
        }
        let ai = triggers
            .get(&format!("sync_{name}_ai"))
            .unwrap_or_else(|| panic!("{} has an insert trigger", u.code));
        assert_eq!(ai.0, u.table);
        match triggers.get(&format!("sync_{name}_au")) {
            Some((table, sql)) => {
                assert_eq!(table, u.table);
                let got = update_of(sql);
                let want: BTreeSet<String> = u.watch.iter().map(|s| s.to_string()).collect();
                assert_eq!(got, want, "{} watches its replicated columns", u.code);
                watched_by_table.entry(u.table).or_default().extend(got);
            }
            None => assert!(u.watch.is_empty(), "{} has an update trigger", u.code),
        }
        assert_eq!(
            triggers.contains_key(&format!("sync_{name}_ad")),
            u.delete,
            "{} delete trigger",
            u.code
        );
        // L 与 M 单元：监听列就是复制列（kb 的镜像另行组成，监听头表的两列）。
        if matches!(u.merge, Merge::L | Merge::M) && u.code != "kb" {
            assert_eq!(
                u.columns, u.watch,
                "{} watches exactly its replicated columns",
                u.code
            );
        }
    }
    // pu 复制全部列（project_id 除外）。
    let pu = UNITS.iter().find(|u| u.code == "pu").unwrap();
    let all: Vec<String> = table_columns(&c, "progress_updates")
        .into_iter()
        .filter(|x| x != "project_id")
        .collect();
    assert_eq!(
        pu.columns,
        all.iter().map(String::as_str).collect::<Vec<_>>()
    );
    // 不复制的列不在任何监听里（§4 末尾那一句）。
    for (table, cols) in &watched_by_table {
        for never in [
            "version",
            "updated_at",
            "computed_progress",
            "progress_source",
            "heartbeat_at",
            "source_quick_id",
            "connection_state",
            "client_identity",
            "checkpoint_sequence",
            "git_head",
        ] {
            assert!(!cols.contains(never), "{table}.{never} is not replicated");
        }
    }
    // 生成的触发器正好是清单里的这些，加 slug 守卫，再加迁移 0003 的两个远端会话守卫（评审 min-r3）。
    let expected: usize = UNITS
        .iter()
        .map(|u| 1 + usize::from(!u.watch.is_empty()) + usize::from(u.delete))
        .sum::<usize>()
        + 1
        + 3 * atm_store::sync_schema::WATCHED.len()
        + 3 * atm_store::sync_schema::WATCHED_LATER.len()
        + 2;
    assert_eq!(triggers.len(), expected);
    assert!(triggers.contains_key("sync_kb_slug_bu"));
    assert!(triggers.contains_key("sync_remote_session_bu"));
    assert!(triggers.contains_key("sync_remote_session_bd"));
}

// ---------- 触发器行为（§10.0 已用 SQLite 验证过的写法） ----------

fn world(name: &str) -> Connection {
    let d = dir(name);
    let c = open(&d.join("atm.sqlite")).unwrap();
    seed(&c, "P1", "AAA", 1);
    knowledge(&c);
    c
}

/// 同上，并开一个事务：开启捕获后，标了脏却不 flush 的自动提交语句会被提交钩子否决（§3.4），
/// 所以观察触发器的用例都在一个不提交的事务里做，用 [`clear`] 代替 flush。
fn world_in_tx(name: &str) -> Connection {
    let c = world(name);
    c.execute_batch("BEGIN").unwrap();
    c
}

#[test]
fn nothing_is_marked_while_no_scope_is_captured() {
    let c = world("off");
    // seed 已经写过全部复制表；再改一轮：从未开启同步时 sync_dirty 永远为空。
    c.execute_batch(
        "UPDATE work_items SET status = 'DONE', title = 'x', ever_claimed_at = 't' WHERE id = 'W1';
         UPDATE projects SET name = 'm';
         DELETE FROM work_item_relations;
         UPDATE knowledge_entries SET slug = 'z';",
    )
    .unwrap();
    assert!(dirty(&c).is_empty());
    let space: i64 = c
        .query_row("SELECT count(*) FROM sync_space", [], |r| r.get(0))
        .unwrap();
    assert_eq!(space, 0);
}

#[test]
fn captured_writes_mark_their_units_and_only_real_changes_count() {
    let c = world_in_tx("on");
    c.execute("INSERT INTO sync_scope VALUES ('P1', 'base')", [])
        .unwrap();
    // 新任务：内容组、状态组、活动时间三个单元（按单元代码排序比较）。
    c.execute(
        "INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
         VALUES ('P1', 'W3', 3, 'OBJ', 'TASK', 't', 'BACKLOG', 'NORMAL', ?1, ?1)",
        [T],
    )
    .unwrap();
    assert_eq!(
        dirty(&c),
        vec![
            ("P1".into(), "wia".into(), "\"W3\"".into()),
            ("P1".into(), "wic".into(), "\"W3\"".into()),
            ("P1".into(), "wis".into(), "\"W3\"".into()),
        ]
    );
    clear(&c);
    // 整行回写同值、只改不复制的列：不标脏。
    c.execute("UPDATE work_items SET title = title, status = status, version = version + 1, updated_at = 'u' WHERE id = 'W3'", []).unwrap();
    assert!(dirty(&c).is_empty());
    // 只改状态组。
    c.execute("UPDATE work_items SET status = 'DONE' WHERE id = 'W3'", [])
        .unwrap();
    assert_eq!(units(&c), ["wis"]);
    clear(&c);
    // 新列 assigned_site 属于状态组。
    c.execute(
        "UPDATE work_items SET assigned_site = 2 WHERE id = 'W3'",
        [],
    )
    .unwrap();
    assert_eq!(units(&c), ["wis"]);
    clear(&c);
    // projects 的项目表达式是 NEW.id。
    c.execute("UPDATE projects SET name = 'm' WHERE id = 'P1'", [])
        .unwrap();
    assert_eq!(
        dirty(&c),
        vec![("P1".into(), "prj".into(), "\"P1\"".into())]
    );
    clear(&c);
    c.execute(
        "UPDATE projects SET health = 'AT_RISK', version = version + 1 WHERE id = 'P1'",
        [],
    )
    .unwrap();
    assert!(dirty(&c).is_empty());
    // 关系删除：OLD 生成 json_array 身份。
    c.execute("DELETE FROM work_item_relations WHERE source_id = 'W1'", [])
        .unwrap();
    assert_eq!(
        dirty(&c),
        vec![(
            "P1".into(),
            "rel".into(),
            "[\"W1\",\"W2\",\"BLOCKS\"]".into()
        )]
    );
    clear(&c);
    // 会话：存根在 base，其余列在 sessions（未打开）。
    c.execute("UPDATE agent_sessions SET cwd = 'x' WHERE id = 'S1'", [])
        .unwrap();
    assert!(dirty(&c).is_empty());
    c.execute(
        "UPDATE agent_sessions SET closed_at = 't', origin_site = 3 WHERE id = 'S1'",
        [],
    )
    .unwrap();
    assert_eq!(units(&c), ["ses"]);
    clear(&c);
    // 事件只在 INSERT 标脏。
    c.execute(
        "INSERT INTO events (project_id, seq, id, type, actor_type, actor_id, aggregate_type, aggregate_id, payload_json, created_at)
         VALUES ('P1', 1, 'EV1', 'work.created', 'AGENT', 'claude', 'WORK_ITEM', 'W3', '{}', ?1)",
        [T],
    )
    .unwrap();
    assert_eq!(
        dirty(&c),
        vec![("P1".into(), "$ev".into(), "\"EV1\"".into())]
    );
    clear(&c);
    // 别的项目不受影响。
    seed(&c, "P2", "BBB", 2);
    assert!(dirty(&c).is_empty());
}

#[test]
fn records_follow_their_scope_and_the_applying_marker_silences_capture() {
    let c = world_in_tx("records");
    c.execute("INSERT INTO sync_scope VALUES ('P1', 'base')", [])
        .unwrap();
    c.execute("UPDATE records SET title = 'a' WHERE id = 'R1'", [])
        .unwrap();
    assert!(
        dirty(&c).is_empty(),
        "ordinary records need the records scope"
    );
    c.execute(
        "UPDATE records SET title = 'b', scope = 'REVIEW_AUDIT' WHERE id = 'R1'",
        [],
    )
    .unwrap();
    assert_eq!(units(&c), ["rec"], "review audit records are base");
    clear(&c);
    c.execute("INSERT INTO sync_scope VALUES ('P1', 'records')", [])
        .unwrap();
    c.execute(
        "UPDATE records SET title = 'c', scope = 'PROJECT' WHERE id = 'R1'",
        [],
    )
    .unwrap();
    assert_eq!(units(&c), ["rec"]);
    clear(&c);
    c.execute("INSERT INTO sync_applying VALUES (1)", [])
        .unwrap();
    c.execute("UPDATE records SET title = 'd' WHERE id = 'R1'", [])
        .unwrap();
    c.execute("UPDATE work_items SET status = 'DONE' WHERE id = 'W1'", [])
        .unwrap();
    assert!(dirty(&c).is_empty(), "applying remote data is not captured");
    // 外层持有、内层不持有（§6.1.5）：INSERT OR IGNORE 的 changes() 区分两者。
    let inner = c
        .execute("INSERT OR IGNORE INTO sync_applying VALUES (1)", [])
        .unwrap();
    assert_eq!(inner, 0);
}

fn knowledge(c: &Connection) {
    c.execute_batch(
        "BEGIN;
         INSERT INTO knowledge_entries (id, slug, head_revision, version) VALUES ('K1', 'old', 1, 1);
         INSERT INTO knowledge_revisions (entry_id, revision, revision_id, snapshot) VALUES ('K1', 1, 'KR1', '{}');
         COMMIT;",
    )
    .unwrap();
}

#[test]
fn knowledge_is_captured_by_slug_and_a_synced_slug_cannot_change() {
    let c = world_in_tx("kb");
    c.execute(
        "UPDATE knowledge_entries SET slug = 'renamed' WHERE id = 'K1'",
        [],
    )
    .unwrap();
    assert!(dirty(&c).is_empty());
    c.execute("INSERT INTO sync_scope VALUES ('', 'kb')", [])
        .unwrap();
    c.execute(
        "UPDATE knowledge_entries SET archived = 1 WHERE id = 'K1'",
        [],
    )
    .unwrap();
    assert_eq!(
        dirty(&c),
        vec![("".into(), "kb".into(), "\"renamed\"".into())]
    );
    clear(&c);
    let err = c
        .execute(
            "UPDATE knowledge_entries SET slug = 'again' WHERE id = 'K1'",
            [],
        )
        .unwrap_err();
    assert!(err.to_string().contains(sync_schema::SLUG_SYNCED), "{err}");
    // 同值回写不算改 slug；应用中也放行。
    c.execute(
        "UPDATE knowledge_entries SET slug = slug WHERE id = 'K1'",
        [],
    )
    .unwrap();
    c.execute("INSERT INTO sync_applying VALUES (1)", [])
        .unwrap();
    c.execute(
        "UPDATE knowledge_entries SET slug = 'remote' WHERE id = 'K1'",
        [],
    )
    .unwrap();
}

#[test]
fn identity_expressions_match_jcs_for_awkward_strings() {
    // §10.0：json_quote 对引号、反斜杠、控制字符、U+2028、中文与代理对的输出与 JCS 相同。
    let c = Connection::open_in_memory().unwrap();
    let cases = [
        ("a\"b", "\"a\\\"b\""),
        ("a\\b", "\"a\\\\b\""),
        ("\n\t", "\"\\n\\t\""),
        ("\u{2028}", "\"\u{2028}\""),
        ("中😀", "\"中😀\""),
    ];
    for (input, want) in cases {
        let got: String = c
            .query_row("SELECT json_quote(?1)", [input], |r| r.get(0))
            .unwrap();
        assert_eq!(got, want);
    }
    let arr: String = c
        .query_row("SELECT json_array('a', 'b\"', 'BLOCKS')", [], |r| r.get(0))
        .unwrap();
    assert_eq!(arr, "[\"a\",\"b\\\"\",\"BLOCKS\"]");
}

// ---------- 连接钩子（§3.4） ----------

fn is_commit_hook_veto(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation)
}

#[test]
fn a_marked_but_unflushed_transaction_cannot_commit() {
    let mut c = world("veto");
    c.execute("INSERT INTO sync_scope VALUES ('P1', 'base')", [])
        .unwrap();
    let tx = c.transaction().unwrap();
    tx.execute("UPDATE work_items SET title = 'lost' WHERE id = 'W1'", [])
        .unwrap();
    assert!(sync_hooks::of(&tx).unwrap().is_dirty());
    let err = tx.commit().unwrap_err();
    assert!(is_commit_hook_veto(&err), "{err:?}");
    let title: String = c
        .query_row("SELECT title FROM work_items WHERE id = 'W1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(title, "t", "the vetoed transaction rolled back");
    assert!(dirty(&c).is_empty());
    // 否决之后标志已清：下一笔无同步变化的事务照常提交。
    c.execute(
        "UPDATE work_items SET version = version + 1 WHERE id = 'W1'",
        [],
    )
    .unwrap();
}

#[test]
fn marking_then_rolling_back_does_not_block_the_next_commit() {
    let mut c = world("rollback");
    c.execute("INSERT INTO sync_scope VALUES ('P1', 'base')", [])
        .unwrap();
    {
        let tx = c.transaction().unwrap();
        tx.execute("UPDATE work_items SET title = 'x' WHERE id = 'W1'", [])
            .unwrap();
        let hooks = sync_hooks::of(&tx).unwrap();
        hooks.with_tx_state(|n: &mut u32| *n += 1);
        assert!(hooks.has_tx_state());
        tx.rollback().unwrap();
        assert!(!hooks.is_dirty());
        assert!(
            !hooks.has_tx_state(),
            "rollback clears the transaction state"
        );
    }
    let tx = c.transaction().unwrap();
    tx.execute("UPDATE work_items SET version = 9 WHERE id = 'W1'", [])
        .unwrap();
    tx.commit().unwrap();
}

#[test]
fn a_flushed_transaction_commits_and_its_state_is_cleared() {
    let mut c = world("flushed");
    c.execute("INSERT INTO sync_scope VALUES ('P1', 'base')", [])
        .unwrap();
    let hooks = {
        let tx = c.transaction().unwrap();
        tx.execute("UPDATE work_items SET title = 'kept' WHERE id = 'W1'", [])
            .unwrap();
        // WI-03 的 flush 会做的两件事：清空 sync_dirty，清掉标志。
        tx.execute("DELETE FROM sync_dirty", []).unwrap();
        let hooks = sync_hooks::of(&tx).unwrap();
        hooks.flushed();
        hooks.with_tx_state(|s: &mut String| s.push('x'));
        tx.commit().unwrap();
        hooks
    };
    assert!(!hooks.has_tx_state(), "commit clears the transaction state");
    let title: String = c
        .query_row("SELECT title FROM work_items WHERE id = 'W1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(title, "kept");
}

#[test]
fn read_only_connections_have_no_hooks_and_each_writer_has_its_own() {
    let d = dir("hooks-own");
    let a = open(&d.join("atm.sqlite")).unwrap();
    let b = open(&d.join("atm.sqlite")).unwrap();
    let ha = sync_hooks::of(&a).unwrap();
    let hb = sync_hooks::of(&b).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&ha, &hb));
    let r = Connection::open_with_flags(
        d.join("atm.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert!(sync_hooks::of(&r).is_none());
}

// ---------- 从 v1 升级：PRE_MIGRATION、不改已有值；拒绝降级 ----------

/// 只应用第一条迁移的库（当前发布的 schema v1），带一个项目的数据。
fn v1_database(d: &Path) -> PathBuf {
    let path = d.join("data").join("atm.sqlite");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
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
        params![v1.version, v1.name, v1.sha256(), T],
    )
    .unwrap();
    c.execute(
        "INSERT INTO app_meta (singleton, schema_version, data_root_id, generation, instance_epoch, created_at, updated_at)
         VALUES (1, 1, 'ROOT', 'G', 'EP', ?1, ?1)",
        [T],
    )
    .unwrap();
    seed(&c, "P1", "AAA", 1);
    c.execute(
        "INSERT INTO review_requests (project_id, id, local_no, review_work_item_id, parent_work_item_id, parent_checklist_id,
           parent_checklist_version, expected_candidate_hashes_json, created_by_agent_id, created_by_session_id, created_at, op_id)
         VALUES ('P1', 'RQ1', 1, 'W2', 'W1', 'CK1', 3, '[]', 'claude', 'S1', ?1, 'op')",
        [T],
    )
    .unwrap();
    path
}

const DUMPED: &[&str] = &[
    "projects",
    "objectives",
    "work_items",
    "work_item_relations",
    "checklist_items",
    "records",
    "agents",
    "agent_sessions",
    "review_requests",
    "app_meta",
];

/// v1 已有列的全部值（按 v1 的列，新列不算）。
fn dump(c: &Connection, v1_columns: &BTreeMap<&str, Vec<String>>) -> Vec<String> {
    let mut out = Vec::new();
    for t in DUMPED {
        let cols = v1_columns[t].join(", ");
        let mut st = c
            .prepare(&format!(
                "SELECT json_array({cols}) FROM {t} ORDER BY rowid"
            ))
            .unwrap();
        let rows = st.query_map([], |r| r.get::<_, String>(0)).unwrap();
        for row in rows {
            out.push(format!("{t}:{}", row.unwrap()));
        }
    }
    out
}

#[test]
fn upgrading_from_v1_backs_up_first_and_changes_no_existing_value() {
    let d = dir("upgrade");
    let path = v1_database(&d);
    let (v1_columns, before) = {
        let c = Connection::open(&path).unwrap();
        let cols: BTreeMap<&str, Vec<String>> =
            DUMPED.iter().map(|t| (*t, table_columns(&c, t))).collect();
        let before = dump(&c, &cols);
        (cols, before)
    };
    let backups = d.join("backups");
    let info = atm_store::backup_before_migration(&path, &backups, T)
        .unwrap()
        .expect("a v1 database is backed up before migrating");
    assert_eq!(info.kind, "PRE_MIGRATION");
    // 备份是 v1 的库：只有第一条迁移。
    let snap = Connection::open(backups.join(&info.id).join("atm.sqlite")).unwrap();
    let versions: Vec<i64> = snap
        .prepare("SELECT version FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(versions, [1]);
    assert_eq!(dump(&snap, &v1_columns), before);
    drop(snap);

    let store = atm_store::Store::open(&path, atm_store::Config::default()).unwrap();
    let (after, registered, new_cols) = store
        .read(|tx| {
            let registered: (String, i64) = tx.query_row(
                "SELECT kind, schema_version FROM backups WHERE id = ?1",
                [&info.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let new_cols: (Option<i64>, Option<i64>, Option<i64>, Option<String>) = tx.query_row(
                "SELECT (SELECT home_site FROM projects), (SELECT assigned_site FROM work_items WHERE id = 'W1'),
                        (SELECT origin_site FROM agent_sessions), (SELECT parent_checklist_digest FROM review_requests)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            Ok::<_, rusqlite::Error>((dump(tx, &v1_columns), registered, new_cols))
        })
        .unwrap();
    assert_eq!(after, before, "the migration changes no existing value");
    assert_eq!(registered, ("PRE_MIGRATION".to_string(), 1));
    assert_eq!(new_cols, (None, None, None, None));
    drop(store);
    // 已经是最新：不再备份。
    assert!(
        atm_store::backup_before_migration(&path, &backups, T)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_new_or_missing_database_needs_no_pre_migration_backup() {
    let d = dir("fresh");
    let path = d.join("atm.sqlite");
    assert!(
        atm_store::backup_before_migration(&path, &d.join("backups"), T)
            .unwrap()
            .is_none()
    );
    assert!(!path.exists(), "nothing is created");
    drop(open(&path).unwrap());
    assert!(
        atm_store::backup_before_migration(&path, &d.join("backups"), T)
            .unwrap()
            .is_none()
    );
    assert!(!d.join("backups").exists());
}

#[test]
fn a_database_from_a_newer_build_is_refused_untouched() {
    let d = dir("downgrade");
    let path = d.join("atm.sqlite");
    drop(open(&path).unwrap());
    {
        let c = Connection::open(&path).unwrap();
        c.execute(
            "INSERT INTO schema_migrations VALUES (?1, 'from_the_future', 'x', ?2)",
            params![MIGRATIONS.len() as i64 + 1, T],
        )
        .unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    let refused = |r: Result<(), StoreError>| match r {
        Err(StoreError::MigrationMismatch(m)) => assert!(m.contains("this build does not"), "{m}"),
        other => panic!("expected a refusal, got {other:?}"),
    };
    refused(atm_store::backup_before_migration(&path, &d.join("backups"), T).map(|_| ()));
    refused(atm_store::Store::open(&path, atm_store::Config::default()).map(|_| ()));
    refused(open(&path).map(|_| ()));
    assert!(!d.join("backups").exists());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "the database is not touched"
    );
}

/// 规格 §4 的逐列清单，**独立抄写、冻结**在这里（不从 `UNITS` 推出）：清单或生成器改了而规格没改时这里变红
/// （评审第 1 轮 P2-02）。`pu` 是「全部列（`project_id` 除外）」，按表结构核对；`kb` 的镜像另行组成，不在这里。
const SPEC_SECTION_4: &[(&str, &str, &[&str])] = &[
    ("prj", "projects", &["name", "description"]),
    (
        "obj",
        "objectives",
        &[
            "local_no",
            "title",
            "description",
            "definition_of_done_json",
            "status",
            "weight",
            "created_at",
        ],
    ),
    (
        "ms",
        "milestones",
        &[
            "local_no",
            "objective_id",
            "title",
            "description",
            "planned_start_date",
            "target_date",
            "status",
            "weight",
            "sort_key",
            "created_at",
        ],
    ),
    (
        "wic",
        "work_items",
        &[
            "local_no",
            "parent_id",
            "objective_id",
            "milestone_id",
            "type",
            "title",
            "description",
            "acceptance_json",
            "priority",
            "sort_key",
            "target_date",
            "weight",
            "verification_required",
            "created_by_agent_id",
            "created_by_session_id",
            "created_at",
        ],
    ),
    (
        "wis",
        "work_items",
        &[
            "status",
            "phase",
            "waiting_on",
            "started_at",
            "completed_at",
            "assignee_agent_id",
            "claimed_by_session_id",
            "claim_lease_until",
            "reported_progress",
            "blocked_reason",
            "waiting_for",
            "cancel_reason",
            "duplicate_of_id",
            "superseded_by_id",
            "assigned_site",
        ],
    ),
    (
        "wia",
        "work_items",
        &[
            "ever_claimed_at",
            "last_started_at",
            "last_session_closed_at",
            "last_evidence_at",
        ],
    ),
    (
        "ck",
        "checklist_items",
        &[
            "work_item_id",
            "title",
            "kind",
            "status",
            "weight",
            "evidence_required",
            "evidence_json",
            "created_at",
        ],
    ),
    ("rel", "work_item_relations", &["created_at"]),
    (
        "blk",
        "blockers",
        &[
            "local_no",
            "work_item_id",
            "severity",
            "title",
            "detail",
            "waiting_for",
            "status",
            "actor",
            "created_at",
            "resolved_at",
        ],
    ),
    (
        "rr",
        "review_requests",
        &[
            "review_work_item_id",
            "parent_work_item_id",
            "parent_checklist_id",
            "parent_checklist_digest",
            "expected_candidate_hashes_json",
            "created_by_agent_id",
            "created_by_session_id",
            "created_at",
            "op_id",
        ],
    ),
    ("rrn", "review_requests", &["local_no"]),
    (
        "rs",
        "review_submissions",
        &[
            "request_id",
            "verdict",
            "reviewed_hashes_json",
            "evidence_json",
            "record_id",
            "reviewer_agent_id",
            "reviewer_session_id",
            "created_at",
            "op_id",
        ],
    ),
    ("rsn", "review_submissions", &["local_no"]),
    (
        "rec",
        "records",
        &[
            "local_no",
            "kind",
            "title",
            "summary",
            "detail",
            "importance",
            "status",
            "supersedes_id",
            "scope",
            "work_item_id",
            "actor",
            "created_at",
            "source_type",
            "source_actor_id",
            "source_session_id",
            "source_ref",
            "topic",
            "subject_key",
            "op_id",
        ],
    ),
    (
        "agt",
        "agents",
        &[
            "display_name",
            "client_kind",
            "capabilities_json",
            "created_at",
        ],
    ),
    (
        "ses",
        "agent_sessions",
        &["agent_id", "role", "origin_site", "started_at", "closed_at"],
    ),
    (
        "sesx",
        "agent_sessions",
        &[
            "parent_session_id",
            "thread_id",
            "cwd",
            "git_branch",
            "work_state",
            "current_work_item_id",
            "predecessor_session_id",
            "retirement_reason",
            "close_reason",
        ],
    ),
    (
        "ho",
        "handoffs",
        &[
            "work_item_id",
            "from_session_id",
            "to_agent_id",
            "to_session_id",
            "summary",
            "next_action",
            "created_at",
            "acknowledged_at",
            "ack_by_session",
        ],
    ),
    (
        "pup",
        "project_updates",
        &[
            "health",
            "summary",
            "completed_json",
            "risks_json",
            "next_json",
            "status",
            "actor",
            "published_at",
            "created_at",
            "op_id",
            "evidence_json",
            "session_id",
        ],
    ),
];

#[test]
fn the_unit_list_matches_the_frozen_spec_column_list() {
    let d = dir("spec-columns");
    let c = open(&d.join("atm.sqlite")).unwrap();
    let set = |cols: &[&str]| cols.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    for (code, table, columns) in SPEC_SECTION_4 {
        let u = UNITS
            .iter()
            .find(|u| u.code == *code)
            .unwrap_or_else(|| panic!("§4 的 {code} 没有单元"));
        assert_eq!(u.table, *table, "{code}");
        assert_eq!(
            set(u.columns),
            set(columns),
            "{code} 的复制列与规格 §4 不同"
        );
    }
    let pu = UNITS.iter().find(|u| u.code == "pu").unwrap();
    let mut all: BTreeSet<String> = table_columns(&c, "progress_updates").into_iter().collect();
    all.remove("project_id");
    assert_eq!(set(pu.columns), all, "pu 是全部列（project_id 除外）");
    // 清单里不多出规格没有的单元（kb 的镜像另行组成，$ev 是事件流，规格 §2.4）。
    for u in UNITS {
        assert!(
            SPEC_SECTION_4.iter().any(|(c, _, _)| *c == u.code)
                || ["pu", "kb", "$ev"].contains(&u.code),
            "规格 §4 没有单元 {}",
            u.code
        );
    }
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(rust_files(&p));
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
    out
}
