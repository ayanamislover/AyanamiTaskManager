//! Session 生命周期（02 §1.1–§2.9；00 02 C-06、C-07、C-08、C-14、C-17；10 R3、R4′、R11 A1、A3 与 P1-3）。
//!
//! - **begin**：落点取决于服务端状态，走调用索引（A3），不经落点固定的流水线；撞上 TRASHED 项目时登记恢复请求
//!   **并提交**，再报 `PROJECT_DB_UNAVAILABLE`（S-003），所以自己管事务。
//! - **end / 强制关闭**：经写入流水线。end 不建 successor（S-021）。
//! - **超时扫描**：System 的周期作业（C-08），有客户端身份时看进程存活（R11 P1-3）。
//! - **git 上下文**：探测（IO）在服务之外，这里只按 S-022 写入。

use crate::fp::{self, JsValue};
use crate::ops::Target as Branch;
use crate::receipts::{self, CallKey, Candidate, NewReceipt, Rebuilt, ReceiptScope, Verdict};
use crate::work::Target;
use crate::work::core::{NewProgress, Work};
use crate::work::shelf::SHELVED_SQL;
use crate::write::{
    Author, Family, FpInput, Rebind, Service, SessionRef, WriteCtx, WriteRequest, Written, internal,
};
use atm_domain::capability::{self, Capability};
use atm_domain::error::{Committed, DomainError, ErrorCode};
use atm_domain::keys;
use atm_domain::principal::Principal;
use atm_domain::text::{js_trim, utf16_len};
use atm_domain::time::Timestamp;
use atm_store::events::{self as store_events, NewEvent};
use atm_store::{ReadError, WriteError};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Map, Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

pub const BEGIN_OPERATION: &str = "session.recover-or-begin";
pub const END_OPERATION: &str = "session.end";
pub const FORCE_CLOSE_OPERATION: &str = "session.force-close";

fn now() -> Timestamp {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    Timestamp::from_millis(i64::try_from(ms).unwrap_or(i64::MAX))
}

fn db(e: rusqlite::Error) -> DomainError {
    internal(e)
}

// ---------- 入参 ----------

/// 服务之外探测到的 git 上下文（02 §1.2；三值布尔：None = 未知）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitContext {
    pub available: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub repo_root: Option<String>,
    pub worktree_root: Option<String>,
    pub common_dir: Option<String>,
    pub is_linked_worktree: Option<bool>,
    pub detached: Option<bool>,
    pub dirty: Option<bool>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    /// R11 P1-3：默认。只接续客户端已退出、心跳超时、或带待确认交接关闭的同 agent / role / cwd session。
    Auto,
    /// 2.x 的 `resume:true`。
    Yes,
    /// 2.x 的 `resume:false`：总是新建。
    No,
}

impl Resume {
    fn as_str(self) -> &'static str {
        match self {
            Resume::Auto => "auto",
            Resume::Yes => "true",
            Resume::No => "false",
        }
    }
}

/// begin 的项目选择器：显式代码，或由 cwd 识别（路径键、marker、git common dir 都在服务外算好）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectSelector {
    pub code: Option<String>,
    /// realpath 后去掉末尾分隔符、按 Windows 规则大小写折叠的路径键（04 C-L09）。
    pub path_key: Option<String>,
    /// cwd 里 marker 指向的项目 id（04 L-010）。
    pub marker_project_id: Option<String>,
    pub git_common_dir: Option<String>,
    /// realpath 之后的 cwd（begin ④ 建项目时登记成项目目录；唯一键由服务按 `atm_store::paths::path_key` 算）。
    /// 省略时用 cwd 原样。
    pub canonical_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BeginRequest {
    pub selector: ProjectSelector,
    pub cwd: Option<String>,
    pub title: Option<String>,
    /// `auto` / `project` / `quick`。
    pub mode: Option<String>,
    pub agent_id: String,
    pub display_name: Option<String>,
    pub client_kind: Option<String>,
    pub parent_session_id: Option<String>,
    pub thread_id: Option<String>,
    /// `PRIMARY` / `SUBAGENT` / `REVIEWER` / `OBSERVER`，缺省 PRIMARY。
    pub role: Option<String>,
    /// 请求里自报的分支与提交；git 探测可用时以探测值为准。
    pub git_branch: Option<String>,
    pub git_head: Option<String>,
    pub git: Option<GitContext>,
    /// None：调用方没给（按 `auto` 执行；与 2.x 旧回执比较时按 2.x 的缺省值 false 重建，R11 A3）。
    pub resume: Option<Resume>,
    /// R11 A1 优先级 1：显式接回这个 session（outcome `CURRENT`）。与 `predecessor_session_id` 互斥。
    pub session: Option<String>,
    pub predecessor_session_id: Option<String>,
    /// 2.x 的 `signals`（只含调用方给出的键）。
    pub signals: Map<String, Value>,
    pub allow_project_create: bool,
    pub creation_reason: Option<String>,
    /// R11 A1：连接属于「一个连接一个对话」的白名单客户端（桥判定）。只有这时才做同连接组接回。
    pub single_conversation: bool,
    /// 省略时不幂等（2.x 的非原子 begin）；桥总会签发一个（R11 A3）。
    pub op_id: Option<String>,
    /// 显式的 `expected_scope_generation`（A3 控制字段）：落到已有项目时世代必须仍是它。
    pub expected_generation: Option<i64>,
    /// 桥 resolve 时判定的分支目标（A3 的 expected_target）：新写入执行前按当前状态重新判定并对照。
    pub expected_target: Option<crate::ops::Target>,
}

impl BeginRequest {
    pub fn new(agent_id: impl Into<String>) -> Self {
        BeginRequest {
            selector: ProjectSelector::default(),
            cwd: None,
            title: None,
            mode: None,
            agent_id: agent_id.into(),
            display_name: None,
            client_kind: None,
            parent_session_id: None,
            thread_id: None,
            role: None,
            git_branch: None,
            git_head: None,
            git: None,
            resume: None,
            session: None,
            predecessor_session_id: None,
            signals: Map::new(),
            allow_project_create: false,
            creation_reason: None,
            single_conversation: false,
            op_id: None,
            expected_generation: None,
            expected_target: None,
        }
    }
}

const ROLES: [&str; 4] = ["PRIMARY", "SUBAGENT", "REVIEWER", "OBSERVER"];

fn invalid(field: &str, message: impl Into<String>) -> DomainError {
    DomainError::new(ErrorCode::INVALID_ARGUMENT, message).detail("field", field)
}

fn bounded(field: &str, value: Option<&str>, max: usize) -> Result<(), DomainError> {
    if let Some(v) = value
        && utf16_len(js_trim(v)) > max
    {
        return Err(invalid(field, format!("{field} 最多 {max} 个字符")).detail("max", max));
    }
    Ok(())
}

/// 规范化之后的 begin（trim、默认值）。
#[derive(Clone)]
struct Begin {
    req: BeginRequest,
    agent: String,
    display: String,
    client_kind: String,
    role: String,
    op_id: Option<String>,
    /// R11 P1-2：客户端身份（父进程 pid:创建时间）。取自可信入口给的 Principal（连接组），不由请求自报。
    client_identity: Option<String>,
    /// 客户端存活探测（[`Service::with_liveness`]）。
    alive: Option<crate::write::ClientLiveness>,
}

impl Begin {
    fn resume(&self) -> Resume {
        self.req.resume.unwrap_or(Resume::Auto)
    }
}

fn opt_trim(v: &Option<String>) -> Option<String> {
    v.as_deref().map(|s| js_trim(s).to_owned())
}

fn normalize(req: BeginRequest, client_identity: Option<String>) -> Result<Begin, DomainError> {
    let agent = js_trim(&req.agent_id).to_owned();
    if agent.is_empty() || utf16_len(&agent) > 128 {
        return Err(invalid("agent_id", "agent_id 必须是 1 至 128 个字符"));
    }
    let role = req
        .role
        .as_deref()
        .map_or("PRIMARY".to_owned(), |r| js_trim(r).to_uppercase());
    if !ROLES.contains(&role.as_str()) {
        return Err(
            invalid("role", format!("role 只能是 {}", ROLES.join(" / ")))
                .detail("got", role.as_str())
                .detail("allowed", ROLES.to_vec()),
        );
    }
    // S-001：op_id trim 后 1–128。
    let op_id = match &req.op_id {
        Some(op) => {
            let t = js_trim(op);
            if t.is_empty() || utf16_len(t) > 128 {
                return Err(DomainError::new(
                    ErrorCode::OPERATION_ID_INVALID,
                    "op_id 去掉首尾空白后必须是 1 至 128 个字符",
                )
                .detail("field", "op_id"));
            }
            Some(t.to_owned())
        }
        None => None,
    };
    bounded("thread_id", req.thread_id.as_deref(), 256)?;
    bounded("display_name", req.display_name.as_deref(), 200)?;
    bounded("title", req.title.as_deref(), 400)?;
    if let Some(m) = req.mode.as_deref()
        && !["auto", "project", "quick"].contains(&js_trim(m).to_lowercase().as_str())
    {
        return Err(invalid("mode", "mode 只能是 auto / project / quick").detail("got", m));
    }
    // R11 A3：接回（session）与接续（predecessor）是两件事，同时给出说明调用方没想清楚。
    if req.session.is_some() && req.predecessor_session_id.is_some() {
        return Err(invalid(
            "session",
            "session（接回这个 session）与 predecessor_session_id（新建它的后继）只能给一个",
        )
        .detail("conflicts_with", "predecessor_session_id"));
    }
    let display = opt_trim(&req.display_name)
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| agent.clone());
    let client_kind = opt_trim(&req.client_kind)
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "generic".to_owned());
    Ok(Begin {
        agent,
        display,
        client_kind,
        role,
        op_id,
        client_identity,
        alive: None,
        req,
    })
}

// ---------- begin 的指纹 ----------

fn nullable(v: Option<&str>) -> Value {
    v.map_or(Value::Null, |s| Value::String(js_trim(s).to_owned()))
}

/// canon-v2：全部业务字段（不含 git 探测、客户端身份等定位与环境信息，A3）。
/// kernel-v1：02 §3.4 的 `session.recover-or-begin` 形状，全部键都在；省略的 resume 按 2.x 缺省值 false 重建。
fn begin_fp(b: &Begin, family: Family) -> Option<JsValue> {
    let r = &b.req;
    let v = match family {
        Family::CanonV2 => json!({
            "project": r.selector.code.as_deref().map(keys::normalize),
            "cwd": nullable(r.cwd.as_deref()),
            "title": nullable(r.title.as_deref()),
            "mode": r.mode.as_deref().map_or("auto".to_owned(), |m| js_trim(m).to_lowercase()),
            "agent_id": b.agent,
            "display_name": b.display,
            "client_kind": b.client_kind,
            "parent_session_id": nullable(r.parent_session_id.as_deref()),
            "thread_id": nullable(r.thread_id.as_deref()),
            "role": b.role,
            "git_branch": nullable(r.git_branch.as_deref()),
            "git_head": nullable(r.git_head.as_deref()),
            "resume": b.resume().as_str(),
            "session": nullable(r.session.as_deref()),
            "predecessor_session_id": nullable(r.predecessor_session_id.as_deref()),
            "signals": r.signals,
            "allow_project_create": r.allow_project_create,
            "creation_reason": nullable(r.creation_reason.as_deref()),
        }),
        Family::KernelV1 => {
            // 显式 session 在 2.x 的 DTO 里无法表达，显式 auto 也没有对应值：与旧行不可比（R11 A3 可比性检查）。
            if r.session.is_some() {
                return None;
            }
            let resume = match r.resume {
                Some(Resume::Auto) => return None,
                Some(Resume::Yes) => true,
                Some(Resume::No) | None => false,
            };
            json!({
                "projectCode": nullable(r.selector.code.as_deref()),
                "cwd": nullable(r.cwd.as_deref()),
                "title": nullable(r.title.as_deref()),
                "mode": r.mode.as_deref().map_or("auto".to_owned(), |m| js_trim(m).to_owned()),
                "agentId": b.agent,
                "displayName": b.display,
                "clientKind": b.client_kind,
                "parentSessionId": nullable(r.parent_session_id.as_deref()),
                "threadId": nullable(r.thread_id.as_deref()),
                "role": b.role,
                "gitBranch": nullable(r.git_branch.as_deref()),
                "gitHead": nullable(r.git_head.as_deref()),
                "resume": resume,
                "predecessorSessionId": nullable(r.predecessor_session_id.as_deref()),
                "signals": r.signals,
                "allowProjectCreate": r.allow_project_create,
                "creationReason": nullable(r.creation_reason.as_deref()),
            })
        }
        Family::KnowledgeV1 => return None,
    };
    Some(JsValue::from_json(&v))
}

fn rebuilt(b: &Begin, c: &Candidate) -> Rebuilt {
    let Some(family) = Family::parse(&c.fp_family) else {
        return Rebuilt::NotComparable;
    };
    let Some(input) = begin_fp(b, family) else {
        return Rebuilt::NotComparable;
    };
    match family {
        Family::KernelV1 => match fp::kernel_v1(&input) {
            Ok(f) => Rebuilt::Fingerprint(f),
            Err(e) => Rebuilt::Unsupported(e.key),
        },
        Family::CanonV2 => Rebuilt::Fingerprint(fp::canon_v2(&input)),
        Family::KnowledgeV1 => Rebuilt::NotComparable,
    }
}

// ---------- 项目定位 ----------

pub(crate) struct Project {
    pub(crate) id: String,
    pub(crate) code: String,
    name: String,
    pub(crate) lifecycle: String,
}

fn project_by(
    tx: &Transaction<'_>,
    clause: &str,
    value: &str,
) -> Result<Option<Project>, DomainError> {
    tx.query_row(
        &format!("SELECT p.id, p.code, p.name, p.lifecycle FROM projects p WHERE {clause}"),
        [value],
        |r| {
            Ok(Project {
                id: r.get(0)?,
                code: r.get(1)?,
                name: r.get(2)?,
                lifecycle: r.get(3)?,
            })
        },
    )
    .optional()
    .map_err(db)
}

/// 02 §2.2 第 2 步、04 L-010：显式代码；否则精确路径 → marker → git common dir。
pub(crate) fn locate(
    tx: &Transaction<'_>,
    s: &ProjectSelector,
) -> Result<Option<Project>, DomainError> {
    if let Some(code) = &s.code {
        let code = keys::normalize(code);
        return match project_by(tx, "p.code = ?1", &code)? {
            Some(p) => Ok(Some(p)),
            None => {
                let codes: Vec<String> = tx
                    .prepare("SELECT code FROM projects WHERE lifecycle <> 'TRASHED' ORDER BY code")
                    .map_err(db)?
                    .query_map([], |r| r.get(0))
                    .map_err(db)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(db)?;
                // 前两个字符（不是字节）：代码里可能有汉字。
                let head: String = code.chars().take(2).collect();
                let near: Vec<&String> = codes
                    .iter()
                    .filter(|c| c.starts_with(&head) || code.starts_with(c.as_str()))
                    .take(5)
                    .collect();
                Err(
                    DomainError::new(ErrorCode::PROJECT_NOT_FOUND, format!("项目 {code} 不存在"))
                        .detail("project", code.as_str())
                        .detail("did_you_mean", json!(near)),
                )
            }
        };
    }
    if let Some(key) = &s.path_key
        && let Some(p) = project_by(
            tx,
            "p.id = (SELECT project_id FROM project_paths WHERE path_key = ?1)",
            key,
        )?
    {
        return Ok(Some(p));
    }
    if let Some(id) = &s.marker_project_id {
        return match project_by(tx, "p.id = ?1", id)? {
            Some(p) => Ok(Some(p)),
            None if tx
                .query_row(
                    "SELECT 1 FROM settings WHERE key = ?1",
                    [format!("internal.purged-project.{id}")],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(db)?
                .is_some() =>
            {
                Ok(None)
            }
            // L-010：marker 指向的项目不存在，不能借此建项目，报 PROJECT_NOT_FOUND 并带诊断。
            None => Err(DomainError::new(
                ErrorCode::PROJECT_NOT_FOUND,
                "目录里的 ATM 标记指向一个不存在的项目",
            )
            .detail("marker_project_id", id.as_str())
            .detail("diagnostic", "MARKER_PROJECT_MISSING")),
        };
    }
    if let Some(dir) = &s.git_common_dir {
        return project_by(
            tx,
            "p.id = (SELECT project_id FROM project_paths WHERE git_common_dir = ?1 ORDER BY is_primary DESC, last_seen_at DESC LIMIT 1)",
            dir,
        );
    }
    Ok(None)
}

/// begin 的分支目标（10 A3 的 ①–⑤，按顺序取第一个满足的；只读）。resolve 与执行时的目标核对共用这一个判定。
pub(crate) fn begin_target(
    tx: &Transaction<'_>,
    selector: &ProjectSelector,
    mode: Option<&str>,
    allow_project_create: bool,
) -> Result<Branch, DomainError> {
    Ok(match locate(tx, selector)? {
        // ①：登记恢复请求并报错，没有可写的目标。
        Some(p) if p.lifecycle == "TRASHED" => Branch::None,
        // ②：项目优先，无论 mode 与 allow_project_create。
        Some(p) => existing(tx, &p.id)?,
        None if is_quick(mode) => Branch::None,
        None if allow_project_create => Branch::Create,
        // ⑤：报错，不写任何东西。
        None => Branch::None,
    })
}

fn is_quick(mode: Option<&str>) -> bool {
    mode.is_some_and(|m| js_trim(m).eq_ignore_ascii_case("quick"))
}

fn existing(tx: &Transaction<'_>, project: &str) -> Result<Branch, DomainError> {
    let scope = ReceiptScope::project(project);
    let generation = crate::write::generation(tx, &scope).map_err(db)?;
    Ok(Branch::Existing { scope, generation })
}

/// 项目从来没有被按范围恢复过（世代仍是建项目时的初值）。
fn never_restored(tx: &Transaction<'_>, project: &str) -> Result<bool, DomainError> {
    tx.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM scope_generations
                             WHERE scope_kind = 'PROJECT' AND scope_id = ?1 AND reason = 'RESTORED')",
        [project],
        |r| r.get(0),
    )
    .map_err(db)
}

/// 新写入的目标核对（A3）：带 expected_target 时，按当前状态判定的分支必须与它一致。
fn check_target(b: &Begin, now: &Branch) -> Result<(), DomainError> {
    match &b.req.expected_target {
        Some(expected) => expected.check(now),
        None => Ok(()),
    }
}

/// S-003 / 04 L-003、L-004：TRASHED 项目登记或累加恢复请求（提交），之后报错。
fn trashed(tx: &Transaction<'_>, p: &Project, b: &Begin, at: &str) -> Result<Value, DomainError> {
    let (id, count) =
        crate::project::request_restore(tx, &p.id, &p.code, &b.agent, b.req.cwd.as_deref(), at)?;
    Ok(json!({ "request_id": id, "request_count": count }))
}

// ---------- session 行 ----------

#[derive(Clone, Debug)]
struct SessionRow {
    id: String,
    agent: String,
    cwd: Option<String>,
    thread: Option<String>,
    role: String,
    state: String,
    retirement: Option<String>,
    /// 别的电脑同步过来的 session（`origin_site` 非空）：只读的历史，本机不能接回、不能写（评审 min-r2 R2-5）。
    remote: bool,
}

fn session_row(
    tx: &Transaction<'_>,
    project: &str,
    id: &str,
) -> Result<Option<SessionRow>, DomainError> {
    tx.query_row(
        "SELECT id, agent_id, cwd, thread_id, role, connection_state, retirement_reason, origin_site IS NOT NULL
         FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
        [project, id],
        |r| {
            Ok(SessionRow {
                id: r.get(0)?,
                agent: r.get(1)?,
                cwd: r.get(2)?,
                thread: r.get(3)?,
                role: r.get(4)?,
                state: r.get(5)?,
                retirement: r.get(6)?,
                remote: r.get(7)?,
            })
        },
    )
    .optional()
    .map_err(db)
}

/// 一次 begin 的写入上下文。
struct Ctx<'a> {
    tx: &'a Transaction<'a>,
    project: &'a str,
    at: String,
    op_id: Option<&'a str>,
    sequence: i64,
}

impl Ctx<'_> {
    fn emit(
        &mut self,
        kind: &str,
        agent: &str,
        session: &str,
        payload: &Value,
    ) -> Result<(), DomainError> {
        let appended = store_events::append_event(
            self.tx,
            &NewEvent {
                project_id: self.project,
                kind,
                actor_type: "AGENT",
                actor_id: agent,
                session_id: Some(session),
                aggregate_type: "SESSION",
                aggregate_id: session,
                correlation_id: None,
                op_id: self.op_id,
                payload_json: &payload.to_string(),
                at: &self.at,
            },
        )
        .map_err(|e| internal(format!("{e:?}")))?;
        self.sequence = appended.seq;
        Ok(())
    }
}

fn same_quad(s: &SessionRow, b: &Begin) -> bool {
    s.agent == b.agent
        && s.cwd == b.req.cwd
        && s.thread == opt_trim(&b.req.thread_id)
        && s.role == b.role
}

fn identity_mismatch(s: &SessionRow, b: &Begin) -> DomainError {
    DomainError::new(
        ErrorCode::SESSION_SUCCESSOR_IDENTITY_MISMATCH,
        format!("session {} 的身份与这次 begin 不一致，不能接续", s.id),
    )
    .detail("session_id", s.id.as_str())
    .detail(
        "expected",
        json!({ "agent_id": s.agent, "cwd": s.cwd, "thread_id": s.thread, "role": s.role }),
    )
    .detail(
        "requested",
        json!({ "agent_id": b.agent, "cwd": b.req.cwd, "thread_id": opt_trim(&b.req.thread_id), "role": b.role }),
    )
}

/// 给本 agent、尚未确认、来自这些 session 的交接数。
fn pending_handoffs(
    tx: &Transaction<'_>,
    project: &str,
    from: &str,
    agent: &str,
) -> Result<i64, DomainError> {
    tx.query_row(
        "SELECT count(*) FROM handoffs WHERE project_id = ?1 AND from_session_id = ?2 AND to_agent_id = ?3 AND to_session_id IS NULL",
        [project, from, agent],
        |r| r.get(0),
    )
    .map_err(db)
}

/// 新 session 要接的 predecessor，或要接回的同一条（2.x 的 C）。
enum Plan {
    Reattach(SessionRow, &'static str),
    New {
        predecessor: Option<String>,
        ack: bool,
        /// 列出的接回候选（最近的 RESUME_LISTED 个）。
        candidates: Vec<String>,
        /// 符合条件的候选总数（精确，不受列出个数限制）。
        total: usize,
    },
}

/// begin 回执里最多列出的接回候选数（ATM-T-1210）。
const RESUME_LISTED: usize = 3;

/// 接回候选标题保留的字符数。
const RESUME_TITLE_CHARS: usize = 30;

/// 接回候选：键名就是接它要传给 atm_begin 的参数，另带辨认信息——最后活动时间，以及它留下的任务与（截短的）标题
/// （ATM-T-1210）。
fn candidate_view(tx: &Transaction<'_>, project: &str, id: &str) -> Result<Value, DomainError> {
    let keys = crate::keyring::load(tx, project)?;
    let lineage = json!(crate::lineage::lineage(tx, project, id).map_err(db)?).to_string();
    tx.query_row(
        // current_work_item_id 在会话关闭时就清掉了：任务从它（和它的前任）还领着的、交接写着的里找。
        "SELECT COALESCE(s.heartbeat_at, s.started_at), w.local_no, w.title
           FROM agent_sessions s
           LEFT JOIN work_items w ON w.project_id = s.project_id AND w.status NOT IN ('DONE', 'CANCELLED')
            AND (w.claimed_by_session_id IN (SELECT value FROM json_each(?3))
                 OR w.id IN (SELECT h.work_item_id FROM handoffs h
                              WHERE h.project_id = s.project_id AND h.from_session_id = s.id
                                AND h.to_agent_id = s.agent_id AND h.to_session_id IS NULL))
          WHERE s.project_id = ?1 AND s.id = ?2
          ORDER BY w.updated_at DESC, w.local_no DESC LIMIT 1",
        params![project, id, lineage],
        |r| {
            let no: Option<i64> = r.get(1)?;
            let title: Option<String> = r.get(2)?;
            let mut view =
                json!({ "predecessor_session_id": id, "lastSeenAt": r.get::<_, String>(0)? });
            if let Some(n) = no {
                view["task"] = json!(keys.task(n));
                view["taskTitle"] =
                    json!(title.map(|t| t.chars().take(RESUME_TITLE_CHARS).collect::<String>()));
            }
            Ok(view)
        },
    )
    .map_err(db)
}

fn plan(c: &Ctx<'_>, b: &Begin) -> Result<Plan, DomainError> {
    let tx = c.tx;
    let project = c.project;
    let fresh = |predecessor: Option<String>, ack: bool| Plan::New {
        predecessor,
        ack,
        candidates: Vec::new(),
        total: 0,
    };
    // R11 A1 优先级 1：显式接回。必须在这个项目里、同 agent、同 role、还没关闭。
    if let Some(id) = &b.req.session {
        let id = js_trim(id);
        let s = session_row(tx, project, id)?.ok_or_else(|| {
            DomainError::new(
                ErrorCode::SESSION_NOT_FOUND,
                format!("项目里没有 session {id}"),
            )
            .detail("session_id", id)
        })?;
        if s.agent != b.agent {
            return Err(DomainError::new(
                ErrorCode::SESSION_SUCCESSOR_AGENT_MISMATCH,
                format!(
                    "session {id} 属于 agent {}，不能由 {} 接回",
                    s.agent, b.agent
                ),
            )
            .detail("session_id", id)
            .detail("expected_agent_id", s.agent.as_str())
            .detail("requested_agent_id", b.agent.as_str()));
        }
        if s.role != b.role {
            return Err(identity_mismatch(&s, b));
        }
        if s.remote {
            return Err(crate::write::remote_session(Some(id)));
        }
        if s.state == "CLOSED" {
            return Err(DomainError::new(
                ErrorCode::SESSION_CLOSED,
                format!(
                    "session {id} 已经结束：带 predecessor_session_id 开一个新的 session 接续它"
                ),
            )
            .detail("session_id", id)
            .detail(
                "next",
                json!({ "operation": "begin", "predecessor_session_id": id, "resume": true }),
            ));
        }
        return Ok(Plan::Reattach(s, "CURRENT"));
    }
    // R11 A1：白名单客户端的同一连接组里已有 ONLINE PRIMARY，且 agent、role、cwd 一致 → 就是它（CURRENT）。
    if b.role == "PRIMARY"
        && b.resume() != Resume::No
        && b.req.single_conversation
        && b.req.predecessor_session_id.is_none()
        && let Some(identity) = &b.client_identity
    {
        let ids: Vec<String> = tx
            .prepare(
                "SELECT id FROM agent_sessions WHERE project_id = ?1 AND client_identity = ?2 AND agent_id = ?3
                   AND role = 'PRIMARY' AND cwd IS ?4 AND connection_state = 'ONLINE' AND origin_site IS NULL
                 ORDER BY started_at DESC, id DESC",
            )
            .map_err(db)?
            .query_map(params![project, identity, b.agent, b.req.cwd], |r| r.get(0))
            .map_err(db)?
            .collect::<rusqlite::Result<_>>()
            .map_err(db)?;
        if let [one] = ids.as_slice() {
            let row = session_row(tx, project, one)?.ok_or_else(|| internal("session vanished"))?;
            return Ok(Plan::Reattach(row, "CURRENT"));
        }
    }

    if let Some(pred_id) = &b.req.predecessor_session_id {
        let pred_id = js_trim(pred_id);
        let pred = session_row(tx, project, pred_id)?.ok_or_else(|| {
            DomainError::new(
                ErrorCode::SESSION_NOT_FOUND,
                format!("项目里没有 session {pred_id}"),
            )
            .detail("session_id", pred_id)
        })?;
        if pred.agent != b.agent {
            return Err(DomainError::new(
                ErrorCode::SESSION_SUCCESSOR_AGENT_MISMATCH,
                format!(
                    "session {pred_id} 属于 agent {}，不能由 {} 接续",
                    pred.agent, b.agent
                ),
            )
            .detail("session_id", pred_id)
            .detail("expected_agent_id", pred.agent.as_str())
            .detail("requested_agent_id", b.agent.as_str()));
        }
        if b.resume() == Resume::No {
            // 00 02 C-14 + 10 R3：非 resume 指名 predecessor，要求存在、同 agent、同 role。
            if pred.role != b.role {
                return Err(identity_mismatch(&pred, b));
            }
            return Ok(fresh(Some(pred.id), false));
        }
        // 另一台电脑上还开着的 session 不接回：新建本机 session 接续它（评审 min-r2 R2-5）。
        if pred.remote && pred.state != "CLOSED" {
            if pred.role != b.role {
                return Err(identity_mismatch(&pred, b));
            }
            return Ok(fresh(Some(pred.id), false));
        }
        if pred.state != "CLOSED" {
            if !same_quad(&pred, b) {
                return Err(identity_mismatch(&pred, b));
            }
            return Ok(Plan::Reattach(pred, "RESUMED"));
        }
        // 00 02 C-07：已关闭的 predecessor 只校验 agent 与 role，允许跨线程接力。
        if pred.role != b.role {
            return Err(identity_mismatch(&pred, b));
        }
        // 正常结束、没有交接的也照样新建后继：SESSION_CLOSED 的 fix 就指到这里，再拒一次只会让 Agent 多跑一趟。
        // 它的领取在结束时已经释放，后继不会接走别人的东西。
        let ack =
            pending_handoffs(tx, project, &pred.id, &b.agent)? > 0 || pred.retirement.is_some();
        return Ok(fresh(Some(pred.id), ack));
    }

    match b.resume() {
        Resume::No => Ok(fresh(None, false)),
        Resume::Yes => {
            // 02 §2.3 B。只对单对话连接隐式接回还开着的会话：承载多个对话的连接（Claude 桌面版共用连接、
            // 认不出的客户端）上，同 agent、同目录、唯一一个开着的会话不一定是调用方自己（ATM-T-1210，
            // peer r1 P1-02）。那里要接回在线会话就显式带 session；这里只看已关闭、有待接续交接的来源。
            // 没有客户端身份的直连（脚本、REST）一次一个调用方，照旧。
            let open: Vec<String> = if !b.req.single_conversation && b.client_identity.is_some() {
                Vec::new()
            } else {
                tx
                .prepare(
                    "SELECT id FROM agent_sessions WHERE project_id = ?1 AND agent_id = ?2 AND cwd IS ?3 AND thread_id IS ?4
                       AND role = ?5 AND connection_state <> 'CLOSED' AND origin_site IS NULL
                     ORDER BY started_at DESC, id DESC LIMIT 2",
                )
                .map_err(db)?
                .query_map(
                    params![project, b.agent, b.req.cwd, opt_trim(&b.req.thread_id), b.role],
                    |r| r.get(0),
                )
                .map_err(db)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db)?
            };
            match open.as_slice() {
                [_, _] => return Err(ambiguous(&b.agent, &open, false)),
                [one] => {
                    let row = session_row(tx, project, one)?
                        .ok_or_else(|| internal("session vanished"))?;
                    return Ok(Plan::Reattach(row, "RESUMED"));
                }
                _ => {}
            }
            let sources: Vec<String> = tx
                .prepare(
                    "SELECT DISTINCT s.id FROM handoffs h
                     JOIN agent_sessions s ON s.project_id = h.project_id AND s.id = h.from_session_id
                     WHERE h.project_id = ?1 AND h.to_agent_id = ?2 AND h.to_session_id IS NULL
                       AND s.connection_state = 'CLOSED' AND s.agent_id = ?2 AND s.cwd IS ?3 AND s.thread_id IS ?4 AND s.role = ?5
                     ORDER BY s.id LIMIT 2",
                )
                .map_err(db)?
                .query_map(
                    params![project, b.agent, b.req.cwd, opt_trim(&b.req.thread_id), b.role],
                    |r| r.get(0),
                )
                .map_err(db)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db)?;
            match sources.as_slice() {
                [_, _] => Err(ambiguous(&b.agent, &sources, true)),
                [one] => Ok(fresh(Some(one.clone()), true)),
                _ => Ok(fresh(None, false)),
            }
        }
        Resume::Auto => {
            // R11 P1-3：同 agent、role、cwd，已关闭且「客户端退出 / 心跳超时 / 有给本 agent 的待确认交接」，还没被接续过。
            // 永远不接回一个 ONLINE session。恰好一个就接续它。
            const WHERE: &str = "FROM agent_sessions s
                     WHERE s.project_id = ?1 AND s.agent_id = ?2 AND s.role = ?3 AND s.cwd IS ?4 AND s.connection_state = 'CLOSED'
                       AND (s.close_reason IN ('CLIENT_EXITED', 'HEARTBEAT_TIMEOUT')
                            OR EXISTS (SELECT 1 FROM handoffs h WHERE h.project_id = s.project_id AND h.from_session_id = s.id
                                         AND h.to_agent_id = s.agent_id AND h.to_session_id IS NULL))
                       AND NOT EXISTS (SELECT 1 FROM agent_sessions n WHERE n.project_id = s.project_id AND n.predecessor_session_id = s.id)";
            let args = params![project, b.agent, b.role, b.req.cwd];
            let all: Vec<(String, Option<String>, Option<String>)> = tx
                .prepare(&format!(
                    "SELECT s.id, s.client_identity, s.close_reason {WHERE} LIMIT 2"
                ))
                .map_err(db)?
                .query_map(args, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(db)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db)?;
            match all.as_slice() {
                [] => return Ok(fresh(None, false)),
                [(one, from, reason)] if wont_return(b, from.as_deref(), reason.as_deref()) => {
                    return Ok(fresh(Some(one.clone()), true));
                }
                _ => {}
            }
            // 早就结束、什么都没留下的会话只会越攒越多，把 brief 的 next 挤掉。只看还留着东西的——
            // 有没接的交接，或还领着没做完的任务。
            const HANDOFF: &str = "EXISTS (SELECT 1 FROM handoffs h
                         JOIN work_items w ON w.project_id = h.project_id AND w.id = h.work_item_id
                         WHERE h.project_id = s.project_id AND h.from_session_id = s.id AND h.to_agent_id = s.agent_id
                           AND h.to_session_id IS NULL AND w.status NOT IN ('DONE', 'CANCELLED'))";
            let holding = lineages_holding(tx, project)?;
            let left: Vec<(String, bool)> = tx
                .prepare(&format!(
                    "SELECT s.id, {HANDOFF} {WHERE} ORDER BY s.started_at DESC, s.id DESC"
                ))
                .map_err(db)?
                .query_map(args, |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db)?
                .collect::<rusqlite::Result<Vec<(String, bool)>>>()
                .map_err(db)?
                .into_iter()
                .filter(|(id, handoff)| *handoff || holding.contains(id))
                .collect();
            match left.as_slice() {
                [] => return Ok(fresh(None, false)),
                // 写了交接就是它自己收过尾，接续它不会和活着的对话共用会话。只领着任务的（客户端退出、心跳超时）
                // 可能还会回来，只列出来，由 Agent 指名。
                [(one, true)] => return Ok(fresh(Some(one.clone()), true)),
                _ => {}
            }
            Ok(Plan::New {
                predecessor: None,
                ack: false,
                total: left.len(),
                // 展示只要最近几个，总数照实报（ATM-T-1210）。
                candidates: left
                    .into_iter()
                    .take(RESUME_LISTED)
                    .map(|(id, _)| id)
                    .collect(),
            })
        }
    }
}

/// 连接组身份（A4）里的客户端名：桥发的是 `<祖先 pid>:<创建时间>@<clientInfo.name>`。没有 `@` 的
/// （直连 HTTP、自己拼头的脚本）没有客户端名，按非白名单处理。
pub fn client_name(group: &str) -> Option<&str> {
    group
        .split_once('@')
        .map(|(_, name)| name.trim())
        .filter(|n| !n.is_empty())
}

/// 还领着没做完的任务的那些会话谱系，里面的全部会话。领取按谱系归属（与 `brief.own` 同一口径）：后继没写过那个任务
/// 之前，领取仍记在前任名下。
fn lineages_holding(
    tx: &Transaction<'_>,
    project: &str,
) -> Result<std::collections::HashSet<String>, DomainError> {
    let holders: Vec<String> = tx
        .prepare(
            "SELECT DISTINCT claimed_by_session_id FROM work_items WHERE project_id = ?1
               AND claimed_by_session_id IS NOT NULL AND status NOT IN ('DONE', 'CANCELLED')",
        )
        .map_err(db)?
        .query_map([project], |r| r.get(0))
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    let mut all = std::collections::HashSet::new();
    for holder in holders {
        if !all.contains(&holder) {
            all.extend(crate::lineage::lineage(tx, project, &holder).map_err(db)?);
        }
    }
    Ok(all)
}

/// 旧会话的那个对话不会再回来了，自动接走它不会让两个对话写进同一个会话。`from` 是旧会话的连接组身份。
/// 判断不了的都当它还会回来：只列成候选，由 Agent 指名（它自己留了交接的另算）。
fn wont_return(b: &Begin, from: Option<&str>, reason: Option<&str>) -> bool {
    let own = b.client_identity.as_deref();
    // 一条连接上不止一个对话的客户端：别的对话随时可能回来，客户端重启之后也一样。
    // 换了一种客户端也不接（Claude 桌面版与 Claude Code 的 agent 都是 claude-code）。
    if !(b.req.single_conversation || own.is_none()) || !same_client(from, own) {
        return false;
    }
    // 闲置到超时不等于走了：另一个窗口可能还开着。得是它自己这条连接，或者那个进程确实不在了。
    reason != Some("HEARTBEAT_TIMEOUT")
        || (from.is_some() && from == own)
        || from.is_some_and(|id| {
            b.alive
                .as_ref()
                .is_some_and(|alive| alive(id) == Some(false))
        })
}

/// 两个连接组身份是不是同一种客户端（不分大小写；都没有客户端名也算）。
fn same_client(a: Option<&str>, b: Option<&str>) -> bool {
    let name = |group: Option<&str>| group.and_then(client_name).map(str::to_ascii_lowercase);
    name(a) == name(b)
}

fn ambiguous(agent: &str, candidates: &[String], pending: bool) -> DomainError {
    let mut e = DomainError::new(
        ErrorCode::SESSION_SUCCESSOR_AMBIGUOUS,
        "有多个可接续的 session：带 predecessor_session_id 指明接哪一个",
    )
    .detail("agent_id", agent)
    .detail("candidates", candidates.to_vec())
    .detail("resolution", "predecessor_session_id");
    if pending {
        e = e.detail("pending_handoff", true);
    }
    e
}

/// R4′：确认 predecessor 及其祖先（同 agent、同 role 的 predecessor 链）发给本 agent、尚未确认的交接。
fn acknowledge(
    c: &Ctx<'_>,
    from: &str,
    to: &str,
    agent: &str,
    role: &str,
) -> Result<usize, DomainError> {
    let mut total = 0;
    let mut cursor = Some(from.to_owned());
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = cursor {
        if !seen.insert(id.clone()) {
            break;
        }
        total += c
            .tx
            .execute(
                "UPDATE handoffs SET to_session_id = ?3, acknowledged_at = ?4, ack_by_session = ?3
                 WHERE project_id = ?1 AND from_session_id = ?2 AND to_agent_id = ?5 AND to_session_id IS NULL",
                params![c.project, id, to, c.at, agent],
            )
            .map_err(db)?;
        cursor =
            c.tx.query_row(
                "SELECT p.id FROM agent_sessions s JOIN agent_sessions p
                   ON p.project_id = s.project_id AND p.id = s.predecessor_session_id
                 WHERE s.project_id = ?1 AND s.id = ?2 AND p.agent_id = ?3 AND p.role = ?4",
                params![c.project, id, agent, role],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?;
    }
    Ok(total)
}

fn create(c: &mut Ctx<'_>, b: &Begin, predecessor: Option<&str>) -> Result<String, DomainError> {
    let tx = c.tx;
    // S-011：每次建 session 都 upsert agents，覆盖 display_name / client_kind。
    tx.execute(
        "INSERT INTO agents (project_id, id, display_name, client_kind, capabilities_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, '[]', ?5, ?5)
         ON CONFLICT (project_id, id) DO UPDATE SET display_name = excluded.display_name,
           client_kind = excluded.client_kind, updated_at = excluded.updated_at",
        params![c.project, b.agent, b.display, b.client_kind, c.at],
    )
    .map_err(db)?;
    let id = store_events::ulid(tx).map_err(db)?;
    let git = b.req.git.clone().unwrap_or_default();
    let (branch, head) = if git.available {
        (git.branch.clone(), git.head.clone())
    } else {
        (opt_trim(&b.req.git_branch), opt_trim(&b.req.git_head))
    };
    let tri = |v: Option<bool>| v.map(i64::from);
    // 父会话只是说明谁派的活，不该挡开工：它在别的项目里（子代理去别的仓库干活）或抄错了，就不记
    // （以前撞上外键，报 INTERNAL_ERROR，会话开不成，ATM-T-1327）。
    let parent: Option<String> = match opt_trim(&b.req.parent_session_id) {
        Some(parent) => tx
            .query_row(
                "SELECT id FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
                params![c.project, parent],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?,
        None => None,
    };
    tx.execute(
        "INSERT INTO agent_sessions (project_id, id, agent_id, parent_session_id, thread_id, role, cwd, git_branch, git_head,
           work_state, connection_state, heartbeat_at, version, started_at, updated_at, predecessor_session_id,
           git_repo_root, worktree_root, git_common_dir, git_is_linked_worktree, git_detached, git_dirty, git_available,
           git_error, client_identity)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'PLANNING', 'ONLINE', ?10, 0, ?10, ?10, ?11,
                 ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
        params![
            c.project,
            id,
            b.agent,
            parent,
            opt_trim(&b.req.thread_id),
            b.role,
            b.req.cwd,
            branch,
            head,
            c.at,
            predecessor,
            git.repo_root,
            git.worktree_root,
            git.common_dir,
            tri(git.is_linked_worktree),
            tri(git.detached),
            tri(git.dirty),
            i64::from(git.available),
            git.error,
            b.client_identity,
        ],
    )
    .map_err(db)?;
    let payload = json!({
        "agentId": b.agent,
        "displayName": b.display,
        "role": b.role,
        "parentSessionId": parent,
        "resume": b.resume().as_str(),
        "predecessorSessionId": predecessor,
        "git": { "available": git.available, "branch": branch, "head": head },
    });
    c.emit("agent.joined", &b.agent, &id, &payload)?;
    Ok(id)
}

/// 2.x 的 C：接回同一条。刷新心跳、置 ONLINE，不加 session version；发 `agent.resumed`。
fn reattach(c: &mut Ctx<'_>, b: &Begin, s: &SessionRow) -> Result<(), DomainError> {
    if s.remote {
        return Err(internal("不能接回另一台电脑上的 session"));
    }
    c.tx.execute(
        "UPDATE agent_sessions SET heartbeat_at = ?3, updated_at = ?3, connection_state = 'ONLINE',
           client_identity = COALESCE(?4, client_identity)
         WHERE project_id = ?1 AND id = ?2 AND origin_site IS NULL",
        params![c.project, s.id, c.at, b.client_identity],
    )
    .map_err(db)?;
    let payload = json!({
        "agentId": s.agent,
        "displayName": b.display,
        "role": s.role,
        "cwd": s.cwd,
        "threadId": s.thread,
    });
    c.emit("agent.resumed", &s.agent, &s.id, &payload)
}

fn session_view(tx: &Transaction<'_>, project: &str, id: &str) -> Result<Value, DomainError> {
    tx.query_row(
        "SELECT id, agent_id, role, cwd, thread_id, parent_session_id, predecessor_session_id, work_state,
                connection_state, started_at, heartbeat_at, git_branch, git_head, version
         FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
        [project, id],
        |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "agentId": r.get::<_, String>(1)?,
                "role": r.get::<_, String>(2)?,
                "cwd": r.get::<_, Option<String>>(3)?,
                "threadId": r.get::<_, Option<String>>(4)?,
                "parentSessionId": r.get::<_, Option<String>>(5)?,
                "predecessorSessionId": r.get::<_, Option<String>>(6)?,
                "workState": r.get::<_, String>(7)?,
                "connectionState": r.get::<_, String>(8)?,
                "startedAt": r.get::<_, String>(9)?,
                "heartbeatAt": r.get::<_, Option<String>>(10)?,
                "gitBranch": r.get::<_, Option<String>>(11)?,
                "gitHead": r.get::<_, Option<String>>(12)?,
                "version": r.get::<_, i64>(13)?,
            }))
        },
    )
    .map_err(db)
}

enum BeginOutcome {
    Written(Written),
    Trashed { code: String, request: Value },
}

fn read_error(e: ReadError<rusqlite::Error>) -> DomainError {
    match e {
        ReadError::Busy => {
            DomainError::new(ErrorCode::STORE_BUSY, "存储繁忙，稍后用同一个 op_id 重试")
        }
        ReadError::OverBudget => crate::write::read_timed_out(),
        other => internal(format!("{other:?}")),
    }
}

fn write_error(e: WriteError<DomainError>) -> DomainError {
    match e {
        WriteError::Rejected(e) => e,
        WriteError::Busy => {
            DomainError::new(ErrorCode::STORE_BUSY, "存储繁忙，稍后用同一个 op_id 重试")
        }
        WriteError::Closed => DomainError::new(
            ErrorCode::SERVICE_UNAVAILABLE,
            "服务正在关闭，稍后用同一个 op_id 重试",
        ),
        WriteError::OverBudget => crate::write::write_timed_out(),
        other => internal(format!("{other:?}")),
    }
}

impl Service {
    /// begin（02 §2.2–2.3；R11 A1、A3、P1-3）。没有匹配到项目时的 quick / 建项目分支（A3 的 ③④）随 W2g 的
    /// 项目生命周期接入；此前一律 `PROJECT_REQUIRED`。
    pub fn begin(&self, principal: &Principal, req: BeginRequest) -> Result<Written, DomainError> {
        capability::require(principal, Capability::SessionBegin)?;
        let mut b = normalize(req, principal.client_group().map(str::to_owned))?;
        b.alive = self.liveness.clone();
        let closed = self.close_exited_clients(&b)?;
        let with_closed = |e: DomainError| {
            if closed.is_empty() {
                e
            } else {
                e.detail("closed_exited_sessions", closed.clone())
            }
        };
        let outcome = self
            .store()
            .write(move |tx| begin_tx(tx, &b))
            .map_err(write_error)
            .map_err(with_closed)?;
        match outcome {
            BeginOutcome::Written(w) => Ok(w),
            BeginOutcome::Trashed { code, request } => Err(with_closed(DomainError::new(
                ErrorCode::PROJECT_DB_UNAVAILABLE,
                format!("项目 {code} 在垃圾箱里：已登记恢复请求，等用户在界面里决定；不要另建项目或 quick 绕过"),
            )
            .detail("project", code.as_str())
            .detail("lifecycle", "TRASHED")
            // 02 §7：TRASHED 时把目录里的 retryable=true 覆盖为 false（W4 的错误信封据此填写）。
            .detail("retryable", false)
            .detail(
                "recovery",
                json!({ "action": "await_user_restore_authorization", "request_id": request["request_id"], "request_count": request["request_count"] }),
            )
            .detail("quick", json!({ "action": "do_not_bypass" }))
            // 恢复请求在这次 begin 的事务里登记并提交了：这是一次已经落库的写入（peer W4 r1 P1-05）。
            .committed(Committed::Yes))),
        }
    }
}

fn begin_tx(tx: &Transaction<'_>, b: &Begin) -> Result<BeginOutcome, DomainError> {
    let at = now();
    let at_iso = at.to_string();
    let call = CallKey {
        principal_kind: "AGENT",
        principal_id: b.agent.clone(),
        operation: BEGIN_OPERATION.to_owned(),
    };
    let (project, created) = match locate(tx, &b.req.selector)? {
        Some(p) => (p, None),
        None => match unmatched(tx, b, &call, &at_iso)? {
            Unmatched::Done(w) => return Ok(BeginOutcome::Written(w)),
            Unmatched::Created(c, path) => (
                Project {
                    id: c.id.clone(),
                    code: c.code.clone(),
                    name: c.name.clone(),
                    lifecycle: "ACTIVE".to_owned(),
                },
                Some((c, path)),
            ),
        },
    };
    if project.lifecycle == "TRASHED" {
        let request = trashed(tx, &project, b, &at_iso)?;
        return Ok(BeginOutcome::Trashed {
            code: project.code,
            request,
        });
    }
    let scope = ReceiptScope::project(project.id.clone());
    if let Some(op) = &b.op_id {
        let legacy_key = format!("session-begin:{op}");
        let rebuild = |c: &Candidate| rebuilt(b, c);
        match receipts::find_call(tx, &call, op, Some((&scope, legacy_key.as_str())), &rebuild)
            .map_err(db)?
        {
            Verdict::New => {}
            Verdict::Replay(c) => {
                let mut result: Value = serde_json::from_str(&c.receipt_json).map_err(db_json)?;
                // 00 02 C-17：回放到已关闭的 session 时带上它此刻的状态。
                if let Some(sid) = result["session"]["id"].as_str()
                    && let Some(s) = session_row(tx, &project.id, sid)?
                {
                    result["sessionState"] = json!(s.state);
                }
                return Ok(BeginOutcome::Written(Written {
                    result,
                    replayed: true,
                    receipt_id: c.receipt_id,
                    rebound_to: None,
                }));
            }
            Verdict::Undone { generation } => {
                return Err(DomainError::new(
                    ErrorCode::OPERATION_UNDONE_BY_RESTORE,
                    "这个 op_id 的 begin 已被一次按范围恢复撤销：换一个新的 op_id 重新 begin",
                )
                .detail("op_id", op.as_str())
                .detail("restored_generation", generation));
            }
            Verdict::Conflict { reason, .. } => {
                let mut e = DomainError::new(
                    ErrorCode::IDEMPOTENCY_CONFLICT,
                    "这个 op_id 已经用于另一个不同的 begin：重试原请求请原样重发，新请求换一个新的 op_id",
                )
                .detail("op_id", op.as_str());
                if let Some(code) = reason.code() {
                    e = e.detail("reason", code);
                }
                return Err(e);
            }
        }
    }
    let generation = crate::write::generation(tx, &scope).map_err(db)?;
    if created.is_none() {
        let now = Branch::Existing {
            scope: scope.clone(),
            generation,
        };
        // CREATE 的目标在 resolve 之后被别人建好、而且从没恢复过：begin 接到这个项目上（A3）。
        let adopt =
            b.req.expected_target == Some(Branch::Create) && never_restored(tx, &project.id)?;
        if !adopt {
            check_target(b, &now)?;
        }
    }
    // CREATE 分支的新项目没有可比的世代（A3）。
    if created.is_none()
        && b.req.expected_generation.is_some()
        && b.req.expected_generation != generation
    {
        return Err(DomainError::new(
            ErrorCode::SCOPE_RESTORED,
            "目标项目在这次请求发出之后被恢复过：重新 begin",
        )
        .detail("expected_generation", b.req.expected_generation)
        .detail("current_generation", generation));
    }

    // 同步来的项目第一次在这台电脑上开工：登记目录，以后不带 project 也认得（ADR-021）。
    let bound = match (&created, here(b)) {
        (None, Some(path)) => crate::project::bind_synced(
            tx,
            (&project.id, &project.code, &project.name),
            &path,
            b.req.allow_project_create,
            &at_iso,
        )?,
        _ => None,
    };

    let mut c = Ctx {
        tx,
        project: &project.id,
        at: at_iso.clone(),
        op_id: b.op_id.as_deref(),
        sequence: 0,
    };
    let (session_id, outcome, predecessor, acknowledged, candidates, total) = match plan(&c, b)? {
        Plan::Reattach(s, outcome) => {
            reattach(&mut c, b, &s)?;
            // R4′：范围恢复会把已确认的交接退回待确认；接回的后继在这里重新确认祖先发给它的交接。
            // 平时这些交接在建后继时就确认过了，这里什么也不改。
            let predecessor: Option<String> = tx
                .query_row(
                    "SELECT predecessor_session_id FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
                    params![project.id, s.id],
                    |r| r.get(0),
                )
                .map_err(db)?;
            let acked = match &predecessor {
                Some(p) => acknowledge(&c, p, &s.id, &b.agent, &b.role)?,
                None => 0,
            };
            (s.id.clone(), outcome, None, acked, Vec::new(), 0)
        }
        Plan::New {
            predecessor,
            ack,
            candidates,
            total,
        } => {
            let id = create(&mut c, b, predecessor.as_deref())?;
            let acked = match (&predecessor, ack) {
                (Some(p), true) => acknowledge(&c, p, &id, &b.agent, &b.role)?,
                _ => 0,
            };
            let outcome = if predecessor.is_some() {
                "SUCCESSOR"
            } else {
                "CREATED"
            };
            (id, outcome, predecessor, acked, candidates, total)
        }
    };
    let mut result = json!({
        "scope": "project",
        "project": { "id": project.id, "code": project.code, "name": project.name, "lifecycle": project.lifecycle },
        "session": session_view(tx, &project.id, &session_id)?,
        "outcome": outcome,
        "predecessorSessionId": predecessor,
        "acknowledgedHandoffs": acknowledged,
        "sequence": c.sequence,
    });
    if !b.req.single_conversation {
        // ATM-T-1208：这条连接承载多个对话（或认不出客户端），没有默认 session，之后每次调用都要带它。
        result["sessionRequired"] = json!(true);
    }
    if let Some((c, path)) = &created {
        // C-L03：marker 与 git exclude 由调用方在提交之后写。
        let view = c.view(path.as_ref());
        result["projectCreated"] = json!(true);
        result["sourcePath"] = view["sourcePath"].clone();
        result["marker"] = view["marker"].clone();
    }
    if let Some(marker) = bound {
        result["sourcePath"] = marker["directory"].clone();
        result["marker"] = marker;
    }
    if !candidates.is_empty() {
        // R11 P1-3：拿不准接哪个时不阻塞开工，列出来由 Agent 指名（带 predecessor_session_id 再 begin 一次）。
        // ATM-T-1210：只给 id 时 Agent 认不出哪个是压缩前的自己，附上最后活动时间和它持有过的任务。
        // 身份字段不会被 brief 预算裁掉，所以只列最近的 3 个、标题截短，其余只报总数（默认 1200 字符要放得下）。
        let list = candidates
            .iter()
            .map(|id| candidate_view(tx, &project.id, id))
            .collect::<Result<Vec<_>, _>>()?;
        result["resumeCandidates"] = json!(list);
        if total > candidates.len() {
            result["resumeCandidateCount"] = json!(total);
        }
    }
    let receipt_id = match &b.op_id {
        Some(op) => {
            let input = begin_fp(b, Family::CanonV2).ok_or_else(|| internal("canon-v2 begin"))?;
            receipts::insert(
                tx,
                &NewReceipt {
                    scope: &scope,
                    ns: None,
                    call: Some(&call),
                    op_id: op,
                    operation: BEGIN_OPERATION,
                    fingerprint: &fp::canon_v2(&input),
                    receipt_json: &result.to_string(),
                    author_agent: Some(&b.agent),
                    author_session: Some(&session_id),
                    actor_session_id: None,
                    scope_generation: generation,
                    created_at: &at_iso,
                },
            )
            .map_err(db)?
        }
        None => 0,
    };
    Ok(BeginOutcome::Written(Written {
        result,
        replayed: false,
        receipt_id,
        rebound_to: None,
    }))
}

fn db_json(e: serde_json::Error) -> DomainError {
    internal(e)
}

/// 这次开工的目录；目录不存在时是 `None`（`path_key` 只在 realpath 成功时有）。
fn here(b: &Begin) -> Option<crate::project::PathInfo> {
    let s = &b.req.selector;
    s.path_key.as_ref()?;
    Some(crate::project::PathInfo {
        canonical_path: s.canonical_path.clone()?,
        git_common_dir: s.git_common_dir.clone(),
    })
}

/// 有同步来、这台还没有目录的项目时，先认领，不另建（ADR-021）：建出来的重复项目下一轮就同步回另一台了。
/// 真要新建就写 `mode:"project"` 加 `allow_project_create:true`。
fn claim_synced_first(tx: &Transaction<'_>, b: &Begin) -> Result<(), DomainError> {
    let synced = crate::project::synced_without_path(tx)?;
    if synced.is_empty() {
        return Ok(());
    }
    const NEW: &str = "确实是另一个新项目时，加 mode:\"project\" 与 allow_project_create:true";
    let same: Vec<&(String, String)> = here(b).map_or_else(Vec::new, |path| {
        synced
            .iter()
            .filter(|(code, name)| crate::project::named_like(code, name, &path))
            .collect()
    });
    let list = |items: &[&(String, String)]| {
        items
            .iter()
            .take(SYNCED_SHOWN)
            .map(|(code, name)| format!("{code}「{name}」"))
            .collect::<Vec<_>>()
            .join("、")
    };
    let (message, next) = match same.as_slice() {
        [(code, name)] => (
            format!(
                "这个目录看起来是从另一台电脑同步来的项目 {code}「{name}」：带 project:\"{code}\" 再来一次，就把目录登记给它。{NEW}"
            ),
            Some(code),
        ),
        [] => (
            format!(
                "有从另一台电脑同步来、这台还没有目录的项目：{}{}。这里是其中一个，就带 project 与 allow_project_create:true 再来一次，把目录登记给它。{NEW}",
                list(&synced.iter().collect::<Vec<_>>()),
                if synced.len() > SYNCED_SHOWN {
                    " 等"
                } else {
                    ""
                },
            ),
            None,
        ),
        many => (
            format!(
                "有几个同步来的项目与这个目录同名：{}。挑一个带 project 再来一次。{NEW}",
                list(many)
            ),
            None,
        ),
    };
    let codes: Vec<&str> = synced.iter().map(|(code, _)| code.as_str()).collect();
    let e = DomainError::new(ErrorCode::PROJECT_REQUIRED, message)
        .reason("SYNCED_PROJECT_UNBOUND")
        .detail("reason", "SYNCED_PROJECT_UNBOUND")
        .detail("synced_projects", codes);
    Err(match next {
        Some(code) => e.detail(
            "next",
            json!({ "operation": "begin", "agent_id": b.agent, "cwd": b.req.cwd, "project": code }),
        ),
        None => e,
    })
}

/// 报错里最多点几个同步来的项目。
const SYNCED_SHOWN: usize = 10;

enum Unmatched {
    /// ③ 的 quick task，或调用索引的重放。
    Done(Written),
    /// ④ 新建的项目（本事务内），之后照常建 session。
    Created(crate::project::Created, Option<crate::project::PathInfo>),
}

/// 目录名：去掉末尾分隔符后的最后一段。
fn basename(path: &str) -> Option<&str> {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .filter(|n| !n.is_empty())
}

/// 没有匹配到项目（10 A3 的 ③④⑤）。分支按 2.x 的顺序取第一个满足的：显式 quick 先于建项目。
/// 调用索引全局共享，所以先查重放：同一个 op_id 原来落在 quick 或新项目上，都原样重放。
fn unmatched(
    tx: &Transaction<'_>,
    b: &Begin,
    call: &CallKey,
    at: &str,
) -> Result<Unmatched, DomainError> {
    if let Some(op) = &b.op_id {
        let rebuild = |c: &Candidate| rebuilt(b, c);
        match receipts::find_call(tx, call, op, None, &rebuild).map_err(db)? {
            Verdict::New => {}
            Verdict::Replay(c) => {
                return Ok(Unmatched::Done(Written {
                    result: serde_json::from_str(&c.receipt_json).map_err(db_json)?,
                    replayed: true,
                    receipt_id: c.receipt_id,
                    rebound_to: None,
                }));
            }
            Verdict::Undone { generation } => {
                return Err(DomainError::new(
                    ErrorCode::OPERATION_UNDONE_BY_RESTORE,
                    "这个 op_id 的 begin 已被一次按范围恢复撤销：换一个新的 op_id 重新 begin",
                )
                .detail("op_id", op.as_str())
                .detail("restored_generation", generation));
            }
            Verdict::Conflict { .. } => {
                return Err(DomainError::new(
                    ErrorCode::IDEMPOTENCY_CONFLICT,
                    "这个 op_id 已经用于另一个不同的 begin：重试原请求请原样重发，新请求换一个新的 op_id",
                )
                .detail("op_id", op.as_str()));
            }
        }
    }
    let mode = b
        .req
        .mode
        .as_deref()
        .map_or("auto".to_owned(), |m| js_trim(m).to_lowercase());
    if mode == "quick" {
        check_target(b, &Branch::None)?;
        // ③：quick task（全局，不随范围恢复回退）；op_id 让重试拿到同一个 Q 键（03 C-11）。
        let title = b
            .req
            .title
            .as_deref()
            .map(js_trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("未命名临时任务");
        let quick =
            crate::quick::create_tx(tx, title, "", None, b.req.cwd.as_deref(), &b.agent, at)?;
        let result =
            json!({ "scope": "quick", "quick": quick, "session": null, "outcome": "QUICK" });
        let receipt_id = match &b.op_id {
            Some(op) => {
                let input =
                    begin_fp(b, Family::CanonV2).ok_or_else(|| internal("canon-v2 begin"))?;
                receipts::insert(
                    tx,
                    &NewReceipt {
                        scope: &ReceiptScope::global(),
                        ns: None,
                        call: Some(call),
                        op_id: op,
                        operation: BEGIN_OPERATION,
                        fingerprint: &fp::canon_v2(&input),
                        receipt_json: &result.to_string(),
                        author_agent: Some(&b.agent),
                        author_session: None,
                        actor_session_id: None,
                        scope_generation: None,
                        created_at: at,
                    },
                )
                .map_err(db)?
            }
            None => 0,
        };
        return Ok(Unmatched::Done(Written {
            result,
            replayed: false,
            receipt_id,
            rebound_to: None,
        }));
    }
    if !(b.req.allow_project_create && mode == "project") {
        claim_synced_first(tx, b)?;
    }
    if !b.req.allow_project_create {
        check_target(b, &Branch::None)?;
        // ⑤：报错，不写任何东西（R11 P1-5：auto 不再静默建 quick）。
        return Err(with_begin_next(
            DomainError::new(
                ErrorCode::PROJECT_REQUIRED,
                "没有认出项目：在仓库里首次使用时 begin 加 allow_project_create:true，或者带 project 指明项目",
            ),
            b,
        ));
    }
    // ④：在同一个写事务里建项目，之后照常建 session。
    check_target(b, &Branch::Create)?;
    let canonical = b
        .req
        .selector
        .canonical_path
        .clone()
        .or_else(|| b.req.cwd.clone())
        .map(|c| js_trim(&c).to_owned())
        .filter(|c| !c.is_empty());
    // 项目名用目录名：`title` 是这一次会话的标题（「修复登录页」），拿来当项目名就成了一次性的任务名
    // （ATM-T-1316）。没有目录时才退回标题。用户可以在项目页改名。
    let name = canonical
        .as_deref()
        .and_then(basename)
        .map(str::to_owned)
        .or_else(|| {
            b.req
                .title
                .as_deref()
                .map(js_trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "未命名项目".to_owned());
    let name = clip_utf16(&name, 200);
    let path = canonical.map(|c| crate::project::PathInfo {
        canonical_path: c,
        git_common_dir: b.req.selector.git_common_dir.clone(),
    });
    let spec = crate::project::spec(&crate::project::CreateProjectRequest {
        path,
        creation_reason: b.req.creation_reason.clone(),
        signals: b.req.signals.clone(),
        ..crate::project::CreateProjectRequest::new(name)
    })?;
    let created = crate::project::create_tx(tx, &spec, &b.agent, at)?;
    Ok(Unmatched::Created(created, spec.path))
}

/// 自动起的名字截到 `max` 个 UTF-16 单元（与项目名的长度规则一致），不切开字符：目录名太长不该让开工失败。
fn clip_utf16(s: &str, max: usize) -> String {
    let mut used = 0;
    s.chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= max
        })
        .collect()
}

fn with_begin_next(e: DomainError, b: &Begin) -> DomainError {
    e.detail(
        "next",
        json!({ "operation": "begin", "agent_id": b.agent, "cwd": b.req.cwd, "allow_project_create": true }),
    )
}

// ---------- end（02 §2.6；S-013～S-015、S-021；00 02 C-06；03 C-04）----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Paused,
    Blocked,
    Cancelled,
    Error,
    Retired,
}

impl Outcome {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match js_trim(text).to_lowercase().as_str() {
            "completed" => Outcome::Completed,
            "paused" => Outcome::Paused,
            "blocked" => Outcome::Blocked,
            "cancelled" => Outcome::Cancelled,
            "error" => Outcome::Error,
            "retired" => Outcome::Retired,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Completed => "completed",
            Outcome::Paused => "paused",
            Outcome::Blocked => "blocked",
            Outcome::Cancelled => "cancelled",
            Outcome::Error => "error",
            Outcome::Retired => "retired",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EndRequest {
    pub outcome: Outcome,
    pub summary: String,
    pub next: Vec<String>,
    /// 缺省 true。
    pub release_claims: bool,
    pub retirement_reason: Option<String>,
    /// 非 REPLAY 时在同一事务里先写 git 上下文（02 §2.6 第 2 步）。
    pub git: Option<GitContext>,
}

fn end_fp(r: &EndRequest, family: Family) -> Option<JsValue> {
    let next: Vec<Value> = r.next.iter().map(|n| json!(js_trim(n))).collect();
    let v = match family {
        Family::CanonV2 => json!({
            "outcome": r.outcome.as_str(),
            "summary": js_trim(&r.summary),
            "next": next,
            "release_claims": r.release_claims,
            "retirement_reason": nullable(r.retirement_reason.as_deref()),
        }),
        Family::KernelV1 => {
            let mut m = Map::new();
            m.insert("outcome".into(), json!(r.outcome.as_str()));
            m.insert("summary".into(), json!(js_trim(&r.summary)));
            m.insert("next".into(), Value::Array(next));
            m.insert("releaseClaims".into(), json!(r.release_claims));
            if let Some(reason) = &r.retirement_reason {
                m.insert("retirementReason".into(), json!(js_trim(reason)));
            }
            Value::Object(m)
        }
        Family::KnowledgeV1 => return None,
    };
    Some(JsValue::from_json(&v))
}

fn validate_end(r: &EndRequest) -> Result<(), DomainError> {
    let summary = js_trim(&r.summary);
    if summary.is_empty() || utf16_len(summary) > 500 {
        return Err(invalid("summary", "summary 必须是 1 至 500 个字符"));
    }
    if r.next.len() > 20 {
        return Err(invalid("next", "next 最多 20 条"));
    }
    for n in &r.next {
        bounded("next", Some(n), 500)?;
    }
    bounded("retirement_reason", r.retirement_reason.as_deref(), 500)
}

/// 收工时没写下一步，交接里填的那句：等于没说。
pub(crate) const DEFAULT_NEXT: &str = "继续当前任务";

/// 收工的话写成任务的一条进度（ADR-021）：交接只认同一台的同一个目录，另一台看的是进度。
/// 合起来不超过一条进度的长度；放不下时先截总结，下一步更要紧。
pub(crate) fn closing_note(summary: &str, next: &str) -> String {
    use crate::work::assign::{NOTE_CHARS, shorten};
    if next.is_empty() || next == DEFAULT_NEXT {
        return summary.to_owned();
    }
    let next = shorten(next, NOTE_CHARS / 2);
    let summary = shorten(summary, NOTE_CHARS - 5 - next.chars().count());
    format!("{summary}\n下一步：{next}")
}

/// 开着同步时，给还领着、开过工的任务各记一条收工的话。用户搁着的不动：记了就把它叫回来了。
fn tell_the_other_computer(
    tx: &Transaction<'_>,
    ctx: &WriteCtx,
    session: &str,
    note: &str,
    next: &[String],
) -> Result<(), DomainError> {
    if crate::sites::me(tx).map_err(db)?.is_none() {
        return Ok(());
    }
    let mut w = Work::open(tx, ctx)?;
    let open: Vec<String> = tx
        .prepare(&format!(
            "SELECT id FROM work_items w WHERE project_id = ?1 AND claimed_by_session_id = ?2
               AND status NOT IN ('CLAIMED', 'DONE', 'CANCELLED') AND NOT {SHELVED_SQL} ORDER BY local_no"
        ))
        .map_err(db)?
        .query_map([w.project.as_str(), session], |r| r.get(0))
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    for id in open {
        let task = w.load(&id)?;
        let key = w.task_key(&task);
        w.add_progress(
            &task,
            &key,
            &NewProgress {
                summary: note,
                percent: None,
                bucket: None,
                completed: json!([]),
                next: json!(next),
                blocker: None,
                evidence: json!([]),
            },
        )?;
    }
    Ok(())
}

/// 释放 session 持有的领取（end、强制关闭共用；02 §2.6、§2.8；00 02 C-06：CLAIMED 回 READY 时连 assignee 一起清）。
/// 返回释放的任务 `(key, version)`。
fn release(
    tx: &Transaction<'_>,
    project: &str,
    session: &str,
    at: &str,
) -> Result<Vec<Value>, DomainError> {
    let rows: Vec<(String, i64, i64, String)> = tx
        .prepare(
            "SELECT id, local_no, version, status FROM work_items WHERE project_id = ?1 AND claimed_by_session_id = ?2 ORDER BY local_no",
        )
        .map_err(db)?
        .query_map([project, session], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    let keys = crate::keyring::load(tx, project)?;
    let mut released = Vec::with_capacity(rows.len());
    for (id, no, version, status) in rows {
        tx.execute(
            "UPDATE work_items SET
               assignee_agent_id = CASE WHEN status = 'CLAIMED' THEN NULL ELSE assignee_agent_id END,
               phase = CASE WHEN status = 'CLAIMED' THEN 'READY' ELSE phase END,
               status = CASE WHEN status = 'CLAIMED' THEN 'READY' ELSE status END,
               claimed_by_session_id = NULL, claim_lease_until = NULL,
               version = version + 1, updated_at = ?3
             WHERE project_id = ?1 AND id = ?2",
            params![project, id, at],
        )
        .map_err(db)?;
        // CLAIMED 回到 READY；其余状态不变，只是没人领了（ATM-T-1191：调用方据此知道哪些成了无主任务）。
        let after = if status == "CLAIMED" {
            "READY"
        } else {
            status.as_str()
        };
        released.push(json!({ "key": keys.task(no), "version": version + 1, "status": after }));
    }
    Ok(released)
}

/// 这个 session 是别的电脑同步过来的（`origin_site` 非空）。
pub(crate) fn is_remote(
    tx: &rusqlite::Connection,
    project: &str,
    session: &str,
) -> Result<bool, DomainError> {
    Ok(tx
        .query_row(
            "SELECT origin_site IS NOT NULL FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
            [project, session],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)?
        .unwrap_or(false))
}

/// 关闭 session 的公共部分：状态、关闭原因、它领过的任务的 `last_session_closed_at`。
fn close(
    tx: &Transaction<'_>,
    project: &str,
    session: &str,
    reason: &str,
    retirement: Option<&str>,
    at: &str,
) -> Result<(), DomainError> {
    // 只关本机的 session：别的电脑同步过来的由它自己的电脑关。先明确拒绝（第一道），不能装作关上了
    // （评审 min-r2 R2-5、min-r3 R3-1）；新入口漏了这一步时，远端会话守卫让下面的 UPDATE 中止（最后一道）。
    if is_remote(tx, project, session)? {
        return Err(crate::write::remote_session(Some(session)));
    }
    tx.execute(
        "UPDATE agent_sessions SET connection_state = 'CLOSED', work_state = 'IDLE', current_work_item_id = NULL,
           heartbeat_at = ?3, updated_at = ?3, closed_at = COALESCE(closed_at, ?3), close_reason = ?4,
           retirement_reason = ?5, version = version + 1
         WHERE project_id = ?1 AND id = ?2",
        params![project, session, at, reason, retirement],
    )
    .map_err(db)?;
    tx.execute(
        "UPDATE work_items SET last_session_closed_at = ?3 WHERE project_id = ?1 AND claimed_by_session_id = ?2",
        params![project, session, at],
    )
    .map_err(db)?;
    Ok(())
}

/// S-022：available 时取新值，否则保留旧值；`git_available`、`git_error` 总取新值；无变化不写。返回是否写了。
pub(crate) fn apply_git(
    tx: &Transaction<'_>,
    project: &str,
    session: &str,
    g: &GitContext,
    at: &str,
) -> Result<bool, DomainError> {
    let tri = |v: Option<bool>| v.map(i64::from);
    let changed = tx
        .execute(
            "UPDATE agent_sessions SET
               git_branch = CASE WHEN ?3 THEN ?4 ELSE git_branch END,
               git_head = CASE WHEN ?3 THEN ?5 ELSE git_head END,
               git_repo_root = CASE WHEN ?3 THEN ?6 ELSE git_repo_root END,
               worktree_root = CASE WHEN ?3 THEN ?7 ELSE worktree_root END,
               git_common_dir = CASE WHEN ?3 THEN ?8 ELSE git_common_dir END,
               git_is_linked_worktree = CASE WHEN ?3 THEN ?9 ELSE git_is_linked_worktree END,
               git_detached = CASE WHEN ?3 THEN ?10 ELSE git_detached END,
               git_dirty = CASE WHEN ?3 THEN ?11 ELSE git_dirty END,
               git_available = ?12, git_error = ?13, version = version + 1, updated_at = ?14
             WHERE project_id = ?1 AND id = ?2 AND NOT (
               (NOT ?3 OR (git_branch IS ?4 AND git_head IS ?5 AND git_repo_root IS ?6 AND worktree_root IS ?7
                 AND git_common_dir IS ?8 AND git_is_linked_worktree IS ?9 AND git_detached IS ?10 AND git_dirty IS ?11))
               AND git_available = ?12 AND git_error IS ?13)",
            params![
                project,
                session,
                g.available,
                g.branch,
                g.head,
                g.repo_root,
                g.worktree_root,
                g.common_dir,
                tri(g.is_linked_worktree),
                tri(g.detached),
                tri(g.dirty),
                i64::from(g.available),
                g.error,
                at
            ],
        )
        .map_err(db)?;
    Ok(changed > 0)
}

#[allow(clippy::too_many_arguments)]
fn system_event(
    tx: &Transaction<'_>,
    project: &str,
    kind: &str,
    actor: (&str, &str),
    session: &str,
    payload: &Value,
    op_id: Option<&str>,
    at: &str,
) -> Result<i64, DomainError> {
    store_events::append_event(
        tx,
        &NewEvent {
            project_id: project,
            kind,
            actor_type: actor.0,
            actor_id: actor.1,
            session_id: if actor.0 == "AGENT" {
                Some(session)
            } else {
                None
            },
            aggregate_type: "SESSION",
            aggregate_id: session,
            correlation_id: None,
            op_id,
            payload_json: &payload.to_string(),
            at,
        },
    )
    .map(|a| a.seq)
    .map_err(|e| internal(format!("{e:?}")))
}

fn project_code(tx: &Transaction<'_>, project: &str) -> Result<String, DomainError> {
    tx.query_row("SELECT code FROM projects WHERE id = ?1", [project], |r| {
        r.get(0)
    })
    .map_err(db)
}

/// 03 C-04：Agent 只能结束自己谱系里的 session。「自己」按连接组身份（A4 的 `X-ATM-Client`）认：
/// 谱系里有 session 记着连接组身份时，调用方的连接组必须是其中之一；谱系里谁都没记（直连客户端开的、
/// 或 2.x 迁移来的）时无从分辨，照 2.x 放行。结束别人的 session 走 User 的强制关闭。
fn end_owned(tx: &Transaction<'_>, ctx: &WriteCtx, group: Option<&str>) -> Result<(), DomainError> {
    let Some(session) = ctx.actor.session.as_deref() else {
        return Ok(());
    };
    let project = ctx.scope.id.as_str();
    let members = crate::lineage::lineage(tx, project, session).map_err(db)?;
    let mut owners = Vec::new();
    for m in &members {
        let identity: Option<String> = tx
            .query_row(
                "SELECT client_identity FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
                [project, m.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?
            .flatten();
        owners.extend(identity);
    }
    if owners.is_empty() || group.is_some_and(|g| owners.iter().any(|o| o == g)) {
        return Ok(());
    }
    Err(DomainError::new(
        ErrorCode::USER_AUTHORIZATION_REQUIRED,
        format!("session {session} 不是这个连接开的：Agent 只能结束自己谱系里的 session，结束别人的 session 请用户在界面里强制关闭"),
    )
    .detail("session_id", session)
    .detail("principal", "AGENT")
    .detail(
        "where",
        Capability::SessionForceClose.user_entry().unwrap_or("ATM 桌面端"),
    )
    .detail("next_step", atm_domain::capability::USER_NEXT_STEP))
}

/// ATM-T-1191：说 completed 就不能还攥着在做的任务。
///
/// 只拦 IN_PROGRESS / VERIFYING：BLOCKED、WAITING_* 已经写明了卡在哪、在等什么，是交代过的去向；
/// 只占住还没开工的 CLAIMED 释放时会退回 READY，本来就不会变成没人管的任务。
/// 范围是本 session 与它 lineage 里的祖先——brief 的 `own` 也是这么算的。
fn unfinished_guard(tx: &Transaction<'_>, project: &str, session: &str) -> Result<(), DomainError> {
    let mut members = crate::lineage::lineage(tx, project, session).map_err(db)?;
    if !members.iter().any(|m| m == session) {
        members.push(session.to_owned());
    }
    let sql = format!(
        "SELECT local_no, status, version FROM work_items WHERE project_id = ? AND claimed_by_session_id IN ({})
           AND status IN ('IN_PROGRESS', 'VERIFYING') ORDER BY local_no",
        vec!["?"; members.len()].join(", ")
    );
    let mut args: Vec<&dyn rusqlite::ToSql> = vec![&project];
    args.extend(members.iter().map(|m| m as &dyn rusqlite::ToSql));
    let keys = crate::keyring::load(tx, project)?;
    let items: Vec<Value> = tx
        .prepare(&sql)
        .map_err(db)?
        .query_map(args.as_slice(), |r| {
            Ok(json!({
                "task_key": keys.task(r.get(0)?),
                "status": r.get::<_, String>(1)?,
                "version": r.get::<_, i64>(2)?,
            }))
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    if items.is_empty() {
        return Ok(());
    }
    let keys: Vec<&str> = items
        .iter()
        .filter_map(|i| i["task_key"].as_str())
        .collect();
    Err(DomainError::new(
        ErrorCode::UNFINISHED_CLAIMS,
        format!(
            "手上还有没结束的任务：{}。做完的先 complete（带证据）；没做完就用 outcome:\"paused\" 结束，会给每个写交接",
            keys.join("、")
        ),
    )
    .detail("session_id", session)
    .detail("items", Value::Array(items)))
}

fn end_action(tx: &Transaction<'_>, ctx: &WriteCtx, r: &EndRequest) -> Result<Value, DomainError> {
    let project = ctx.scope.id.as_str();
    let session = ctx
        .actor
        .session
        .clone()
        .ok_or_else(|| DomainError::new(ErrorCode::SESSION_REQUIRED, "atm_end 需要 session"))?;
    let at = ctx.now.to_string();
    // 项目必须存在（与原来一样在这里报出）。
    project_code(tx, project)?;
    if r.outcome == Outcome::Completed {
        unfinished_guard(tx, project, &session)?;
    }
    if let Some(g) = &r.git {
        apply_git(tx, project, &session, g, &at)?;
    }
    let pause = matches!(r.outcome, Outcome::Paused | Outcome::Retired);
    let next: Vec<String> = r.next.iter().map(|n| js_trim(n).to_owned()).collect();
    // S-013：paused / retired 给未完成的领取写交接，与 release_claims 互相独立。
    let mut handoffs = 0;
    let mut code_left = None;
    if pause {
        let next_action = next.first().map_or(DEFAULT_NEXT, String::as_str);
        let mut note = closing_note(js_trim(&r.summary), next_action);
        // 代码只随 `assign` 走：直接收工、换到另一台接着做时，那台要看得出还有一半在这台上。
        code_left = r.git.as_ref().filter(|g| g.dirty == Some(true)).map(|g| {
            let branch = g.branch.as_deref().unwrap_or("（没有分支）");
            format!(
                "分支 {} 有没提交的改动",
                crate::work::reply::clip(branch, 80)
            )
        });
        if let (Some(code), Some(sites)) = (&code_left, crate::sites::Sites::load(tx).map_err(db)?)
        {
            note += &format!("\n代码：{code}，只在 {} 上", sites.name(sites.me));
        }
        tell_the_other_computer(tx, ctx, &session, &note, &next)?;
        let seq: i64 = tx
            .query_row(
                "SELECT project_seq FROM projects WHERE id = ?1",
                [project],
                |r| r.get(0),
            )
            .map_err(db)?;
        let open: Vec<String> = tx
            .prepare(
                "SELECT id FROM work_items WHERE project_id = ?1 AND claimed_by_session_id = ?2
                   AND status NOT IN ('DONE', 'CANCELLED') ORDER BY local_no",
            )
            .map_err(db)?
            .query_map([project, session.as_str()], |r| r.get(0))
            .map_err(db)?
            .collect::<rusqlite::Result<_>>()
            .map_err(db)?;
        for item in open {
            let id = store_events::ulid(tx).map_err(db)?;
            tx.execute(
                "INSERT INTO handoffs (project_id, id, work_item_id, from_session_id, to_agent_id, summary, next_action,
                   created_at, checkpoint_sequence)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![project, id, item, session, ctx.actor.id, js_trim(&r.summary), next_action, at, seq],
            )
            .map_err(db)?;
            handoffs += 1;
        }
    }
    let released = if r.release_claims {
        release(tx, project, &session, &at)?
    } else {
        Vec::new()
    };
    let (reason, retirement) = if r.outcome == Outcome::Retired {
        let text = r
            .retirement_reason
            .as_deref()
            .map(js_trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("context rotation")
            .to_owned();
        ("EXPLICIT_RETIRE", Some(text))
    } else {
        ("EXPLICIT_END", None)
    };
    close(tx, project, &session, reason, retirement.as_deref(), &at)?;
    let seq = system_event(
        tx,
        project,
        "agent.left",
        ("AGENT", &ctx.actor.id),
        &session,
        &json!({ "outcome": r.outcome.as_str(), "summary": js_trim(&r.summary), "next": next }),
        Some(&ctx.op_id),
        &at,
    )?;
    Ok(json!({
        "session": session,
        "handoffs": handoffs,
        "releasedItems": released,
        "codeLeft": code_left,
        "sequence": seq,
    }))
}

// ---------- 超时扫描（00 02 C-08；R11 P1-3；S-012）----------

/// 扫描策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SweepPolicy {
    /// 没有客户端身份时的超时，毫秒（设置 `recovery.sessionTimeoutMinutes`，默认 5 分钟，夹到 [1, 1440] 分钟；
    /// 2.x 不取整，所以按毫秒存，见 [`Service::stored_sweep_policy`]）。
    pub timeout_ms: i64,
    /// 客户端进程仍存活时的兜底阈值（R11 P1-3：120 分钟）。
    pub alive_fallback_minutes: i64,
}

impl Default for SweepPolicy {
    fn default() -> Self {
        SweepPolicy {
            timeout_ms: 5 * 60_000,
            alive_fallback_minutes: 120,
        }
    }
}

/// 客户端进程是否存活：`Some(true/false)`，查不到为 None（按没有身份处理）。
pub type Liveness<'a> = &'a (dyn Fn(&str) -> Option<bool> + Sync);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// `(project_id, session_id, close_reason)`。
    pub closed: Vec<(String, String, String)>,
}

impl Service {
    /// 按存着的设置得出的扫描策略（00 C-08「超时阈值沿用 2.0」）：`recovery.sessionTimeoutMinutes` 的读法见
    /// [`crate::settings::stored_session_timeout_ms`]。
    pub fn stored_sweep_policy(&self) -> Result<SweepPolicy, DomainError> {
        let timeout_ms = self
            .store()
            .read(|tx| Ok(crate::settings::stored_session_timeout_ms(tx)))
            .map_err(read_error)??;
        Ok(SweepPolicy {
            timeout_ms,
            ..SweepPolicy::default()
        })
    }

    /// 常驻周期扫描（每分钟一次）。只扫 ACTIVE 项目（S-012）。不释放领取。只看本机的 session（`origin_site IS NULL`）：
    /// 别的电脑同步过来的 session 没有本机心跳，由它自己的电脑判定（多台电脑同步评审 min-r1 R1-5）。
    pub fn sweep_sessions(
        &self,
        principal: &Principal,
        policy: SweepPolicy,
        alive: Liveness<'_>,
    ) -> Result<SweepReport, DomainError> {
        capability::require(principal, Capability::SessionRecoverStale)?;
        let at = now();
        let rows: Vec<(String, String, String, Option<String>, String)> = self
            .store()
            .read(|tx| {
                tx.prepare(
                    "SELECT s.project_id, s.id, s.agent_id, s.client_identity, COALESCE(s.heartbeat_at, s.updated_at)
                     FROM agent_sessions s JOIN projects p ON p.id = s.project_id
                     WHERE p.lifecycle = 'ACTIVE' AND s.connection_state = 'ONLINE' AND s.origin_site IS NULL",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(read_error)?;
        let timeout = policy.timeout_ms.clamp(60_000, 1440 * 60_000);
        let mut decided = Vec::new();
        for (project, id, agent, identity, last) in rows {
            let liveness = identity.as_deref().and_then(alive);
            let reason = match liveness {
                Some(false) => Some("CLIENT_EXITED"),
                _ => {
                    let ms = if liveness == Some(true) {
                        policy.alive_fallback_minutes * 60_000
                    } else {
                        timeout
                    };
                    let cutoff = Timestamp::from_millis(at.millis() - ms).to_string();
                    (last < cutoff).then_some("HEARTBEAT_TIMEOUT")
                }
            };
            if let Some(reason) = reason {
                decided.push((project, id, agent, reason, last));
            }
        }
        if decided.is_empty() {
            return Ok(SweepReport::default());
        }
        self.close_sessions(decided, at)
    }

    /// 把判定为客户端退出或心跳超时的 ONLINE session 关闭（周期扫描与 begin 共用）。每一条都先核对读快照之后
    /// 没有被写过、也还没关闭；领取不释放，等接续时转移或按过期接手。
    fn close_sessions(
        &self,
        decided: Vec<(String, String, String, &'static str, String)>,
        at: Timestamp,
    ) -> Result<SweepReport, DomainError> {
        self.store()
            .write(move |tx| {
                let at_iso = at.to_string();
                let mut report = SweepReport::default();
                for (project, id, agent, reason, last) in decided {
                    // 读快照之后被写过（心跳前进了）或已关闭的，跳过。
                    let still: Option<String> = tx
                        .query_row(
                            "SELECT COALESCE(heartbeat_at, updated_at) FROM agent_sessions
                             WHERE project_id = ?1 AND id = ?2 AND connection_state = 'ONLINE' AND origin_site IS NULL",
                            [&project, &id],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(db)?;
                    if still.as_deref() != Some(last.as_str()) {
                        continue;
                    }
                    let retirement = if reason == "CLIENT_EXITED" {
                        "client exited"
                    } else {
                        "heartbeat expired"
                    };
                    tx.execute(
                        "UPDATE agent_sessions SET connection_state = 'CLOSED', work_state = 'IDLE', updated_at = ?3,
                           closed_at = COALESCE(closed_at, ?3), close_reason = ?4, retirement_reason = ?5, version = version + 1
                         WHERE project_id = ?1 AND id = ?2 AND origin_site IS NULL",
                        params![project, id, at_iso, reason, retirement],
                    )
                    .map_err(db)?;
                    tx.execute(
                        "UPDATE work_items SET last_session_closed_at = ?3 WHERE project_id = ?1 AND claimed_by_session_id = ?2",
                        params![project, id, at_iso],
                    )
                    .map_err(db)?;
                    system_event(
                        tx,
                        &project,
                        "agent.recovered_stale",
                        ("SYSTEM", "SYSTEM"),
                        &id,
                        &json!({ "agentId": agent, "claimDisposition": "STALE_TAKEOVER_REQUIRED", "closeReason": reason }),
                        None,
                        &at_iso,
                    )?;
                    report.closed.push((project, id, reason.to_owned()));
                }
                Ok(report)
            })
            .map_err(write_error)
    }

    /// R11 P1-3 第 2 条：客户端进程一退出就关闭它的 session。周期扫描每分钟才看一次；Agent 崩溃后马上重启时，
    /// auto resume 要先看到旧 session 已经按 CLIENT_EXITED 关闭才接得上（否则新 session 写自己领取的任务就是
    /// CLAIM_NOT_OWNED，U-2 W8）。只看同 agent、同 role、同 cwd、带客户端身份的 ONLINE session，本连接组自己的
    /// 不看；存活由 [`Service::with_liveness`] 给的探测判定，没给就什么也不做。客户端还活着的永远不关。
    ///
    /// 这是 begin 之前一个独立的维护事务（与周期扫描同一个动作，幂等）：返回它关掉的 session，begin
    /// 本身随后失败时如实列在错误里——begin 没有提交，但这些关闭已经提交了（peer W4 r1 P1-05）。
    fn close_exited_clients(&self, b: &Begin) -> Result<Vec<String>, DomainError> {
        if !matches!(b.resume(), Resume::Auto) {
            return Ok(Vec::new());
        }
        let Some(alive) = self.liveness.clone() else {
            return Ok(Vec::new());
        };
        let (agent, role, cwd, own) = (
            b.agent.clone(),
            b.role.clone(),
            b.req.cwd.clone(),
            b.client_identity.clone(),
        );
        let rows: Vec<(String, String, String, String)> = self
            .store()
            .read(move |tx| {
                tx.prepare(
                    "SELECT s.project_id, s.id, s.client_identity, COALESCE(s.heartbeat_at, s.updated_at)
                     FROM agent_sessions s JOIN projects p ON p.id = s.project_id
                     WHERE p.lifecycle = 'ACTIVE' AND s.connection_state = 'ONLINE' AND s.origin_site IS NULL
                       AND s.agent_id = ?1 AND s.role = ?2 AND s.cwd IS ?3
                       AND s.client_identity IS NOT NULL AND s.client_identity IS NOT ?4",
                )?
                .query_map(params![agent, role, cwd, own], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(read_error)?;
        let decided: Vec<_> = rows
            .into_iter()
            .filter(|(_, _, identity, _)| alive(identity) == Some(false))
            .map(|(project, id, _, last)| (project, id, b.agent.clone(), "CLIENT_EXITED", last))
            .collect();
        if decided.is_empty() {
            return Ok(Vec::new());
        }
        let report = self.close_sessions(decided, now())?;
        Ok(report.closed.into_iter().map(|(_, id, _)| id).collect())
    }

    /// atm_end（02 §2.6）。心跳超时的旧 session 有唯一在线 successor 时结束的是 successor，没有就 SESSION_CLOSED（S-021）。
    pub fn end_session(
        &self,
        principal: &Principal,
        target: &Target,
        req: EndRequest,
    ) -> Result<Written, DomainError> {
        validate_end(&req)?;
        let group = principal.client_group().map(str::to_owned);
        let fp_req = req.clone();
        let fingerprint: FpInput = Box::new(move |_, family, _: &Author| end_fp(&fp_req, family));
        let written = self.write(
            principal,
            WriteRequest {
                capability: Capability::SessionEnd,
                operation: END_OPERATION,
                op_id: target.op_id.clone(),
                scope: ReceiptScope::project(target.project_id.clone()),
                session: target.session.as_ref().map(|s| SessionRef {
                    project_id: target.project_id.clone(),
                    session_id: s.clone(),
                }),
                actor: None,
                expected_generation: target.expected_generation,
                fingerprint,
                compat_v1: None,
                replay_guard: None,
                prepare: None,
                rebind: Rebind::ExistingOnly,
            },
            move |tx, ctx| {
                end_owned(tx, ctx, group.as_deref())?;
                end_action(tx, ctx, &req)
            },
        )?;
        // atm_end 释放的任务补扫工程指标（2.x session-commands.ts:239）。
        if !written.replayed {
            let released: Vec<String> = written.result["releasedItems"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r["key"].as_str().map(str::to_owned))
                .collect();
            self.metrics_signal(&target.project_id, released, false);
        }
        // 收工之后多半就关机，另一台要能马上接着做。
        self.sync_soon();
        Ok(written)
    }

    /// 强制关闭（USER_ONLY，02 §2.8，S-017）。默认释放领取；已关闭的也照样执行（覆盖 close_reason）。
    pub fn force_close_session(
        &self,
        principal: &Principal,
        target: &Target,
        session: &str,
        release_claims: bool,
    ) -> Result<Written, DomainError> {
        let sid = session.to_owned();
        let fp_sid = sid.clone();
        let fingerprint: FpInput = Box::new(move |_, family, _: &Author| match family {
            Family::CanonV2 => Some(JsValue::from_json(
                &json!({ "session_id": fp_sid, "release_claims": release_claims }),
            )),
            _ => None,
        });
        self.write(
            principal,
            WriteRequest {
                capability: Capability::SessionForceClose,
                operation: FORCE_CLOSE_OPERATION,
                op_id: target.op_id.clone(),
                scope: ReceiptScope::project(target.project_id.clone()),
                session: None,
                actor: None,
                expected_generation: target.expected_generation,
                fingerprint,
                compat_v1: None,
                replay_guard: None,
                prepare: None,
                rebind: Rebind::ExistingOnly,
            },
            move |tx, ctx| {
                let project = ctx.scope.id.as_str();
                let at = ctx.now.to_string();
                let agent: Option<String> = tx
                    .query_row(
                        "SELECT agent_id FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
                        [project, sid.as_str()],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db)?;
                let Some(agent) = agent else {
                    return Err(DomainError::new(
                        ErrorCode::SESSION_NOT_FOUND,
                        format!("项目里没有 session {sid}"),
                    )
                    .detail("session_id", sid.as_str()));
                };
                // 别的电脑的会话：先拒绝，什么都不释放（评审 min-r3 R3-1；结构性的最后一道是远端会话守卫）。
                if is_remote(tx, project, &sid)? {
                    return Err(crate::write::remote_session(Some(&sid)));
                }
                project_code(tx, project)?;
                let released = if release_claims {
                    release(tx, project, &sid, &at)?.len()
                } else {
                    0
                };
                close(
                    tx,
                    project,
                    &sid,
                    "FORCE_CLOSE",
                    Some("closed by user"),
                    &at,
                )?;
                let seq = system_event(
                    tx,
                    project,
                    "agent.force_closed",
                    ("USER", "USER"),
                    &sid,
                    &json!({ "agentId": agent, "releasedClaims": released }),
                    Some(&ctx.op_id),
                    &at,
                )?;
                Ok(json!({ "session": sid, "released": released, "sequence": seq }))
            },
        )
    }

    /// 界面的「刷新 git 上下文」（U25，USER）。无变化不写、不发事件（S-022）。
    pub fn refresh_git_context(
        &self,
        principal: &Principal,
        project: &str,
        session: &str,
        git: GitContext,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::SessionGitRefresh)?;
        let (p, s) = (project.to_owned(), session.to_owned());
        self.store()
            .write(move |tx| store_git(tx, &p, &s, &git))
            .map_err(write_error)
    }

    /// 收工前要不要看一眼仓库：开着同步、手上还有开过工的任务时，是会话的目录。
    pub fn cwd_to_leave(
        &self,
        principal: &Principal,
        project: &str,
        session: &str,
    ) -> Result<Option<String>, DomainError> {
        capability::require(principal, Capability::SessionRead)?;
        self.store()
            .read(|tx| {
                tx.query_row(
                    "SELECT s.cwd FROM agent_sessions s JOIN sync_space sp ON sp.state = 'ACTIVE'
                      WHERE s.project_id = ?1 AND s.id = ?2 AND s.cwd IS NOT NULL AND EXISTS (
                        SELECT 1 FROM work_items w WHERE w.project_id = ?1 AND w.claimed_by_session_id = s.id
                           AND w.status NOT IN ('CLAIMED', 'DONE', 'CANCELLED'))",
                    [project, session],
                    |r| r.get(0),
                )
                .optional()
            })
            .map_err(read_error)
    }

    /// 写入之后刷新写入者自己的 git 上下文：2.x 在进度、verify、complete、end 之后都刷新（02 S-022、
    /// X-05）；00 C-03 只要求重放时不刷新，由调用方判定。只认 Agent 刚刚写成功的那个 session（end 之后它已关闭，照样刷新）：
    /// cwd 从 session 行读，`inspect` 在事务之外跑 git，再按 S-022 写入（无变化不写、不发事件）。
    /// session id 跨项目重名（只可能来自导入）或没有 cwd 时什么都不做。返回是否有变化。
    pub fn refresh_git_after_write(
        &self,
        principal: &Principal,
        session: &str,
        inspect: &dyn Fn(&str) -> GitContext,
    ) -> Result<bool, DomainError> {
        if principal.kind() != atm_domain::principal::PrincipalKind::Agent {
            return Ok(false);
        }
        capability::require(principal, Capability::SessionRead)?;
        let s = session.trim().to_owned();
        let found: Vec<(String, Option<String>)> = {
            let s = s.clone();
            self.store()
                .read(move |tx| {
                    tx.prepare("SELECT project_id, cwd FROM agent_sessions WHERE id = ?1")?
                        .query_map([&s], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect()
                })
                .map_err(read_error)?
        };
        let [(project, Some(cwd))] = found.as_slice() else {
            return Ok(false);
        };
        if cwd.trim().is_empty() {
            return Ok(false);
        }
        let git = inspect(cwd);
        let p = project.clone();
        self.store()
            .write(move |tx| store_git(tx, &p, &s, &git))
            .map(|v| v["updated"] == json!(true))
            .map_err(write_error)
    }
}

/// S-022：available 时用新值、否则保留旧值；没有变化不写、不发事件，有变化发 `agent.git_context.updated`。
fn store_git(
    tx: &Transaction<'_>,
    p: &str,
    s: &str,
    git: &GitContext,
) -> Result<Value, DomainError> {
    let at = now().to_string();
    let agent: Option<String> = tx
        .query_row(
            "SELECT agent_id FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
            [p, s],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)?;
    let Some(agent) = agent else {
        return Err(DomainError::new(
            ErrorCode::SESSION_NOT_FOUND,
            format!("项目里没有 session {s}"),
        )
        .detail("session_id", s));
    };
    // 别的电脑的会话不能用这台电脑的 git 上下文刷新（评审 min-r3 R3-3）。
    if is_remote(tx, p, s)? {
        return Err(crate::write::remote_session(Some(s)));
    }
    if !apply_git(tx, p, s, git, &at)? {
        let seq: i64 = tx
            .query_row("SELECT project_seq FROM projects WHERE id = ?1", [p], |r| {
                r.get(0)
            })
            .map_err(db)?;
        return Ok(json!({ "updated": false, "sequence": seq }));
    }
    let seq = system_event(
        tx,
        p,
        "agent.git_context.updated",
        ("SYSTEM", "SYSTEM"),
        s,
        &json!({
            "agentId": agent, "available": git.available, "branch": git.branch, "head": git.head,
            "worktreeRoot": git.worktree_root, "dirty": git.dirty, "error": git.error,
        }),
        None,
        &at,
    )?;
    Ok(json!({ "updated": true, "sequence": seq }))
}
