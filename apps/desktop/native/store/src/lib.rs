//! ATM 3 单库存储层。
//!
//! 一个 SQLite 文件装下全部数据：全局实体、知识库、所有项目（复合键），以及幂等回执。
//! schema 来自 `migrations/`，迁移按版本号顺序执行，每条记下 SHA-256。
//! 已应用的迁移文本以后被改动，打开时直接拒绝，不会在旧库上悄悄套用新定义。

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::path::Path;

pub mod backup;
mod chain;
mod compact;
mod engine;
pub mod events;
#[cfg(all(test, windows))]
mod late_links;
pub mod numbering;
pub mod package;
pub mod paths;
mod pin;
#[cfg(all(test, not(windows)))]
mod posix_tests;
pub mod probe;
pub mod publication;
pub mod purge;
pub mod readonly;
pub mod recover;
pub mod restore;
pub mod search;
#[cfg(all(test, windows))]
mod sweep_budget;
pub mod sync;
pub mod sync_hooks;
pub mod sync_schema;
pub mod vault_schema;
pub use engine::{Config, ReadError, Stats, Store, Ticket, Waited, WriteError, WriteMark};
#[doc(hidden)]
pub use engine::{PassiveHold, hold_next_passive};

/// 内置迁移，按版本号升序。新增迁移只能追加，不能改已发布的文本。
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "schema_v1",
        sql: include_str!("../migrations/0001_schema_v1.sql"),
    },
    // 多台电脑同步（ADR-019，规格 §3；WI-02）。触发器段由 `sync_schema` 生成（`tests/sync_schema.rs` 核对）。
    Migration {
        version: 2,
        name: sync_schema::MIGRATION_NAME,
        sql: include_str!("../migrations/0002_multi_device_sync.sql"),
    },
    // 远端会话只读（多台电脑同步评审 min-r3）。文本与 `sync_schema::REMOTE_SESSION_GUARD` 一致。
    Migration {
        version: 3,
        name: sync_schema::REMOTE_SESSION_MIGRATION_NAME,
        sql: include_str!("../migrations/0003_remote_session_guard.sql"),
    },
    // 加密密钥库阶段 A（ADR-020，规格 docs/secrets-vault.md §3.1；WI-01）。
    Migration {
        version: 4,
        name: vault_schema::MIGRATION_NAME,
        sql: include_str!("../migrations/0004_vault_local.sql"),
    },
    // 密钥库经电脑同步通道上云的最小记账（ATM-D-797；密钥库规格勘误 E-1）。
    Migration {
        version: 5,
        name: vault_schema::SYNC_MIGRATION_NAME,
        sql: include_str!("../migrations/0005_vault_sync.sql"),
    },
    // 哪些项目的 Agent 可以取用密钥库（ATM-D-805；密钥库规格 §13）。
    Migration {
        version: 6,
        name: vault_schema::ACCESS_MIGRATION_NAME,
        sql: include_str!("../migrations/0006_vault_project_access.sql"),
    },
    // 密钥分组与按项目限定可取用的密钥（ATM-D-810；密钥库规格 §13）。
    Migration {
        version: 7,
        name: vault_schema::SCOPE_MIGRATION_NAME,
        sql: include_str!("../migrations/0007_vault_groups_scope.sql"),
    },
    // 按分组授权：之后进组的密钥自动开放给项目（ATM-D-811；密钥库规格 §13）。
    Migration {
        version: 8,
        name: vault_schema::GROUPS_MIGRATION_NAME,
        sql: include_str!("../migrations/0008_vault_project_groups.sql"),
    },
    // 搁置（ATM-T-1336）。
    Migration {
        version: 9,
        name: "work_item_shelf",
        sql: include_str!("../migrations/0009_work_item_shelf.sql"),
    },
    // 用户给 Agent 的回复（ATM-T-1338）。
    Migration {
        version: 10,
        name: "work_item_replies",
        sql: include_str!("../migrations/0010_work_item_replies.sql"),
    },
    // 搁置到某天，到日子自动回来（ATM-T-1348）。
    Migration {
        version: 11,
        name: "work_item_shelf_until",
        sql: include_str!("../migrations/0011_work_item_shelf_until.sql"),
    },
    // 依赖边原地改动也标脏；去掉没人读的 sync_touch。
    Migration {
        version: 12,
        name: "relation_edits",
        sql: include_str!("../migrations/0012_relation_edits.sql"),
    },
    // 搁置随项目同步。
    Migration {
        version: 13,
        name: "shelf_sync",
        sql: include_str!("../migrations/0013_shelf_sync.sql"),
    },
];

/// 整条线这么多天没动过就自动搁置。
pub const AUTO_SHELVE_DAYS: i64 = 30;

#[derive(Clone, Copy, Debug)]
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

impl Migration {
    pub fn sha256(&self) -> String {
        hex(&Sha256::digest(self.sql.as_bytes()))
    }
}

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    /// 库里记录的迁移和内置的对不上：版本相同、内容不同，或者库比程序新。
    MigrationMismatch(String),
    /// 启动写线程等非 SQLite 的系统调用失败。
    Io(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "sqlite: {e}"),
            StoreError::MigrationMismatch(m) => write!(f, "migration mismatch: {m}"),
            StoreError::Io(m) => write!(f, "io: {m}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// 打开（或新建）数据库并迁移到最新。
pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    set_up(&conn)?;
    migrate(&conn)?;
    sync_hooks::install(&conn)?;
    Ok(conn)
}

/// 每条读写连接都要做的：[`set_up`]，再注册同步钩子（规格 §3.4：标脏而未 flush 时否决提交）。
pub fn configure(conn: &Connection) -> Result<()> {
    set_up(conn)?;
    sync_hooks::install(conn)?;
    Ok(())
}

/// 连接参数。foreign_keys 是连接级的，默认关闭，必须显式打开。迁移在这之后、注册同步钩子之前做：迁移给已经在同步的
/// 项目补的标脏留给下一轮收走，不该被钩子否决。
pub(crate) fn set_up(conn: &Connection) -> Result<()> {
    // journal_mode 会返回一行；内存库得到的是 "memory"，文件库必须真的切到 WAL。
    let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    if conn.path().is_some_and(|p| !p.is_empty()) && !mode.eq_ignore_ascii_case("wal") {
        return Err(StoreError::Sqlite(rusqlite::Error::InvalidParameterName(
            format!("journal_mode stayed {mode}"),
        )));
    }
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // macOS 的 fsync 只交给磁盘、不等它落盘；这两项让 SQLite 用 F_FULLFSYNC，断电时才有先后保证。
    #[cfg(target_os = "macos")]
    for pragma in ["checkpoint_fullfsync", "fullfsync"] {
        conn.pragma_update(None, pragma, true)?;
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    harden(conn)?;
    Ok(())
}

/// 关掉 SQLite 的「双引号回退」：默认情况下，找不到的 `"标识符"` 会被悄悄当成字符串字面量，
/// 列名写错时不报错、而是把列名本身写进数据（W1f 转换原型里实际踩到过）。每条连接都要关。
pub fn harden(conn: &Connection) -> rusqlite::Result<()> {
    use rusqlite::config::DbConfig;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DDL, false)?;
    Ok(())
}

/// 把库迁移到内置的最新版本。每条迁移和它的登记在同一个事务里提交。
pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
           version INTEGER PRIMARY KEY, name TEXT NOT NULL,
           sha256 TEXT NOT NULL, applied_at TEXT NOT NULL)",
    )?;
    let applied = check_applied(conn)?;
    for m in MIGRATIONS
        .iter()
        .filter(|m| !applied.iter().any(|(v, _)| *v == m.version))
    {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(m.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, sha256, applied_at) VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
            params![m.version, m.name, m.sha256()],
        )?;
        tx.commit()?;
    }
    Ok(())
}

/// 一份库（整库备份、项目包）的迁移集合与本程序的关系。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemaFit {
    /// 与本程序内置的迁移完全相同。
    Current,
    /// 是内置迁移的真前缀（版本与文本都一致）：旧版本写的，迁移一份副本后就能读。
    Older,
    /// 比本程序新、文本不同或缺了中间某条：拒绝。
    Foreign,
}

/// 按已应用的 `(版本, sha256)`（升序）判断一份库能不能被本程序读（先迁移再用）。
pub fn schema_fit(applied: &[(i64, String)]) -> SchemaFit {
    let builtin: Vec<(i64, String)> = MIGRATIONS.iter().map(|m| (m.version, m.sha256())).collect();
    if applied == builtin.as_slice() {
        SchemaFit::Current
    } else if !applied.is_empty()
        && applied.len() < builtin.len()
        && applied == &builtin[..applied.len()]
    {
        SchemaFit::Older
    } else {
        SchemaFit::Foreign
    }
}

/// 内置迁移里库还没有应用的那些，按版本升序。库比程序新、或已应用的文本被改过时报
/// [`StoreError::MigrationMismatch`]（拒绝降级：旧程序不打开新 schema 的库）。
pub fn pending_migrations(conn: &Connection) -> Result<Vec<&'static Migration>> {
    let applied = check_applied(conn)?;
    Ok(MIGRATIONS
        .iter()
        .filter(|m| !applied.iter().any(|(v, _)| *v == m.version))
        .collect())
}

/// 已有数据的库要套用新迁移时，先做一份 `PRE_MIGRATION` 整库备份（ADR-009；ADR-019 §12「回滚」：降级到
/// 不认识新 schema 的版本时拒绝打开库，从这份备份恢复）。宿主在 [`Store::open`] 之前调用。
///
/// - 库文件不存在、还一条迁移都没应用（新库）、或已经是最新：什么都不做，返回 `None`。
/// - 库比程序新或迁移文本对不上：返回 [`StoreError::MigrationMismatch`]，不写任何东西。
/// - 备份失败：返回错误，调用方不要继续迁移（没有回滚点就不改 schema）。
///
/// 备份在旧 schema 上做（不迁移地打开、备份、关闭），登记行进旧库的 `backups` 表，随后由迁移一起带到新 schema。
pub fn backup_before_migration(
    path: &Path,
    backups_root: &Path,
    at: &str,
) -> Result<Option<backup::BackupInfo>> {
    if !path.exists() {
        return Ok(None);
    }
    let needed = {
        let conn = Connection::open(path)?;
        harden(&conn)?;
        let applied = check_applied(&conn)?;
        !applied.is_empty() && !pending_migrations(&conn)?.is_empty()
    };
    if !needed {
        return Ok(None);
    }
    let store = Store::open_unmigrated(path, Config::default())?;
    let info = backup::create_backup(&store, backups_root, "PRE_MIGRATION", at)
        .map_err(|e| StoreError::Io(format!("PRE_MIGRATION backup: {e}")))?;
    drop(store);
    Ok(Some(info))
}

/// 库里已应用的迁移都是这个构建认得的（版本在、文本一致），返回 (版本, sha256)。不写任何东西：没有
/// `schema_migrations` 就是什么都还没应用；只读打开的连接也能用（安装探测，[`probe`]）。
pub fn check_applied(conn: &Connection) -> Result<Vec<(i64, String)>> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations')",
        [],
        |r| r.get(0),
    )?;
    if !has_table {
        return Ok(Vec::new());
    }
    let applied: Vec<(i64, String)> = {
        let mut st =
            conn.prepare("SELECT version, sha256 FROM schema_migrations ORDER BY version")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    for (version, sha) in &applied {
        match MIGRATIONS.iter().find(|m| m.version == *version) {
            None => {
                return Err(StoreError::MigrationMismatch(format!(
                    "database has migration {version}, this build does not"
                )));
            }
            Some(m) if m.sha256() != *sha => {
                return Err(StoreError::MigrationMismatch(format!(
                    "migration {version} ({}) differs from the applied text",
                    m.name
                )));
            }
            Some(_) => {}
        }
    }
    Ok(applied)
}

/// 当前库的 schema 版本（已应用的最大迁移号）。
pub fn schema_version(conn: &Connection) -> Result<Option<i64>> {
    Ok(conn
        .query_row("SELECT max(version) FROM schema_migrations", [], |r| {
            r.get(0)
        })
        .optional()?
        .flatten())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
