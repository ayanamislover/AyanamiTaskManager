//! 机器空间同步的单元清单（ADR-019，规格 `docs/multi-device-sync.md` §3.3、§4；WI-02）。
//!
//! [`UNITS`] 是规格 §4 逐列清单里「有业务表」的那些单元，外加 §3.3 的事件 `$ev`；`ack`、`ali` 没有业务表，
//! 不挂触发器。捕获触发器建在迁移 `NNNN_multi_device_sync.sql` 里，`tests/sync_schema.rs` 在打开的库上逐个核对
//! 它们监听的列与这里的复制列一致（规格 §3.3 守卫②的 schema 侧）。已发布的迁移文本不能改，清单有变化要另写
//! 一个新迁移。
//!
//! 捕获触发器只在 `sync_scope` 有对应行、且 `sync_applying` 为空时往 `sync_dirty` 插一行。从未开启同步的库里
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
    /// `AFTER UPDATE OF` 监听的列；空 = 只有 `AFTER INSERT`。`rel` 的身份就是它的内容，端点原地改掉等于删一条、加一条，
    /// 所以连身份列一起监听，新旧两条都标（迁移 0012）。
    pub watch: &'static [&'static str],
    /// 是否另有 `AFTER DELETE`：行会被硬删，删除作为墓碑发出（`rel`、`shf`）；别的单元没有墓碑。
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
/// `shf`：搁置（迁移 0009、0011）。
const SHF: &[&str] = &["work_item_id", "state", "source", "at", "until"];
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
            &[
                "project_id",
                "source_id",
                "target_id",
                "relation_type",
                "created_at",
            ],
            BASE,
        )
    },
    Unit {
        identity: "json_quote({r}.work_item_id)",
        delete: true,
        ..unit("shf", "work_item_shelf", Merge::L, SHF, SHF, BASE)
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

/// slug 守卫（§3.3，触发器 `sync_kb_slug_bu`：知识库同步打开时拒绝改 slug）抛出的消息，服务层据此翻译成
/// `VALIDATION_ERROR`（`reason: "SLUG_SYNCED"`）。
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
