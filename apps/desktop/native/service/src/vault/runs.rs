//! 运行授权命令（规格 §5.4、§6.7、§6.8、§6.11；ADR-020 §3.4；WI-03）。
//!
//! 顺序固定（§6.7）：
//! 1. 校验与第 2 步在**同一个写事务**里做：§5.2 八条、追加参数、并发名额（原子计数，名额随运行结束归还）、工作目录
//!    的根；任何一条不过 → 事务回滚、返回错误（另记一条 `REFUSED:` 使用记录）。「每次确认」的授权：插
//!    `WAITING_USER` + `RUN_CONFIRM_ASKED`，追加参数只放在内存里，返回 `WAITING_USER`。
//! 2. 同一事务插（或把等待确认的那一行改成）`STARTING` + `RUN_START`，更新绑定条目的 `last_used_at`，读出绑定条目的
//!    密文。**提交之前没有任何明文离开密钥库。**
//! 3. 解密绑定条目；有 `file` 绑定时排他新建私有目录（受保护 ACL）并逐个写文件，失败 → 删目录 → `FAILED(DIR_*)`。
//! 4. 环境（§6.11）与工作目录钉住（失败 → `FAILED(CWD)`）。
//! 5. 创建即入 Job、挂起创建（`atm_vault::runner`；失败 → `FAILED(JOB / CREATE_PROCESS)`）。
//! 6. 出生标识写进 `RUNNING`（失败 → 结束 Job、删目录、`FAILED(BIRTH_RECORD)`）。
//! 7. 恢复主线程；第 8～9 步交给监视线程（[`atm_vault::runner::supervise`]）：读管道经遮罩器进输出环，等退出 / 超时
//!    / 取消，主进程退出后至多再等 `PIPE_GRACE` 让后代释放管道，然后结束整个 Job；删私有目录，写终态与 `RUN_END`。
//!
//! 第 2～7 步在调用方线程同步做；失败写 `FAILED` 并返回这个运行。宿主启动时 [`Service::vault_recover_runs`] 把上一个
//! 宿主留下的 `WAITING_USER / STARTING / RUNNING` 改成 `INTERRUPTED` 并删目录（上一个宿主的 Job 已随进程关闭，其中的
//! 进程都已结束）；`vault.cleanup` 每小时重试 `REMOVE_FAILED` 的目录。
//!
//! 状态、输出、取消与回收在 [`super::run_views`]。

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::{Principal, PrincipalKind};
use atm_domain::time::Timestamp;
use atm_vault::digest::Binding;
use atm_vault::limits::{
    CONFIRM_WAIT_S, OUTPUT_KEEP_S, OUTPUT_RING, PIPE_GRACE_S, RUN_CONCURRENCY, RUN_DIR,
};
use atm_vault::local::open_item;
use atm_vault::mask::Patterns;
use atm_vault::program;
use atm_vault::ring::Ring;
use atm_vault::runner::{self, EnvBlock, Fault, Launch, Limits};
use atm_vault::secret::SecretBytes;
use rusqlite::{OptionalExtension, Transaction, params};

use super::allowed::{self, Allowed};
use super::audit::{self, Action, Extra, Outcome};
use super::grants::{self, Grant};
use super::items::{Current, current};
use super::keys::require_keys;
use super::{Keys, Vault, check_invariants, lock, store_failed};
use crate::project::write_error;
use crate::write::Service;

/// 运行器用到的宿主环境（宿主启动时取一次）与测试注入的故障。
#[derive(Clone, Debug)]
pub struct RunEnv {
    pub path: Option<OsString>,
    pub pathext: Option<OsString>,
    /// `GetSystemDirectoryW()`。
    pub system_dir: PathBuf,
    /// 子进程环境的底子；传下去之前去掉派单的清理清单（§6.11）。
    pub host_env: Vec<(OsString, OsString)>,
    /// 主进程退出后等后代释放管道的时长（`PIPE_GRACE`；测试可缩短）。
    pub pipe_grace: Duration,
    pub faults: Faults,
}

impl RunEnv {
    pub fn from_host() -> Self {
        Self {
            path: std::env::var_os("PATH"),
            pathext: std::env::var_os("PATHEXT"),
            system_dir: runner::system_dir().unwrap_or_default(),
            host_env: std::env::vars_os().collect(),
            pipe_grace: Duration::from_secs(u64::from(PIPE_GRACE_S)),
            faults: Faults::default(),
        }
    }

    pub(crate) fn lookup(&self) -> grants::HostLookup {
        grants::HostLookup {
            path: self.path.clone(),
            pathext: self.pathext.clone(),
            system_dir: self.system_dir.clone(),
        }
    }
}

/// 测试注入的故障（生产里全是默认值）。`crash_after` 模拟宿主在某一步之后被杀：就地返回，不做任何收尾（Job 句柄
/// 随之关闭，与宿主进程退出时一样），留给 [`Service::vault_recover_runs`]。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    pub job_list: bool,
    pub create_process: bool,
    pub birth_record: bool,
    pub dir_acl: bool,
    pub crash_after: Option<CrashPoint>,
}

/// 模拟崩溃的位置（§6.7 宿主启动时的回收表）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashPoint {
    /// 第 2 步提交之后（`STARTING`、目录 `PLANNED` 或 `NONE`）。
    Committed,
    /// 第 3 步之后（目录 `PRESENT`，文件已写）。
    DirPresent,
    /// 第 5 步之后（进程已挂起创建在 Job 里）。
    Spawned,
    /// 第 6 步之后（`RUNNING` 已提交，还没恢复主线程）。
    Running,
}

/// 运行的公开视图（§8.1 `run` / `status` 的字段；`state` 是 §5.4 的大写状态名，适配层转小写）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunView {
    pub run_id: String,
    pub state: String,
    pub fail_reason: Option<String>,
    pub exit_code: Option<i64>,
    pub output: String,
    /// 本次文本的起点偏移。
    pub from: u64,
    pub next: u64,
    pub dropped: u64,
    pub truncated: bool,
    /// 运行结束满 `OUTPUT_KEEP`（或宿主重启过），缓冲已释放。
    pub released: bool,
}

impl RunView {
    pub(crate) fn of(run_id: &str, state: &str, fail_reason: Option<&str>) -> Self {
        RunView {
            run_id: run_id.to_owned(),
            state: state.to_owned(),
            fail_reason: fail_reason.map(str::to_owned),
            ..RunView::default()
        }
    }
}

/// `run` 的输入。
#[derive(Clone, Debug, Default)]
pub struct RunInput {
    pub project_id: String,
    /// 授权命令名。
    pub command: String,
    /// 发起会话（Agent 必填；User 不带）。
    pub session: Option<String>,
    /// 追加参数（只对允许的直接启动授权；只放在内存里，库里只记个数）。
    pub extra_args: Vec<String>,
}

/// 用户对「每次确认」的回答。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Run,
    Deny,
}

// ---------------------------------------------------------------------------------------------------------------
// 进程内的运行表

/// 一个本宿主起的运行：输出环与取消事件。
pub(crate) struct Live {
    pub(crate) out: Mutex<Out>,
    pub(crate) cancel: runner::Event,
}

pub(crate) struct Out {
    pub(crate) ring: Ring,
    /// 监视线程收尾的时刻；满 `OUTPUT_KEEP` 后释放缓冲。
    pub(crate) ended: Option<Instant>,
}

/// `Vault` 里的运行器状态。
#[derive(Default)]
pub(crate) struct Runs {
    env: Mutex<Option<Arc<RunEnv>>>,
    live: Mutex<HashMap<String, Arc<Live>>>,
    /// 「每次确认」的追加参数：只放在内存里（§6.7 第 1 步）。
    pub(crate) confirm_args: Mutex<HashMap<String, Vec<String>>>,
    active: AtomicUsize,
    /// 输出与状态的变化：等待者被唤醒后自己重看条件。
    tick: Mutex<u64>,
    changed: Condvar,
}

impl Runs {
    pub(crate) fn notify(&self) {
        *lock(&self.tick) += 1;
        self.changed.notify_all();
    }

    /// 等到 `ready()` 成立或 `until`。
    pub(crate) fn wait_until(&self, until: Instant, mut ready: impl FnMut() -> bool) {
        let mut tick = lock(&self.tick);
        loop {
            if ready() {
                return;
            }
            let now = Instant::now();
            if now >= until {
                return;
            }
            tick = self
                .changed
                .wait_timeout(tick, (until - now).min(Duration::from_millis(250)))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// 本宿主的运行（结束满 `OUTPUT_KEEP` 的顺手释放）。
    pub(crate) fn live(&self, run_id: &str) -> Option<Arc<Live>> {
        let mut live = lock(&self.live);
        let keep = Duration::from_secs(u64::from(OUTPUT_KEEP_S));
        live.retain(|_, l| lock(&l.out).ended.is_none_or(|t| t.elapsed() < keep));
        live.get(run_id).cloned()
    }
}

/// 一个并发名额：随运行结束（或失败）归还。
struct Slot(Arc<Vault>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.runs.active.fetch_sub(1, Ordering::SeqCst);
    }
}

fn reserve(vault: &Arc<Vault>) -> Result<Slot, DomainError> {
    let active = &vault.runs.active;
    let mut cur = active.load(Ordering::SeqCst);
    loop {
        if cur >= RUN_CONCURRENCY {
            return Err(allowed::error(
                ErrorCode::SECRET_RUN_LIMIT,
                "同时运行的授权命令已到上限，请等其中一个结束再试",
                None,
                vec![("limit", Allowed::count(RUN_CONCURRENCY as i64))],
            ));
        }
        match active.compare_exchange(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return Ok(Slot(vault.clone())),
            Err(now) => cur = now,
        }
    }
}

impl Vault {
    /// 换掉运行器的宿主环境（宿主启动时可以不调，第一次用到时取当前进程的环境）。
    pub fn with_run_env(self, env: RunEnv) -> Self {
        *lock(&self.runs.env) = Some(Arc::new(env));
        self
    }

    /// 测试用：换掉环境与故障注入（只影响之后开始的运行）。
    #[doc(hidden)]
    pub fn set_run_env(&self, env: RunEnv) {
        *lock(&self.runs.env) = Some(Arc::new(env));
    }

    pub(crate) fn run_env(&self) -> Arc<RunEnv> {
        lock(&self.runs.env)
            .get_or_insert_with(|| Arc::new(RunEnv::from_host()))
            .clone()
    }

    /// `<数据目录>/vault/run/`（§1 `RUN_DIR`）。
    pub(crate) fn run_root(&self) -> PathBuf {
        let keyring = self.keyring_path();
        keyring
            .parent()
            .map_or_else(|| PathBuf::from(RUN_DIR), |d| d.join(RUN_DIR))
    }

    /// 测试与诊断：本宿主占着并发名额的运行个数（含收尾中）。
    #[doc(hidden)]
    pub fn active_runs(&self) -> usize {
        self.runs.active.load(Ordering::SeqCst)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// 错误

pub(crate) fn invalid(reason: &'static str) -> DomainError {
    allowed::error(
        ErrorCode::INVALID_ARGUMENT,
        "运行授权命令的参数不合格",
        Some(reason),
        Vec::new(),
    )
}

pub(crate) fn run_not_found() -> DomainError {
    allowed::error(
        ErrorCode::SECRET_RUN_NOT_FOUND,
        "没有这个运行，或它不是这个会话发起的",
        None,
        Vec::new(),
    )
}

fn session_required() -> DomainError {
    allowed::error(
        ErrorCode::SESSION_REQUIRED,
        "运行授权命令需要 session：先调用 atm_begin，再带上返回的 session",
        None,
        Vec::new(),
    )
}

fn session_not_found() -> DomainError {
    allowed::error(
        ErrorCode::SESSION_NOT_FOUND,
        "这个项目里没有这个 session",
        None,
        Vec::new(),
    )
}

fn path_unbound() -> DomainError {
    allowed::error(
        ErrorCode::PROJECT_PATH_UNBOUND,
        "项目没有绑定任何路径，授权命令不知道在哪里运行；请用户先在 ATM 里给项目绑定路径",
        None,
        Vec::new(),
    )
}

fn simulated_crash() -> DomainError {
    allowed::error(
        ErrorCode::INTERNAL_ERROR,
        "测试注入：模拟宿主在这一步之后退出",
        Some("SIMULATED_CRASH"),
        Vec::new(),
    )
}

/// 写入防线检查追加参数（§6.9 检查点，「密钥库自己的申请理由、`argv` 与追加参数」）。**桩：WI-04 接入**，
/// 现在一律通过。
fn guard_extra_args(_: &[String]) -> Result<(), DomainError> {
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// 第 1～2 步：一个写事务

/// 发起会话（库里的一行）。
struct Caller {
    session: Option<String>,
    agent_id: Option<String>,
    cwd: Option<String>,
    closed: bool,
}

fn caller(
    tx: &Transaction<'_>,
    project_id: &str,
    session: Option<&str>,
) -> Result<Caller, DomainError> {
    let Some(session) = session else {
        return Ok(Caller {
            session: None,
            agent_id: None,
            cwd: None,
            closed: false,
        });
    };
    let row: Option<(String, Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT agent_id, cwd, closed_at FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
            params![project_id, session],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(store_failed)?;
    let (agent_id, cwd, closed_at) = row.ok_or_else(session_not_found)?;
    Ok(Caller {
        session: Some(session.to_owned()),
        agent_id: Some(agent_id),
        cwd,
        closed: closed_at.is_some(),
    })
}

/// 工作目录的根（§6.11）：发起会话 `cwd` 所在的、属于该项目的 `project_paths` 行（按 `path_key` 前缀，取最长）；
/// 没有 → 主路径；都没有 → `PROJECT_PATH_UNBOUND`。
fn root(tx: &Transaction<'_>, project_id: &str, cwd: Option<&str>) -> Result<PathBuf, DomainError> {
    let rows: Vec<(String, String, bool)> = tx
        .prepare(
            "SELECT path_key, canonical_path, is_primary FROM project_paths WHERE project_id = ?1",
        )
        .and_then(|mut st| {
            st.query_map([project_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0))
            })?
            .collect::<rusqlite::Result<_>>()
        })
        .map_err(store_failed)?;
    if let Some(cwd) = cwd {
        let key = atm_store::paths::path_key(cwd);
        let inside = |pk: &str| {
            key == pk
                || key
                    .strip_prefix(pk)
                    .is_some_and(|rest| rest.starts_with(['\\', '/']) || pk.ends_with(['\\', '/']))
        };
        if let Some((_, path, _)) = rows
            .iter()
            .filter(|(pk, _, _)| inside(pk))
            .max_by_key(|(pk, _, _)| pk.len())
        {
            return Ok(PathBuf::from(path));
        }
    }
    rows.iter()
        .find(|(_, _, primary)| *primary)
        .map(|(_, path, _)| PathBuf::from(path))
        .ok_or_else(path_unbound)
}

/// 一行运行。
#[derive(Clone, Debug)]
pub(crate) struct RunRow {
    pub(crate) id: String,
    pub(crate) grant_id: String,
    pub(crate) grant_digest: String,
    pub(crate) project_id: String,
    pub(crate) session_id: Option<String>,
    pub(crate) agent_id: Option<String>,
    pub(crate) state: String,
    pub(crate) fail_reason: Option<String>,
    pub(crate) exit_code: Option<i64>,
    pub(crate) out_bytes: i64,
    pub(crate) extra_args: i64,
    pub(crate) created_at: String,
}

pub(crate) const RUN_COLUMNS: &str =
    "id, grant_id, grant_digest, project_id, session_id, agent_id, state, fail_reason,
     exit_code, out_bytes, extra_args, created_at";

pub(crate) fn run_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RunRow> {
    Ok(RunRow {
        id: r.get(0)?,
        grant_id: r.get(1)?,
        grant_digest: r.get(2)?,
        project_id: r.get(3)?,
        session_id: r.get(4)?,
        agent_id: r.get(5)?,
        state: r.get(6)?,
        fail_reason: r.get(7)?,
        exit_code: r.get(8)?,
        out_bytes: r.get(9)?,
        extra_args: r.get(10)?,
        created_at: r.get(11)?,
    })
}

pub(crate) fn run_by_id(tx: &Transaction<'_>, id: &str) -> Result<Option<RunRow>, DomainError> {
    tx.query_row(
        &format!("SELECT {RUN_COLUMNS} FROM vault_runs WHERE id = ?1"),
        [id],
        run_row,
    )
    .optional()
    .map_err(store_failed)
}

impl RunRow {
    /// 这一行的使用记录附加字段（§6.14 允许字段）。
    pub(crate) fn extra(&self) -> Extra<'_> {
        Extra {
            project_id: None,
            item_ids: &[],
            grant: Some((&self.grant_id, &self.grant_digest)),
            run_id: Some(&self.id),
            extra_args: Some(self.extra_args.max(0) as usize),
            agent_id: self.agent_id.as_deref(),
            session_id: self.session_id.as_deref(),
        }
    }
}

/// 第 1～2 步做到哪里。
enum Begun {
    /// 「每次确认」：插了 `WAITING_USER`；追加参数交回调用方放进内存。
    Waiting(String, Vec<String>),
    /// 确认时被拒（用户拒绝、超时、授权变了）：`DENIED` 已写。
    Denied(String, Option<&'static str>),
    Starting(Box<Starting>),
}

/// 第 2 步提交之后，第 3 步要的东西。
struct Starting {
    ids: AuditIds,
    grant: Grant,
    root: PathBuf,
    dir: Option<PathBuf>,
    /// 绑定（按定义的顺序）与它的条目（名字、密文）。
    sealed: Vec<(Binding, Current)>,
    extra_args: Vec<String>,
    slot: Slot,
}

/// 选哪条授权：新运行按名字，确认按运行行。
enum Target {
    New {
        project_id: String,
        command: String,
        session: Option<String>,
        extra_args: Vec<String>,
    },
    Confirm {
        run_id: String,
        decision: Decision,
        grant_version: i64,
        extra_args: Vec<String>,
    },
}

struct BeginCtx {
    target: Target,
    who: &'static str,
    now: Timestamp,
    run_root: PathBuf,
}

fn has_file(grant: &Grant) -> bool {
    grant.def.bindings.iter().any(|b| b.as_ == "file")
}

fn path_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

pub(crate) fn confirm_expired(created_at: &str, now: Timestamp) -> bool {
    Timestamp::parse(created_at).is_none_or(|t| now.0 - t.0 >= i64::from(CONFIRM_WAIT_S) * 1_000)
}

/// 第 2 步的后半：绑定条目的 `last_used_at`（只改它，不推进版本），并读出密文（第 3 步在事务外解密）。
fn touch_and_read(
    tx: &Transaction<'_>,
    grant: &Grant,
    now: &str,
) -> Result<Vec<(Binding, Current)>, DomainError> {
    let mut out = Vec::new();
    for b in &grant.def.bindings {
        tx.execute(
            "UPDATE vault_items SET last_used_at = ?2 WHERE id = ?1",
            params![b.item, now],
        )
        .map_err(store_failed)?;
        let item = current(tx, &b.item)?.ok_or_else(|| grants::refusal("MISSING_ITEM", None))?;
        out.push((b.clone(), item));
    }
    Ok(out)
}

/// 第 1 步的检查（§5.2 八条；之后追加参数、写入防线、并发名额、工作目录的根）。返回发起会话、名额与根。
#[allow(clippy::too_many_arguments)]
fn step1(
    tx: &Transaction<'_>,
    vault: &Arc<Vault>,
    keys: &Keys,
    grant: &Grant,
    project_id: &str,
    session: Option<&str>,
    extra_args: &[String],
    now: Timestamp,
) -> Result<(Caller, Slot, PathBuf), Result<&'static str, DomainError>> {
    let who = caller(tx, project_id, session).map_err(Err)?;
    let vault_ok = require_keys(tx, vault, keys).is_ok();
    if let Some(status) = grants::check(
        tx,
        grant,
        who.session.as_deref().map(|s| (s, who.closed)),
        vault_ok,
        now,
    )
    .map_err(Err)?
    {
        return Err(Ok(status));
    }
    if !extra_args.is_empty() && !grant.def.allow_extra_args {
        return Err(Err(invalid("EXTRA_ARGS_NOT_ALLOWED")));
    }
    if !program::extra_args_ok(extra_args) {
        return Err(Err(invalid("LIMIT")));
    }
    guard_extra_args(extra_args).map_err(Err)?;
    let slot = reserve(vault).map_err(Err)?;
    let root = root(tx, project_id, who.cwd.as_deref()).map_err(Err)?;
    Ok((who, slot, root))
}

/// 第 2 步：插或改成 `STARTING` + `RUN_START`，读出绑定条目的密文。
#[allow(clippy::too_many_arguments)]
fn step2(
    tx: &Transaction<'_>,
    ctx: &BeginCtx,
    grant: Grant,
    run_id: String,
    who: &Caller,
    slot: Slot,
    root: PathBuf,
    extra_args: Vec<String>,
    insert: bool,
) -> Result<Begun, DomainError> {
    let now = ctx.now.to_string();
    let dir = has_file(&grant).then(|| ctx.run_root.join(&run_id));
    let dir_state = if dir.is_some() { "PLANNED" } else { "NONE" };
    if insert {
        tx.execute(
            "INSERT INTO vault_runs (id, grant_id, grant_digest, project_id, session_id, agent_id, state,
                                     dir_path, dir_state, extra_args, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'STARTING', ?7, ?8, ?9, ?10)",
            params![
                run_id,
                grant.id,
                grant.stored_digest,
                grant.def.project,
                who.session,
                who.agent_id,
                dir.as_deref().map(path_text),
                dir_state,
                extra_args.len() as i64,
                now
            ],
        )
    } else {
        tx.execute(
            "UPDATE vault_runs SET state = 'STARTING', dir_path = ?2, dir_state = ?3 WHERE id = ?1",
            params![run_id, dir.as_deref().map(path_text), dir_state],
        )
    }
    .map_err(store_failed)?;
    let ids = AuditIds {
        grant_id: grant.id.clone(),
        digest: grant.stored_digest.clone(),
        run_id,
        extra_args: extra_args.len(),
        agent_id: who.agent_id.clone(),
        session_id: who.session.clone(),
        who: ctx.who,
    };
    audit::write_with(
        tx,
        ctx.who,
        &now,
        Action::RunStart,
        &ids.extra(),
        Outcome::Ok,
    )
    .map_err(store_failed)?;
    let sealed = touch_and_read(tx, &grant, &now)?;
    Ok(Begun::Starting(Box::new(Starting {
        ids,
        grant,
        root,
        dir,
        sealed,
        extra_args,
        slot,
    })))
}

/// 第 1～2 步（一个写事务）。
fn begin(
    tx: &Transaction<'_>,
    ctx: BeginCtx,
    vault: &Arc<Vault>,
    keys: &Keys,
) -> Result<Begun, DomainError> {
    let now = ctx.now.to_string();
    let begun = match &ctx.target {
        Target::New {
            project_id,
            command,
            session,
            extra_args,
        } => {
            let Some(grant) = grants::by_name(tx, project_id, command)? else {
                let pending: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM vault_requests
                          WHERE project_id = ?1 AND name = ?2 AND state = 'PENDING')",
                        params![project_id, command],
                        |r| r.get(0),
                    )
                    .map_err(store_failed)?;
                return Err(grants::refusal(
                    if pending { "PENDING" } else { "NONE" },
                    Some(command),
                ));
            };
            let (who, slot, root) = match step1(
                tx,
                vault,
                keys,
                &grant,
                project_id,
                session.as_deref(),
                extra_args,
                ctx.now,
            ) {
                Ok(v) => v,
                Err(Ok(status)) => return Err(grants::refusal(status, Some(command))),
                Err(Err(e)) => return Err(e),
            };
            let run_id = atm_store::events::ulid(tx).map_err(store_failed)?;
            if grant.def.confirm {
                drop(slot);
                tx.execute(
                    "INSERT INTO vault_runs (id, grant_id, grant_digest, project_id, session_id, agent_id, state,
                                             dir_state, extra_args, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'WAITING_USER', 'NONE', ?7, ?8)",
                    params![
                        run_id,
                        grant.id,
                        grant.stored_digest,
                        project_id,
                        who.session,
                        who.agent_id,
                        extra_args.len() as i64,
                        now
                    ],
                )
                .map_err(store_failed)?;
                let row = run_by_id(tx, &run_id)?.ok_or_else(run_not_found)?;
                audit::write_with(
                    tx,
                    ctx.who,
                    &now,
                    Action::RunConfirmAsked,
                    &row.extra(),
                    Outcome::Ok,
                )
                .map_err(store_failed)?;
                Begun::Waiting(run_id, extra_args.clone())
            } else {
                step2(
                    tx,
                    &ctx,
                    grant,
                    run_id,
                    &who,
                    slot,
                    root,
                    extra_args.clone(),
                    true,
                )?
            }
        }
        Target::Confirm {
            run_id,
            decision,
            grant_version,
            extra_args,
        } => {
            let run = run_by_id(tx, run_id)?.ok_or_else(run_not_found)?;
            if run.state != "WAITING_USER" {
                return Err(allowed::error(
                    ErrorCode::VERSION_CONFLICT,
                    "这个运行已经不在等待确认",
                    Some("NOT_WAITING"),
                    Vec::new(),
                ));
            }
            let deny = |reason: Option<&'static str>| -> Result<Begun, DomainError> {
                tx.execute(
                    "UPDATE vault_runs SET state = 'DENIED', fail_reason = ?2, ended_at = ?3 WHERE id = ?1",
                    params![run.id, reason, now],
                )
                .map_err(store_failed)?;
                let outcome = reason.map_or(Outcome::Ok, Outcome::Failed);
                audit::write_with(tx, ctx.who, &now, Action::RunDenied, &run.extra(), outcome)
                    .map_err(store_failed)?;
                Ok(Begun::Denied(run.id.clone(), reason))
            };
            if *decision == Decision::Deny || confirm_expired(&run.created_at, ctx.now) {
                deny(None)?
            } else {
                // 用户点「运行」：从第 1 步重新校验；授权版本或定义变了 → DENIED / GRANT_CHANGED。
                let grant = grants::by_id(tx, &run.grant_id)?.filter(|g| {
                    g.version == *grant_version
                        && g.stored_digest == run.grant_digest
                        && g.def.def_digest() == run.grant_digest
                });
                let Some(grant) = grant else {
                    return deny(Some("GRANT_CHANGED"));
                };
                match step1(
                    tx,
                    vault,
                    keys,
                    &grant,
                    &run.project_id,
                    run.session_id.as_deref(),
                    extra_args,
                    ctx.now,
                ) {
                    Ok((who, slot, root)) => {
                        audit::write_with(
                            tx,
                            ctx.who,
                            &now,
                            Action::RunConfirmed,
                            &run.extra(),
                            Outcome::Ok,
                        )
                        .map_err(store_failed)?;
                        step2(
                            tx,
                            &ctx,
                            grant,
                            run.id.clone(),
                            &who,
                            slot,
                            root,
                            extra_args.clone(),
                            false,
                        )?
                    }
                    Err(Ok("MISSING_ITEM")) => deny(Some("ITEM_MISSING"))?,
                    Err(Ok(_)) => deny(Some("GRANT_CHANGED"))?,
                    Err(Err(e)) => return Err(e),
                }
            }
        }
    };
    check_invariants(tx, vault.hooks().phase_b())?;
    Ok(begun)
}

// ---------------------------------------------------------------------------------------------------------------
// 第 3～9 步

/// 使用记录要的 ID（都是允许字段）。
#[derive(Clone)]
struct AuditIds {
    grant_id: String,
    digest: String,
    run_id: String,
    extra_args: usize,
    agent_id: Option<String>,
    session_id: Option<String>,
    /// 起这个运行的主体（`RUN_END` 记同一个）。
    who: &'static str,
}

impl AuditIds {
    fn extra(&self) -> Extra<'_> {
        Extra {
            project_id: None,
            item_ids: &[],
            grant: Some((&self.grant_id, &self.digest)),
            run_id: Some(&self.run_id),
            extra_args: Some(self.extra_args),
            agent_id: self.agent_id.as_deref(),
            session_id: self.session_id.as_deref(),
        }
    }
}

/// 删私有目录，返回新的 `dir_state`。
pub(crate) fn remove_dir_state(dir: Option<&Path>) -> &'static str {
    match dir {
        None => "NONE",
        Some(d) => match runner::remove_private_dir(d) {
            Ok(()) => "REMOVED",
            Err(_) => "REMOVE_FAILED",
        },
    }
}

/// 终态：只改仍在 `STARTING` / `RUNNING` 的行，同一事务写 `RUN_END`。写不进去时再试一次（§6.7 第 6 步），仍失败就
/// 留给下次宿主启动的回收。
fn settle(
    svc: &Service,
    ids: &AuditIds,
    state: &'static str,
    fail_reason: Option<&'static str>,
    exit_code: Option<i64>,
    out_bytes: u64,
    dir_state: &'static str,
) {
    for _ in 0..2 {
        let ids = ids.clone();
        let now = svc.vault_now();
        let r = svc.store().write(move |tx| {
            let n = tx.execute(
                "UPDATE vault_runs SET state = ?2, fail_reason = ?3, exit_code = ?4, out_bytes = ?5, ended_at = ?6,
                                       dir_state = ?7
                 WHERE id = ?1 AND state IN ('STARTING','RUNNING')",
                params![ids.run_id, state, fail_reason, exit_code, out_bytes as i64, now, dir_state],
            )?;
            if n == 1 {
                let outcome = fail_reason.map_or(Outcome::Ok, Outcome::Failed);
                audit::write_with(tx, ids.who, &now, Action::RunEnd, &ids.extra(), outcome)?;
            }
            Ok::<_, rusqlite::Error>(())
        });
        if r.is_ok() {
            return;
        }
    }
}

/// 第 3～7 步失败：删目录（有的话），写 `FAILED(reason)`。
fn fail(svc: &Service, ids: &AuditIds, dir: Option<&Path>, reason: &'static str) -> RunView {
    let dir_state = remove_dir_state(dir);
    settle(svc, ids, "FAILED", Some(reason), None, 0, dir_state);
    RunView::of(&ids.run_id, "FAILED", Some(reason))
}

/// 解密出的一个绑定。
struct Opened {
    binding: Binding,
    name: String,
    value: SecretBytes,
}

/// 第 3 步：私有目录与文件。返回条目 ID → 文件路径；失败返回 `fail_reason`。
fn write_files(
    dir: &Path,
    values: &[Opened],
    faults: Faults,
) -> Result<HashMap<String, PathBuf>, &'static str> {
    let created = if faults.dir_acl {
        std::fs::create_dir_all(dir)
            .map_err(|_| false)
            .and(Err(true))
    } else {
        runner::create_private_dir(dir).map_err(|(acl, _)| acl)
    };
    if let Err(acl) = created {
        return Err(if acl { "DIR_ACL" } else { "DIR_CREATE" });
    }
    let mut files = HashMap::new();
    for o in values.iter().filter(|o| o.binding.as_ == "file") {
        if files.contains_key(&o.binding.item) {
            continue;
        }
        let path = dir.join(runner::private_file_name(&o.binding.item, &o.name));
        runner::write_private_file(&path, o.value.expose_secret()).map_err(|_| "DIR_CREATE")?;
        files.insert(o.binding.item.clone(), path);
    }
    Ok(files)
}

/// 第 4 步的环境（§6.11）：宿主环境去掉清理清单，加授权的普通变量，加绑定。`as = env` 的值不是 UTF-8 文本（或
/// 含 NUL）时进不了环境块：返回 `None`。
fn environment(
    env: &RunEnv,
    grant: &Grant,
    values: &[Opened],
    files: &HashMap<String, PathBuf>,
) -> Option<EnvBlock> {
    let mut block = EnvBlock::default();
    for (name, value) in &env.host_env {
        if !atm_domain::host_env::stripped(&name.to_string_lossy()) {
            block.set(name, value);
        }
    }
    for (name, value) in &grant.def.env {
        block.set(name.as_ref(), value.as_ref());
    }
    for o in values {
        if o.binding.as_ == "file" {
            block.set(
                o.binding.env.as_ref(),
                files.get(&o.binding.item)?.as_os_str(),
            );
        } else {
            match std::str::from_utf8(o.value.expose_secret()) {
                Ok(text) if !text.contains('\0') => block.set_secret(&o.binding.env, text),
                _ => return None,
            }
        }
    }
    Some(block)
}

impl Service {
    /// 第 3～7 步（调用方线程）。成功时交给监视线程。
    fn launch(
        self: &Arc<Self>,
        vault: &Arc<Vault>,
        keys: &Keys,
        starting: Starting,
    ) -> Result<RunView, DomainError> {
        let env = vault.run_env();
        let faults = env.faults;
        let Starting {
            ids,
            grant,
            root,
            dir,
            sealed,
            extra_args,
            slot,
        } = starting;
        if faults.crash_after == Some(CrashPoint::Committed) {
            return Err(simulated_crash());
        }
        // 第 3 步：解密（只这些条目）。解不开按条目缺失处理（规格的 fail_reason 没有单列）。
        let mut values: Vec<Opened> = Vec::new();
        for (binding, item) in sealed {
            let Ok(key) = keys.get(item.lk_ver) else {
                return Ok(fail(self, &ids, None, "ITEM_MISSING"));
            };
            match open_item(key, &binding.item, item.lk_ver, item.kind, &item.sealed) {
                Ok(plain) => values.push(Opened {
                    binding,
                    name: item.name,
                    value: plain.value,
                }),
                Err(_) => return Ok(fail(self, &ids, None, "ITEM_MISSING")),
            }
        }
        let mut files = HashMap::new();
        if let Some(dir) = &dir {
            match write_files(dir, &values, faults) {
                Ok(f) => files = f,
                Err(reason) => return Ok(fail(self, &ids, Some(dir), reason)),
            }
            let id = ids.run_id.clone();
            let present = self.store().write(move |tx| {
                tx.execute(
                    "UPDATE vault_runs SET dir_state = 'PRESENT' WHERE id = ?1",
                    [id],
                )
            });
            if present.is_err() {
                return Ok(fail(self, &ids, Some(dir), "DIR_CREATE"));
            }
            if faults.crash_after == Some(CrashPoint::DirPresent) {
                return Err(simulated_crash());
            }
        }
        // 第 4 步：环境与工作目录钉住。
        let Some(block) = environment(&env, &grant, &values, &files) else {
            // `binary` 的 file 条目绑定成环境变量：写不进环境块（规格没有单列原因，按起进程失败处理）。
            return Ok(fail(self, &ids, dir.as_deref(), "CREATE_PROCESS"));
        };
        let segments = program::cwd_segments(&grant.def.cwd).unwrap_or_default();
        let Ok(pinned) = runner::pin(&root, &segments) else {
            return Ok(fail(self, &ids, dir.as_deref(), "CWD"));
        };
        let raw: Vec<&[u8]> = values.iter().map(|o| o.value.expose_secret()).collect();
        let patterns = Patterns::build(&raw);
        drop(raw);
        drop(values);
        let Ok(patterns) = patterns else {
            return Ok(fail(self, &ids, dir.as_deref(), "CREATE_PROCESS"));
        };
        // 第 5 步：创建即入 Job，挂起创建。
        let resolved = grant.resolved();
        let line = program::command_line(&resolved, &grant.def.argv, &extra_args);
        let application =
            PathBuf::from(resolved.interpreter.as_deref().unwrap_or(&resolved.program));
        let fault = if faults.job_list {
            Fault::JobList
        } else if faults.create_process {
            Fault::CreateProcess
        } else {
            Fault::None
        };
        let spawned = runner::spawn_suspended(&Launch {
            application: &application,
            command_line: &line,
            env: &block,
            cwd: &pinned,
            fault,
        });
        drop(block);
        drop(pinned);
        let spawned = match spawned {
            Ok(s) => s,
            Err(e) => return Ok(fail(self, &ids, dir.as_deref(), e.stage.reason())),
        };
        if faults.crash_after == Some(CrashPoint::Spawned) {
            // 宿主被杀：Job 句柄随进程关闭，挂起中的子进程一起结束。
            drop(spawned);
            return Err(simulated_crash());
        }
        // 第 6 步：出生标识与 RUNNING。
        let birth = if faults.birth_record {
            None
        } else {
            spawned.process.birth()
        };
        let running = birth.and_then(|birth| {
            let (id, pid, now) = (ids.run_id.clone(), spawned.process.pid, self.vault_now());
            self.store()
                .write(move |tx| {
                    tx.execute(
                        "UPDATE vault_runs SET state = 'RUNNING', pid = ?2, birth = ?3, started_at = ?4
                         WHERE id = ?1 AND state = 'STARTING'",
                        params![id, pid, birth, now],
                    )
                })
                .ok()
                .filter(|n| *n == 1)
        });
        if running.is_none() {
            spawned.job.terminate();
            drop(spawned);
            return Ok(fail(self, &ids, dir.as_deref(), "BIRTH_RECORD"));
        }
        if faults.crash_after == Some(CrashPoint::Running) {
            drop(spawned);
            return Err(simulated_crash());
        }
        let Ok(cancel) = runner::Event::new() else {
            spawned.job.terminate();
            drop(spawned);
            return Ok(fail(self, &ids, dir.as_deref(), "CREATE_PROCESS"));
        };
        let live = Arc::new(Live {
            out: Mutex::new(Out {
                ring: Ring::new(OUTPUT_RING),
                ended: None,
            }),
            cancel,
        });
        lock(&vault.runs.live).insert(ids.run_id.clone(), live.clone());
        // 第 7 步。
        if spawned.resume().is_err() {
            spawned.job.terminate();
            drop(spawned);
            let view = fail(self, &ids, dir.as_deref(), "CREATE_PROCESS");
            lock(&live.out).ended = Some(Instant::now());
            return Ok(view);
        }
        let limits = Limits {
            timeout: Duration::from_secs(u64::from(grant.def.timeout_s)),
            grace: env.pipe_grace,
        };
        let svc = self.clone();
        let v = vault.clone();
        let run_id = ids.run_id.clone();
        let monitor = std::thread::Builder::new()
            .name("atm-vault-run".into())
            .spawn(move || svc.monitor(&v, spawned, live, dir, patterns, limits, ids, slot));
        if monitor.is_err() {
            // 监视线程起不来：spawned 已随闭包丢掉，Job 关闭、子进程结束；终态留给下次宿主启动的回收。
            return Err(store_failed("thread"));
        }
        Ok(RunView::of(&run_id, "RUNNING", None))
    }

    /// 第 8～9 步（监视线程）。
    #[allow(clippy::too_many_arguments)]
    fn monitor(
        &self,
        vault: &Arc<Vault>,
        spawned: runner::Spawned,
        live: Arc<Live>,
        dir: Option<PathBuf>,
        patterns: Arc<Patterns>,
        limits: Limits,
        ids: AuditIds,
        slot: Slot,
    ) {
        let sink = {
            let live = live.clone();
            let vault = vault.clone();
            Arc::new(move |text: &str| {
                lock(&live.out).ring.push(text);
                vault.runs.notify();
            })
        };
        let waited = runner::supervise(spawned, &patterns, limits, &live.cancel, sink);
        drop(patterns);
        let (state, exit_code) = match waited {
            runner::Waited::Exited(code) => ("EXITED", Some(i64::from(code as i32))),
            runner::Waited::TimedOut => ("TIMEOUT", None),
            runner::Waited::Cancelled => ("CANCELLED", None),
        };
        let dir_state = remove_dir_state(dir.as_deref());
        let out_bytes = lock(&live.out).ring.end();
        settle(self, &ids, state, None, exit_code, out_bytes, dir_state);
        lock(&live.out).ended = Some(Instant::now());
        drop(slot);
        vault.runs.notify();
    }
}

// ---------------------------------------------------------------------------------------------------------------
// 入口

impl Service {
    /// `POST /secret-runs`、MCP `atm_secret(op:"run")`（§6.7）。Agent 必须带 session（发起会话）；User 不带。
    /// 返回 `WAITING_USER`（每次确认）、`RUNNING`，或第 3～7 步失败时的 `FAILED`。
    pub fn vault_run(
        self: &Arc<Self>,
        principal: &Principal,
        input: RunInput,
    ) -> Result<RunView, DomainError> {
        capability::require(principal, Capability::VaultRun)?;
        let result = self.run_new(principal, input);
        self.vault_refusal_audit(principal, Action::RunStart, None, result)
    }

    fn run_new(
        self: &Arc<Self>,
        principal: &Principal,
        input: RunInput,
    ) -> Result<RunView, DomainError> {
        match principal.kind() {
            PrincipalKind::Agent if input.session.is_none() => return Err(session_required()),
            PrincipalKind::Agent => {}
            _ if input.session.is_some() => return Err(invalid("SESSION_NOT_ALLOWED")),
            _ => {}
        }
        let ctx = BeginCtx {
            target: Target::New {
                project_id: input.project_id,
                command: input.command,
                session: input.session,
                extra_args: input.extra_args,
            },
            who: audit::principal_kind(principal),
            now: self.clock(),
            run_root: PathBuf::new(),
        };
        self.begin_and_launch(ctx)
    }

    /// 第 1～7 步。密钥库不可用时照样走第 1 步的检查（§5.2 的顺序决定第一条不满足的原因），走不到第 2 步。
    fn begin_and_launch(self: &Arc<Self>, mut ctx: BeginCtx) -> Result<RunView, DomainError> {
        let vault = match self.vault().cloned() {
            Ok(v) => v,
            Err(unavailable) => {
                return Err(self.refusal_without_vault(&ctx).unwrap_or(unavailable));
            }
        };
        ctx.run_root = vault.run_root();
        // 取钥匙快照、第 2 步读密文到第 3 步解密之间不让 LK 轮换插进来（同条目写入的做法）；第 3～7 步本来就短，
        // 整段持有。
        let _serial = vault.serialize();
        let keys = vault.snapshot()?;
        let begun = {
            let v = vault.clone();
            let keys = vault.snapshot()?;
            self.store()
                .write(move |tx| begin(tx, ctx, &v, &keys))
                .map_err(write_error)?
        };
        let view = match begun {
            Begun::Waiting(run_id, extra_args) => {
                lock(&vault.runs.confirm_args).insert(run_id.clone(), extra_args);
                Ok(RunView::of(&run_id, "WAITING_USER", None))
            }
            Begun::Denied(run_id, reason) => {
                lock(&vault.runs.confirm_args).remove(&run_id);
                Ok(RunView::of(&run_id, "DENIED", reason))
            }
            Begun::Starting(starting) => {
                lock(&vault.runs.confirm_args).remove(&starting.ids.run_id);
                self.launch(&vault, &keys, *starting)
            }
        };
        vault.runs.notify();
        view
    }

    /// 密钥库不可用时的第 1 步（只读）：按 §5.2 的顺序给出第一条不满足的原因（第 7 条之前的）。
    fn refusal_without_vault(&self, ctx: &BeginCtx) -> Option<DomainError> {
        let Target::New {
            project_id,
            command,
            session,
            ..
        } = &ctx.target
        else {
            return None;
        };
        let now = ctx.now;
        self.store()
            .read(|tx| -> Result<Option<DomainError>, DomainError> {
                let Some(grant) = grants::by_name(tx, project_id, command)? else {
                    return Ok(Some(grants::refusal("NONE", Some(command))));
                };
                let who = caller(tx, project_id, session.as_deref())?;
                let status = grants::check(
                    tx,
                    &grant,
                    who.session.as_deref().map(|s| (s, who.closed)),
                    false,
                    now,
                )?;
                Ok(status.map(|s| grants::refusal(s, Some(command))))
            })
            .unwrap_or_else(|_| None)
    }

    /// `POST /api/v1/vault/runs/:id/confirm`（User）：`Run` → 从第 1 步重新校验后启动；`Deny`、超过 `CONFIRM_WAIT`、
    /// 授权版本或定义变了 → `DENIED`。`grant_version` 是界面显示确认框时的授权版本。
    pub fn vault_run_confirm(
        self: &Arc<Self>,
        principal: &Principal,
        run_id: &str,
        decision: Decision,
        grant_version: i64,
    ) -> Result<RunView, DomainError> {
        capability::require(principal, Capability::VaultGrant)?;
        if !allowed::is_ulid(run_id) {
            return Err(run_not_found());
        }
        let extra_args = self
            .vault
            .as_ref()
            .and_then(|v| lock(&v.runs.confirm_args).get(run_id).cloned())
            .unwrap_or_default();
        let ctx = BeginCtx {
            target: Target::Confirm {
                run_id: run_id.to_owned(),
                decision,
                grant_version,
                extra_args,
            },
            who: audit::principal_kind(principal),
            now: self.clock(),
            run_root: PathBuf::new(),
        };
        self.begin_and_launch(ctx)
    }
}
