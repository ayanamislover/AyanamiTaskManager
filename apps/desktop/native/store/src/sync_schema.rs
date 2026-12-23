//! 机器空间同步的单元清单与捕获触发器生成器（ADR-019，规格 `docs/multi-device-sync.md` §3.3、§4；WI-02）。
//!
//! [`UNITS`] 是规格 §4 逐列清单里「有业务表」的那些单元，外加 §3.3 的事件 `$ev`；`ack`、`ali` 没有业务表，
//! 不挂触发器。迁移 `NNNN_multi_device_sync.sql` 里的触发器由 [`triggers_sql`] 生成，**禁止手写**：
//! `tests/sync_schema.rs` 逐字节比对迁移里 `-- BEGIN GENERATED` 与 `-- END GENERATED` 之间的文本，
//! 并在打开的库上逐个核对触发器监听的列与这里的复制列一致（规格 §3.3 守卫②的 schema 侧）。
//! 需要重新生成时跑 `cargo run -p atm-store --example gen_sync_triggers`；已发布的迁移文本不能改，
//! 清单以后有变化要另写一个新迁移。
//!
//! 触发器只在 `sync_scope` 有对应行、且 `sync_applying` 为空时往 `sync_dirty` 插一行。从未开启同步的库里
//! `sync_scope` 永远为空，所以触发器什么都不写，现有行为不变。

/// 合并方式（§4「合并」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merge {
    /// 取 rev 较大的整个镜像。
    L,
    /// 每列取最大（`wia`）。
    M,
    /// 只增集合，按身份去重。
    A,
    /// 不是 §4 的单元：本事务插入的事件（§6.1.3）。
    Event,
}

/// 一个单元在一张业务表上的捕获规则（规格 §3.3 的表加 §4 的复制列）。
#[derive(Clone, Copy, Debug)]
pub struct Unit {
    /// §4 的短代码，写进 `sync_dirty.unit_type`。
    pub code: &'static str,
    pub table: &'static str,
    pub merge: Merge,
    /// §4 的复制列（WI-03 的 flush 按它组镜像）。`kb` 的镜像由头表与头修订另行组成，这里为空。
    pub columns: &'static [&'static str],
    /// `AFTER UPDATE OF` 监听的列；空 = 只有 `AFTER INSERT`。
    pub watch: &'static [&'static str],
    /// 是否另生成 `AFTER DELETE`（只有 `rel`，§4「唯一会被硬删的表」）。
    pub delete: bool,
    /// 项目表达式，`{r}` 换成 `NEW` / `OLD`。
    pub project: &'static str,
    /// 身份表达式，同上。
    pub identity: &'static str,
    /// 范围表达式，同上。
    pub scope: &'static str,
}

const ID: &str = "json_quote({r}.id)";
const PROJECT: &str = "{r}.project_id";
const BASE: &str = "'base'";
const SESSIONS: &str = "'sessions'";

const fn unit(
    code: &'static str,
    table: &'static str,
    merge: Merge,
    columns: &'static [&'static str],
    watch: &'static [&'static str],
    scope: &'static str,
) -> Unit {
    Unit {
        code,
        table,
        merge,
        columns,
        watch,
        delete: false,
        project: PROJECT,
        identity: ID,
        scope,
    }
}

const OBJ: &[&str] = &[
    "local_no",
    "title",
    "description",
    "definition_of_done_json",
    "status",
    "weight",
    "created_at",
];
const MS: &[&str] = &[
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
];
const WIC: &[&str] = &[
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
];
const WIS: &[&str] = &[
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
];
const WIA: &[&str] = &[
    "ever_claimed_at",
    "last_started_at",
    "last_session_closed_at",
    "last_evidence_at",
];
const CK: &[&str] = &[
    "work_item_id",
    "title",
    "kind",
    "status",
    "weight",
    "evidence_required",
    "evidence_json",
    "created_at",
];
const BLK: &[&str] = &[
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
];
/// `pu`：全部列（`project_id` 除外）。
const PU: &[&str] = &[
    "id",
    "work_item_id",
    "percent",
    "progress_bucket",
    "summary",
    "summary_hash",
    "completed_json",
    "next_json",
    "blocker_text",
    "actor",
    "session_id",
    "created_at",
    "evidence_json",
    "op_id",
];
const RR: &[&str] = &[
    "review_work_item_id",
    "parent_work_item_id",
    "parent_checklist_id",
    "parent_checklist_digest",
    "expected_candidate_hashes_json",
    "created_by_agent_id",
    "created_by_session_id",
    "created_at",
    "op_id",
];
const RS: &[&str] = &[
    "request_id",
    "verdict",
    "reviewed_hashes_json",
    "evidence_json",
    "record_id",
    "reviewer_agent_id",
    "reviewer_session_id",
    "created_at",
    "op_id",
];
const LOCAL_NO: &[&str] = &["local_no"];
const REC: &[&str] = &[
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
];
const AGT: &[&str] = &[
    "display_name",
    "client_kind",
    "capabilities_json",
    "created_at",
];
const SES: &[&str] = &["agent_id", "role", "origin_site", "started_at", "closed_at"];
const SESX: &[&str] = &[
    "parent_session_id",
    "thread_id",
    "cwd",
    "git_branch",
    "work_state",
    "current_work_item_id",
    "predecessor_session_id",
    "retirement_reason",
    "close_reason",
];
const HO: &[&str] = &[
    "work_item_id",
    "from_session_id",
    "to_agent_id",
    "to_session_id",
    "summary",
    "next_action",
    "created_at",
    "acknowledged_at",
    "ack_by_session",
];
const PUP: &[&str] = &[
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
];

/// 规格 §3.3 的表，按 §4 的顺序。
pub const UNITS: &[Unit] = &[
    Unit {
        project: "{r}.id",
        ..unit(
            "prj",
            "projects",
            Merge::L,
            &["name", "description"],
            &["name", "description"],
            BASE,
        )
    },
    unit("obj", "objectives", Merge::L, OBJ, OBJ, BASE),
    unit("ms", "milestones", Merge::L, MS, MS, BASE),
    unit("wic", "work_items", Merge::L, WIC, WIC, BASE),
    unit("wis", "work_items", Merge::L, WIS, WIS, BASE),
    unit("wia", "work_items", Merge::M, WIA, WIA, BASE),
    unit("ck", "checklist_items", Merge::L, CK, CK, BASE),
    Unit {
        identity: "json_array({r}.source_id, {r}.target_id, {r}.relation_type)",
        delete: true,
        ..unit(
            "rel",
            "work_item_relations",
            Merge::L,
            &["created_at"],
            &["created_at"],
            BASE,
        )
    },
    unit("blk", "blockers", Merge::L, BLK, BLK, BASE),
    unit("pu", "progress_updates", Merge::A, PU, &[], BASE),
    unit("rr", "review_requests", Merge::A, RR, &[], BASE),
    unit("rrn", "review_requests", Merge::L, LOCAL_NO, LOCAL_NO, BASE),
    unit("rs", "review_submissions", Merge::A, RS, &[], BASE),
    unit(
        "rsn",
        "review_submissions",
        Merge::L,
        LOCAL_NO,
        LOCAL_NO,
        BASE,
    ),
    unit(
        "rec",
        "records",
        Merge::L,
        REC,
        REC,
        "CASE WHEN {r}.scope = 'REVIEW_AUDIT' THEN 'base' ELSE 'records' END",
    ),
    unit("agt", "agents", Merge::L, AGT, AGT, BASE),
    unit("ses", "agent_sessions", Merge::L, SES, SES, BASE),
    unit("sesx", "agent_sessions", Merge::L, SESX, SESX, SESSIONS),
    unit("ho", "handoffs", Merge::L, HO, HO, SESSIONS),
    unit("pup", "project_updates", Merge::L, PUP, PUP, SESSIONS),
    Unit {
        project: "''",
        identity: "json_quote({r}.slug)",
        ..unit(
            "kb",
            "knowledge_entries",
            Merge::L,
            &[],
            &["head_revision", "archived"],
            "'kb'",
        )
    },
    unit("$ev", "events", Merge::Event, &[], &[], BASE),
];

/// 可编号单元与它的计数器名（§2.10、§6.7）。`rr`、`rs` 的编号由 `rrn`、`rsn` 单元承载。
pub const NUMBERED: &[(&str, &str)] = &[
    ("obj", "objective"),
    ("ms", "milestone"),
    ("wic", "work_item"),
    ("blk", "blocker"),
    ("rec", "record"),
    ("rrn", "review_request"),
    ("rsn", "review_submission"),
];

/// 触发器名里的单元部分（`$ev` 不能进标识符）。
fn ident(code: &str) -> &str {
    code.strip_prefix('$').unwrap_or(code)
}

fn on(template: &str, row: &str) -> String {
    template.replace("{r}", row)
}

/// 公共条件：不在应用中，且该项目的该范围正在捕获（§3.3）。
fn common(u: &Unit, row: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM sync_applying)\n  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = {} AND s.scope = {})",
        on(u.project, row),
        on(u.scope, row)
    )
}

fn body(u: &Unit, row: &str) -> String {
    format!(
        "BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES ({}, '{}', {}); END;",
        on(u.project, row),
        u.code,
        on(u.identity, row)
    )
}

/// 一个单元的全部触发器（INSERT，有监听列时 UPDATE，`delete` 时 DELETE）。
fn unit_triggers(u: &Unit, out: &mut String) {
    let name = ident(u.code);
    out.push_str(&format!(
        "CREATE TRIGGER sync_{name}_ai AFTER INSERT ON {}\nWHEN {}\n{}\n",
        u.table,
        common(u, "NEW"),
        body(u, "NEW")
    ));
    if !u.watch.is_empty() {
        let changed: Vec<String> = u
            .watch
            .iter()
            .map(|c| format!("OLD.{c} IS NOT NEW.{c}"))
            .collect();
        out.push_str(&format!(
            "CREATE TRIGGER sync_{name}_au AFTER UPDATE OF {} ON {}\nWHEN ({})\n  AND {}\n{}\n",
            u.watch.join(", "),
            u.table,
            changed.join(" OR "),
            common(u, "NEW"),
            body(u, "NEW")
        ));
    }
    if u.delete {
        out.push_str(&format!(
            "CREATE TRIGGER sync_{name}_ad AFTER DELETE ON {}\nWHEN {}\n{}\n",
            u.table,
            common(u, "OLD"),
            body(u, "OLD")
        ));
    }
}

/// 知识库同步打开时拒绝改 slug（§3.3「slug 守卫」）。服务层先检查并给友好的 `fix`，这是最后一道。
const SLUG_GUARD: &str = "CREATE TRIGGER sync_kb_slug_bu BEFORE UPDATE OF slug ON knowledge_entries
WHEN OLD.slug IS NOT NEW.slug
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = '' AND s.scope = 'kb')
BEGIN SELECT RAISE(ABORT, 'SLUG_SYNCED'); END;
";

/// slug 守卫抛出的消息，服务层据此翻译成 `VALIDATION_ERROR`（`reason: "SLUG_SYNCED"`）。
pub const SLUG_SYNCED: &str = "SLUG_SYNCED";

/// 远端会话守卫（多台电脑同步评审 min-r3 R3-1、R3-3）抛出的消息。服务层在通用的错误转换里
/// （`atm_service::write::internal`）把它翻译成 `SESSION_NOT_FOUND`（`details.reason = REMOTE_SESSION`）。
pub const REMOTE_SESSION: &str = "SYNC_REMOTE_SESSION";

/// 远端会话守卫所在迁移的名字（`NNNN_remote_session_guard.sql`）。
pub const REMOTE_SESSION_MIGRATION_NAME: &str = "remote_session_guard";

/// 远端会话守卫：别的电脑同步过来的会话（`origin_site` 非空）在还在同步的项目里是只读的，只有应用器（持有
/// `sync_applying`）能改、能删；其他任何 UPDATE、DELETE 中止，整笔写入回滚。各入口另有 `origin_site IS NULL`
/// 的判断作为第一道防线，这是结构性的最后一道：新入口忘了判断也写不进去。
///
/// 只在项目还有同步范围时生效：退出同步（范围删掉、项目 LEFT）或只留在本机（DETACHED）之后，这些行不再出站，
/// 整项目的本机管理操作（永久删除、按范围恢复，二者都拒绝还在同步的项目）照常能删、能改它们。
/// 迁移文本由 `tests/sync_schema.rs` 核对与这里逐字一致。
pub const REMOTE_SESSION_GUARD: &str =
    "CREATE TRIGGER sync_remote_session_bu BEFORE UPDATE ON agent_sessions
WHEN OLD.origin_site IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = OLD.project_id)
BEGIN SELECT RAISE(ABORT, 'SYNC_REMOTE_SESSION'); END;
CREATE TRIGGER sync_remote_session_bd BEFORE DELETE ON agent_sessions
WHEN OLD.origin_site IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM sync_applying)
  AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = OLD.project_id)
BEGIN SELECT RAISE(ABORT, 'SYNC_REMOTE_SESSION'); END;
";

/// 迁移里生成段的起止标记。
pub const GENERATED_BEGIN: &str =
    "-- BEGIN GENERATED: sync capture triggers (atm_store::sync_schema; do not edit by hand)\n";
pub const GENERATED_END: &str = "-- END GENERATED\n";

/// 外部修改的证据（WI-03 评审 R7-P1-03）覆盖的表：库里除同步机制自身的表（`sync_*`）与全文索引（FTS 虚表与它的
/// 影子表，虚表上不能建触发器；它们由下面的表派生）以外的**每一张**表。只要有任何范围在捕获，这些表的任何
/// 插入、任何列的更新、任何删除，都往 `sync_touch` 留一行（表里已有一行就不再加）。本连接留下的那一行由
/// flush 收回（[`crate::sync`]）；别的连接——外部工具、手工 SQL——留下的留在表里，出站整体暂停
/// （`sync::paused`）。
///
/// 为什么按表而不是按复制列：ATM 发出的内容（发件表的镜像与事件、手机快照、回执）会读很多不复制的列和表
/// （进度正文、编号计数、派单状态、幂等回执里存的结果、Quick……），逐列证明覆盖做不完。整表覆盖时，任何读取
/// 读到的值要么来自这里的表（改了就有证据），要么来自同步机制自身（外部改同步元数据不在支持范围）。
/// `tests/sync_schema.rs` 守着：库里每张表要么在这里，要么是 `sync_*` 或全文索引。
pub const WATCHED: &[&str] = &[
    "app_meta",
    "scope_generations",
    "restore_guard",
    "projects",
    "project_paths",
    "quick_tasks",
    "quick_task_updates",
    "saved_views",
    "settings",
    "import_history",
    "project_restore_requests",
    "global_feed",
    "knowledge_meta",
    "knowledge_entries",
    "knowledge_revisions",
    "counters",
    "objectives",
    "milestones",
    "work_items",
    "work_item_relations",
    "checklist_items",
    "progress_updates",
    "project_updates",
    "blockers",
    "records",
    "artifacts",
    "agents",
    "agent_sessions",
    "handoffs",
    "events",
    "review_requests",
    "review_submissions",
    "engineering_project_metrics",
    "engineering_work_item_metrics",
    "idempotency_receipts",
    "search_docs",
    "dispatch_config",
    "dispatch_meta",
    "dispatch_runs",
    "dispatch_requests",
    "backups",
    "legacy_backups",
];

/// 建同步表的迁移之后才加的表，同样整表覆盖：证据触发器随建表的那次迁移一起建（已发布的迁移文本不能改）。
pub const WATCHED_LATER: &[&str] = &["work_item_shelf", "work_item_replies"];

/// [`WATCHED_LATER`] 里一张表的证据触发器；`tests/sync_schema.rs` 核对它们逐字出现在建表的迁移里。
pub fn later_triggers_sql(table: &str) -> String {
    let mut out = String::new();
    touch_triggers(table, &mut out);
    out
}

/// 本机专用、不进外部修改证据的表（密钥库 `vault_*`）：永远不进同步捕获（不是复制单元，没有证据触发器），也不会被
/// 读进项目的同步或手机出站。逐表列出，不按前缀放行：`tests/sync_schema.rs` 守着它们不在 [`WATCHED`] 与 [`UNITS`]
/// 里，出站读取路径（`sync/src`、`store/src/sync`、`service/src/ui`、`service/src/read`）里不出现 `vault_` 与这里的
/// 表名——唯一的例外是密钥库上云的桥 `sync/src/desk_vault.rs`（ATM-D-797）：它只经密钥库服务拿 VK 密文，同样不出现
/// 这里的表名。
pub const LOCAL_ONLY: &[&str] = crate::vault_schema::VAULT_TABLES;

/// 一张表的证据触发器（插入、任何列的更新、删除）。
fn touch_triggers(table: &str, out: &mut String) {
    for (suffix, event) in [("ai", "INSERT"), ("au", "UPDATE"), ("ad", "DELETE")] {
        out.push_str(&format!(
            "CREATE TRIGGER sync_touch_{table}_{suffix} AFTER {event} ON {table}
WHEN EXISTS (SELECT 1 FROM sync_scope) AND NOT EXISTS (SELECT 1 FROM sync_touch)
BEGIN INSERT INTO sync_touch (tbl) VALUES ('{table}'); END;
"
        ));
    }
}

/// 全部捕获触发器、外部修改的证据触发器与 slug 守卫的 SQL（不含起止标记）。
pub fn triggers_sql() -> String {
    let mut out = String::new();
    for u in UNITS {
        unit_triggers(u, &mut out);
    }
    for t in WATCHED {
        touch_triggers(t, &mut out);
    }
    out.push_str(SLUG_GUARD);
    out
}

/// 迁移文本里生成段的内容（不含标记）；没有完整的一对标记时为 `None`。
pub fn generated_section(migration: &str) -> Option<&str> {
    let start = migration.find(GENERATED_BEGIN)? + GENERATED_BEGIN.len();
    let len = migration[start..].find(GENERATED_END)?;
    Some(&migration[start..start + len])
}

/// 内置的多机同步迁移文本。
pub fn migration_sql() -> &'static str {
    crate::MIGRATIONS
        .iter()
        .find(|m| m.name == MIGRATION_NAME)
        .map_or("", |m| m.sql)
}

/// 多机同步新表里带 `project_id` 列的那些（§3.1）：都是本机在机器空间里的同步状态，不是项目的工作数据。
/// - 按范围恢复：不碰（N7：已同步的范围拒绝按范围恢复，WI-09；从未同步的项目这些表里没有它的行）。
/// - 项目包：不进包（同步状态只属于这台机器与当前空间）。
/// - 永久删除项目：随项目一起删（同步中的项目先要通过 WI-09 的 purge 检查）。
pub const SYNC_PROJECT_TABLES: &[&str] = &[
    "sync_projects",
    "sync_scope",
    "sync_dirty",
    "sync_known",
    "sync_outbox",
    "sync_inbox",
    "sync_streams",
    "sync_applied_extra",
    "sync_heads",
    "sync_acts",
    "sync_rows",
    "sync_versions",
    "sync_conflicts",
    "sync_conflict_acks",
    "sync_aliases",
    "sync_reconcile",
    "sync_quarantine",
    "sync_scope_baseline",
    "sync_history_events",
    "sync_excluded_events",
    "sync_claims",
    "sync_rekey_snapshot",
];

/// 多机同步迁移的名字（文件名 `NNNN_multi_device_sync.sql` 的后缀，§3）。
pub const MIGRATION_NAME: &str = "multi_device_sync";
