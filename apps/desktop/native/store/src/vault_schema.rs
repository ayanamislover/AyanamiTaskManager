//! 加密密钥库阶段 A 的表（ADR-020 §2.2，规格 docs/secrets-vault.md §3.1、§3.3）。
//!
//! 这些表只由密钥库服务（`atm-service` 的 `vault` 模块）读写。外流路径的规则（§3.3）：
//! - 事件、全局流、搜索：密钥库服务不调用 `events.rs`、`search.rs` 的写入函数（服务层的静态守卫）；
//! - 项目包：不进包（包库由迁移新建，所以有空的 `vault_*` 表、零行；`tests/vault_outflow.rs`）；
//! - 按范围恢复：不碰（[`crate::restore::PROJECT_TABLES`] 与知识恢复的表清单里没有 `vault_`）；
//! - ADR-019 账本捕获：不捕获（[`crate::sync_schema::UNITS`] 里没有 `vault_`）；
//! - 项目永久删除：见 [`VAULT_PROJECT_TABLES`] 与 `purge.rs`；
//! - 整库备份：随 `VACUUM INTO` 进备份（值是 LK 密文）；`<数据目录>/vault/` 下的 keyring 与运行目录不在备份范围里。

/// 迁移的名字（文件名 `NNNN_vault_local.sql` 的后缀）。
pub const MIGRATION_NAME: &str = "vault_local";

/// 上云最小记账的迁移（`NNNN_vault_sync.sql`，ATM-D-797）：一张 `vault_sync`，不存值、也不存密文。
pub const SYNC_MIGRATION_NAME: &str = "vault_sync";

/// 按项目授权 Agent 取用密钥的迁移（`NNNN_vault_project_access.sql`，ATM-D-805）。
pub const ACCESS_MIGRATION_NAME: &str = "vault_project_access";

/// 密钥分组与按项目限定范围的迁移（`NNNN_vault_groups_scope.sql`，ATM-D-810）。
pub const SCOPE_MIGRATION_NAME: &str = "vault_groups_scope";

/// 按分组授权的迁移（`NNNN_vault_project_groups.sql`，ATM-D-811）。
pub const GROUPS_MIGRATION_NAME: &str = "vault_project_groups";

/// 密钥库的全部表（阶段 A，加上上云的最小记账 `vault_sync`）。
pub const VAULT_TABLES: &[&str] = &[
    "vault_local",
    "vault_items",
    "vault_item_history",
    "vault_grants",
    "vault_requests",
    "vault_runs",
    "vault_audit",
    "vault_sync",
    "vault_project_access",
    "vault_project_items",
    "vault_project_groups",
];

/// 带 `project_id` 列的密钥库表（授权命令、申请、运行、项目授权）：
/// - 按范围恢复：不碰（密钥库不随项目回滚；授权回滚会让用户撤销过的授权复活）；
/// - 项目包：不进包（授权绑定的是这台电脑的程序路径与条目）；
/// - 项目永久删除：有活动运行时拒绝；删授权与申请；目录已清完（`dir_state ∈ {NONE, REMOVED}`）的运行行删除，
///   其余运行行保留到目录删掉（§3.3，`purge.rs`）。
pub const VAULT_PROJECT_TABLES: &[&str] = &[
    "vault_grants",
    "vault_requests",
    "vault_runs",
    "vault_project_access",
    "vault_project_items",
    "vault_project_groups",
];
