//! 统一错误信封的出路（W4e；11 §3、§5 U-3 / U-4；R11 A3 的 `add_param`）。
//!
//! 每个错误码在 [`GENERATORS`] 里登记一个生成器。生成器读服务写在 `details` 里的线索
//! （`next`、`current_version`、`candidates`、`did_you_mean`、`reasons`……）和原调用的参数，给出：
//! - `call`：能原样执行的下一步（同一调用补上或换掉参数，或一步前置操作）；
//! - `reread`：先读，读的调用写好了；
//! - `ask_user`：只有用户能做的事，带转告文案；
//! - `wait`：稍后重试，带同一调用；
//! - `add_param`：缺一个只有调用方知道的值（例如 session），补上再调；
//! - `none`：只给 INTERNAL_ERROR 与 Agent 碰不到的码。
//!
//! 生成的调用一律过对应工具的 schema 校验；过不了就退回按目录默认种类给出的出路，并在 details 里记
//! `fix_degraded`（U-4 的动态检查以它为红）。任务相关的错误另附 `state`：当前版本、状态、领取者、
//! 是不是自己、合法操作。

use crate::schema::Tool;
use crate::tools;
use atm_domain::error::{
    Committed, DomainError, Envelope, ErrorCode, Fix, FixKind, Problem, ProblemKind, ToolCall,
};
use atm_domain::principal::Principal;
use atm_domain::work::{Phase, WaitingOn, WorkState, legal_operations};
use atm_service::read::{TaskGetRequest, TaskView};
use atm_service::write::Service;
use serde_json::{Map, Value, json};

/// 生成出路时能用的上下文：出错的那次调用。
pub struct Ctx<'a> {
    pub svc: &'a Service,
    pub principal: &'a Principal,
    pub tool: &'static Tool,
    /// 校验、规范化之后的参数。
    pub args: &'a Map<String, Value>,
}

/// 一个生成器：给不出（或线索不够）时返回 None，由目录默认种类兜底。
pub type Gen = fn(&DomainError, &Ctx<'_>, Option<&Value>) -> Option<Fix>;

/// 带出路与状态的信封。
pub fn envelope(e: DomainError, committed: Committed, ctx: &Ctx<'_>) -> Envelope {
    let e = with_connection_sessions(e, ctx);
    let state = state(&e, ctx);
    let generated = generator(e.code).and_then(|g| g(&e, ctx, state.as_ref()));
    let (fix, degraded) = match generated {
        Some(fix) if valid(&fix) => (fix, false),
        Some(_) => (fallback(&e, ctx), true),
        None => (fallback(&e, ctx), false),
    };
    // 兜底本身也要过 schema；过不了只能什么都不给，并如实标出来。
    let (fix, degraded) = if valid(&fix) {
        (fix, degraded)
    } else {
        (Fix::None, true)
    };
    let mut e = e;
    if degraded {
        e = e.detail("fix_degraded", true);
    }
    Envelope::new(e, committed, state, fix)
}

/// 登记的生成器。
pub fn generator(code: ErrorCode) -> Option<Gen> {
    GENERATORS.iter().find(|(c, _)| *c == code).map(|(_, g)| *g)
}

/// fix 能指向的参数表：MCP 工具，或者 REST 自有路由（`POST /api/v1/projects/:code/objectives` 这类
/// 没有工具的路由，出路指回它自己；peer W4 r1 P1-04）。
pub fn tool_named(name: &str) -> Option<&'static Tool> {
    tools::find(name).or_else(|| crate::rest::own_tool_named(name))
}

/// fix 里的调用能不能通过对应工具的 schema（不需要任何更正）。没有调用的出路恒为真。
pub fn valid(fix: &Fix) -> bool {
    match fix {
        Fix::AddParam { tool, .. } => tool_named(tool).is_some(),
        _ => fix.call().is_none_or(call_is_valid),
    }
}

/// U-4 的动态检查（对一个已经序列化的信封）：有 `committed` 与 `fix.kind`；`none` 只给 INTERNAL_ERROR；
/// 没有退回兜底；fix 里的调用能通过对应工具的 schema。
pub fn check(envelope: &Value) -> Result<(), String> {
    let code = envelope["code"].as_str().unwrap_or_default();
    if !matches!(&envelope["committed"], Value::Bool(_)) && envelope["committed"] != "unknown" {
        return Err(format!("{code}: committed 缺失或不合法"));
    }
    let fix = &envelope["fix"];
    let kind = fix["kind"].as_str().unwrap_or_default();
    if !matches!(
        kind,
        "call" | "reread" | "ask_user" | "wait" | "add_param" | "none"
    ) {
        return Err(format!("{code}: fix.kind {kind:?}"));
    }
    if kind == "none" && code != "INTERNAL_ERROR" {
        return Err(format!("{code}: fix 是 none"));
    }
    if envelope["details"]["fix_degraded"] == true {
        return Err(format!("{code}: 生成的 fix 没通过 schema，退回了兜底"));
    }
    if kind == "add_param" {
        let param = fix["param"].as_str().unwrap_or_default();
        if param.is_empty() {
            return Err(format!("{code}: add_param 没有 param"));
        }
        // ATM-T-1280：照 fix 补的参数必须是这个工具收的参数，否则照做必然失败。身份参数（session、
        // project）还必须是发布了的：Agent 只会补它在 schema 里看得到的那个。只收不发布的旧形状字段
        // （例如 checklist_single 的 status）只有已经在用旧形状的调用方才会碰到，照旧允许。
        let name = fix["tool"].as_str().unwrap_or_default();
        let tool = tool_named(name).ok_or_else(|| format!("{code}: 没有工具 {name}"))?;
        let identity = matches!(param, "session" | "project");
        if field(tool, param).is_none() || (identity && !publishes(tool, param)) {
            return Err(format!(
                "{code}: add_param 要补的 {param} 不在 {name} 的参数里"
            ));
        }
    }
    if let Some(call) = fix.get("call").filter(|c| !c.is_null()) {
        let name = call["name"].as_str().unwrap_or_default();
        let tool = tool_named(name).ok_or_else(|| format!("{code}: 没有工具 {name}"))?;
        tool.validate(&call["arguments"])
            .map_err(|r| format!("{code}: fix.call 过不了 {name} 的 schema：{:?}", r.problems))?;
    } else if matches!(kind, "call" | "reread") {
        return Err(format!("{code}: {kind} 没有 call"));
    }
    Ok(())
}

pub fn call_is_valid(call: &ToolCall) -> bool {
    tool_named(&call.name).is_some_and(|t| t.validate(&call.arguments).is_ok())
}

// ---- 上下文的取值 -----------------------------------------------------------------------------

impl Ctx<'_> {
    fn str(&self, k: &str) -> Option<String> {
        self.args.get(k).and_then(Value::as_str).map(str::to_owned)
    }

    fn session(&self) -> Option<String> {
        self.str("session")
    }

    /// 项目代码：显式给的；读单个任务时看编号里的（与那次读落到的项目相同）；否则按 session 推出（推不出就没有）。
    fn project(&self) -> Option<String> {
        self.str("project")
            .or_else(|| {
                let key = self.str("task_key").filter(|_| self.is("atm_task_get"))?;
                self.svc
                    .task_key_project(self.principal, &key)
                    .ok()
                    .flatten()
            })
            .or_else(|| {
                let s = self.session()?;
                self.svc
                    .session_scope(self.principal, &s)
                    .ok()
                    .map(|x| x.project)
            })
    }

    /// begin 要的 agent_id：begin 自己的参数、session 的 agent、连接组身份里的客户端名。
    fn agent_id(&self) -> Option<String> {
        self.str("agent_id")
            .or_else(|| {
                let s = self.session()?;
                self.svc
                    .session_scope(self.principal, &s)
                    .ok()
                    .map(|x| x.agent_id)
            })
            .or_else(|| crate::write::default_agent_id(self.principal.client_group()))
    }

    /// 出错的任务：details 里点名的，否则单条调用的 task_key。
    fn task_key(&self, e: &DomainError) -> Option<String> {
        e.details
            .get("task_key")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| self.str("task_key"))
    }

    fn is(&self, name: &str) -> bool {
        self.tool.name == name
    }
}

/// 一个工具调用：补上调用方的 project 与 session（工具有这两个参数、调用里又没写时）。
fn call(ctx: &Ctx<'_>, name: &str, mut args: Map<String, Value>) -> ToolCall {
    if let Some(tool) = tool_named(name) {
        let has = |f: &str| tool.fields.iter().any(|x| x.name == f);
        if has("session")
            && !args.contains_key("session")
            && let Some(s) = ctx.session()
        {
            args.insert("session".into(), json!(s));
        }
        if has("project")
            && !args.contains_key("project")
            && name != "atm_begin"
            && let Some(p) = ctx.project()
        {
            args.insert("project".into(), json!(p));
        }
        // 补上的上下文在这个调用里可能不起作用（例如列表搜索里的 session）：去掉，免得出路自己过不了 schema。
        if let Err(r) = tool.validate(&Value::Object(args.clone())) {
            for p in r
                .problems
                .iter()
                .filter(|p| p.problem == ProblemKind::Unused)
            {
                args.remove(&p.path);
            }
        }
    }
    ToolCall {
        name: name.to_owned(),
        arguments: Value::Object(args),
    }
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// 原调用，`f` 改过参数之后。
fn original(ctx: &Ctx<'_>, f: impl FnOnce(&mut Map<String, Value>)) -> ToolCall {
    let mut args = ctx.args.clone();
    f(&mut args);
    call(ctx, ctx.tool.name, args)
}

fn is_patch_operation(op: &str) -> bool {
    tools::OPERATIONS.contains(&op) || matches!(op, "checklist_single" | "checklist_batch")
}

/// task_patch 的一条：原调用里同一任务、同一操作的那条（单条顶层或 items 里），合并 `extra`；
/// 原调用里没有就单独一条。`op` 为 None 时沿用原调用里这个任务的操作。
fn patch(
    ctx: &Ctx<'_>,
    task_key: &str,
    op: Option<&str>,
    extra: &Map<String, Value>,
) -> Option<ToolCall> {
    // checklist 与旧名 checklist_single / checklist_batch 是同一个操作（11 §4 的合称）。
    let family = |o: &str| {
        if matches!(o, "checklist_single" | "checklist_batch") {
            "checklist".to_owned()
        } else {
            o.to_owned()
        }
    };
    let same = |m: &Map<String, Value>| {
        m.get("task_key").and_then(Value::as_str) == Some(task_key)
            && op.is_none_or(|op| {
                m.get("operation").and_then(Value::as_str).map(family) == Some(family(op))
            })
    };
    let merge = |m: &mut Map<String, Value>| {
        for (k, v) in extra {
            m.insert(k.clone(), v.clone());
        }
        // 换上检查项版本时，旧的逐条版本作废（否则还是那个过期值）。
        if extra.contains_key("expected_checklist_version")
            && let Some(Value::Array(list)) = m.get_mut("checklist")
        {
            for c in list.iter_mut().filter_map(Value::as_object_mut) {
                c.remove("expected_checklist_version");
            }
        }
    };
    if ctx.is("atm_task_patch") {
        let mut args = ctx.args.clone();
        if let Some(Value::Array(items)) = args.get_mut("items") {
            if let Some(m) = items
                .iter_mut()
                .filter_map(Value::as_object_mut)
                .find(|m| same(m))
            {
                merge(m);
                return Some(call(ctx, "atm_task_patch", args));
            }
        } else if same(&args) {
            merge(&mut args);
            return Some(call(ctx, "atm_task_patch", args));
        }
    }
    let op = op?;
    // 原调用里没有这条检查项改动：只有版本没有改动的 checklist 调用不能编（会把状态当成 TODO）。
    if family(op) == "checklist"
        && !extra.contains_key("checklist")
        && !extra.contains_key("status")
    {
        return None;
    }
    let mut args = Map::new();
    args.insert("task_key".into(), json!(task_key));
    args.insert("operation".into(), json!(op));
    merge(&mut args);
    Some(call(ctx, "atm_task_patch", args))
}

/// 服务写的 `details.next` → 工具调用。
fn next_call(e: &DomainError, ctx: &Ctx<'_>) -> Option<ToolCall> {
    let next = e.details.get("next")?.as_object()?;
    let mut rest = next.clone();
    let op = rest
        .remove("operation")
        .and_then(|v| v.as_str().map(str::to_owned));
    match op.as_deref() {
        Some("begin") => begin(ctx, rest),
        Some("task_list") => Some(call(ctx, "atm_task_list", rest)),
        Some("brief") => Some(call(ctx, "atm_brief", rest)),
        Some(op) if is_patch_operation(op) => {
            let key = rest
                .remove("task_key")
                .and_then(|v| v.as_str().map(str::to_owned))
                .or_else(|| ctx.task_key(e))?;
            patch(ctx, &key, Some(op), &rest)
        }
        // 没写 operation：沿用原调用里这个任务的操作（例如领取过期时加 takeover_stale 重发）。
        None => {
            let key = rest
                .remove("task_key")
                .and_then(|v| v.as_str().map(str::to_owned))
                .or_else(|| ctx.task_key(e))?;
            patch(ctx, &key, None, &rest)
        }
        Some(_) => None,
    }
}

/// 去掉桥签发的上下文（resolve 判定的目标与世代、`auto:` 开头的 op_id），让桥给这次重新签发。它们只对当时
/// 那次调用成立：重新发起时目标可能变了，留着就必定 `TARGET_CHANGED`。
fn unsign(args: &mut Map<String, Value>) {
    args.remove("expected_scope_generation");
    args.remove("expected_target");
    if args
        .get("op_id")
        .and_then(Value::as_str)
        .is_some_and(|op| op.starts_with("auto:"))
    {
        args.remove("op_id");
    }
}

/// begin 该开在哪个项目：原调用的项目，或者它点名要接续的那个会话所在的项目。
fn begin_project(ctx: &Ctx<'_>) -> Option<String> {
    ctx.project().or_else(|| {
        let s = ctx.str("predecessor_session_id")?;
        ctx.svc
            .session_scope(ctx.principal, &s)
            .ok()
            .map(|x| x.project)
    })
}

/// 该重新 begin，却没有 cwd，也推不出项目：在哪个目录干活只有调用方知道，请它补 cwd。不能给一个可以原样执行的
/// begin：照做会建出一个「未命名项目」。
fn begin_needs_cwd(ctx: &Ctx<'_>) -> Option<Fix> {
    (ctx.str("cwd").is_none() && begin_project(ctx).is_none()).then(|| Fix::AddParam {
        tool: "atm_begin".into(),
        param: "cwd".into(),
        why: "认不出是哪个项目：调 atm_begin 并带上当前仓库目录 cwd，之后用它返回的 session".into(),
    })
}

/// begin：原调用就是 begin 时以它为底（cwd、role 等不丢），否则带上 agent_id 与项目。
/// 推不出 agent_id（begin 的必填项）或项目（[`begin_needs_cwd`]）时给不出，交给兜底。
fn begin(ctx: &Ctx<'_>, extra: Map<String, Value>) -> Option<ToolCall> {
    let mut args = Map::new();
    if ctx.is("atm_begin") {
        args = ctx.args.clone();
        unsign(&mut args);
    }
    if !args.contains_key("cwd") && !args.contains_key("project") {
        args.insert("project".into(), json!(begin_project(ctx)?));
    }
    // 接回与新建后继互斥（A1）；建议的那一个说了算。
    if extra.contains_key("predecessor_session_id") {
        args.remove("session");
    }
    if extra.contains_key("session") {
        args.remove("predecessor_session_id");
    }
    // 服务照原样回显没给的参数（`cwd: null`），不搬进来。
    args.extend(extra.into_iter().filter(|(_, v)| !v.is_null()));
    if !args.contains_key("agent_id") {
        args.insert("agent_id".into(), json!(ctx.agent_id()?));
    }
    // 接续的会话是复核、子代理的：不带 role 会按 PRIMARY 开，身份对不上。
    if !args.contains_key("role")
        && let Some(id) = ["session", "predecessor_session_id"]
            .iter()
            .find_map(|k| args.get(*k)?.as_str())
        && let Ok(from) = ctx.svc.session_scope(ctx.principal, id)
        && from.role != "PRIMARY"
    {
        args.insert("role".into(), json!(from.role));
    }
    Some(ToolCall {
        name: "atm_begin".into(),
        arguments: Value::Object(args),
    })
}

// ---- state -----------------------------------------------------------------------------------

/// 这些码的出路要看任务现在的样子（11 §3 的 `state`）。
const TASK_STATE: &[ErrorCode] = &[
    ErrorCode::VERSION_CONFLICT,
    ErrorCode::EXPECTED_VERSION_REQUIRED,
    ErrorCode::INVALID_TRANSITION,
    ErrorCode::COMPLETION_GATE_FAILED,
    ErrorCode::CLAIM_NOT_OWNED,
    ErrorCode::TASK_ALREADY_CLAIMED,
    ErrorCode::CLAIM_OWNER_REQUIRED,
    ErrorCode::WORK_ITEM_TERMINAL,
    ErrorCode::DEPENDENCY_NOT_READY,
];

fn state(e: &DomainError, ctx: &Ctx<'_>) -> Option<Value> {
    if !TASK_STATE.contains(&e.code) {
        return None;
    }
    // 检查项与知识的版本冲突不是任务状态。
    if e.details.get("entity").and_then(Value::as_str) == Some("CHECKLIST") {
        return None;
    }
    let key = ctx.task_key(e)?;
    let project = ctx.project()?;
    let mut r = TaskGetRequest::new(key.clone());
    r.view = TaskView::Context;
    let t = ctx.svc.task_get(ctx.principal, &project, &r).ok()?;
    let phase = t["phase"].as_str().and_then(Phase::parse);
    let waiting = t["waiting_on"].as_str().and_then(WaitingOn::parse);
    let legal: Vec<Value> = match e.details.get("legal_operations") {
        Some(Value::Array(list)) => list.clone(),
        _ => phase
            .and_then(|p| WorkState::new(p, waiting))
            .map(|s| {
                legal_operations(s)
                    .into_iter()
                    .map(|(op, _)| json!(op.as_str()))
                    .collect()
            })
            .unwrap_or_default(),
    };
    let holder = t["claimed_by_session_id"].as_str();
    let claimed_by = holder.map(|s| {
        json!({
            "session": s,
            "lease_until": t["claim_lease_until"],
            "mine": ctx.session().as_deref() == Some(s),
        })
    });
    Some(json!({
        "task_key": key,
        "version": t["version"],
        "status": t["status"],
        "waiting_on": t["waiting_on"],
        "claimed_by": claimed_by,
        "legal_operations": legal,
    }))
}

fn mine(state: Option<&Value>) -> bool {
    state.and_then(|s| s["claimed_by"]["mine"].as_bool()) == Some(true)
}

// ---- 兜底 ------------------------------------------------------------------------------------

/// 读一下现状：任务相关就是 task_get，否则 brief；两者都需要项目，没有项目就让调用方补 session。
fn reread(e: &DomainError, ctx: &Ctx<'_>) -> Fix {
    let why = "先读现状，再决定下一步".to_owned();
    match (ctx.task_key(e), ctx.project()) {
        (Some(key), Some(_)) => Fix::Reread {
            call: call(
                ctx,
                "atm_task_get",
                obj(json!({"task_key": key, "view": "full"})),
            ),
            why,
        },
        (_, Some(_)) => Fix::Reread {
            call: call(ctx, "atm_brief", Map::new()),
            why,
        },
        _ => add_param(
            ctx,
            "session",
            "带上 atm_begin 返回的 session；还没开会话就先 atm_begin",
        ),
    }
}

fn field<'a>(tool: &'a Tool, path: &str) -> Option<&'a crate::schema::Field> {
    let name = path.split(['.', '[']).next().unwrap_or(path);
    tool.fields.iter().find(|f| f.name == name)
}

/// 一个参数在工具发布的 schema 里（只收不发布的不算：Agent 看不到，也就不会去补）。
pub fn publishes(tool: &Tool, path: &str) -> bool {
    field(tool, path).is_some_and(|f| !f.hidden)
}

/// 让调用方补一个参数。ATM-T-1280：只指向工具发布了的参数——工具不收 session 时改补 project。
fn add_param(ctx: &Ctx<'_>, param: &str, why: &str) -> Fix {
    let (param, why) = if param == "session"
        && !publishes(ctx.tool, "session")
        && publishes(ctx.tool, "project")
    {
        (
            "project",
            "这个工具不收 session：带上项目代码 project（atm_begin 回执里的 project）",
        )
    } else {
        (param, why)
    };
    Fix::AddParam {
        tool: ctx.tool.name.to_owned(),
        param: param.to_owned(),
        why: why.to_owned(),
    }
}

fn ask_user(e: &DomainError) -> Fix {
    Fix::AskUser {
        message: e.message.clone(),
    }
}

/// 生成器给不出时按目录的默认种类兜底。
fn fallback(e: &DomainError, ctx: &Ctx<'_>) -> Fix {
    match e.code.fix_kind() {
        FixKind::AskUser => ask_user(e),
        FixKind::Wait => Fix::Wait {
            retry_after_ms: 1000,
            call: Some(original(ctx, |_| {})),
        },
        FixKind::AddParam => add_param(
            ctx,
            e.details
                .get("field")
                .and_then(Value::as_str)
                .unwrap_or("session"),
            &e.message,
        ),
        FixKind::None if e.code == ErrorCode::INTERNAL_ERROR => Fix::None,
        FixKind::None => ask_user(e),
        FixKind::Call | FixKind::Reread => reread(e, ctx),
    }
}

// ---- 生成器 ----------------------------------------------------------------------------------

fn g_next(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    if e.details
        .get("next")
        .is_some_and(|n| n["operation"] == "begin")
        && let Some(fix) = begin_needs_cwd(ctx)
    {
        return Some(fix);
    }
    next_call(e, ctx).map(|call| Fix::Call {
        call,
        why: "按服务给的下一步执行".into(),
    })
}

fn g_internal(_: &DomainError, _: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    Some(Fix::None)
}

fn g_ask_user(e: &DomainError, _: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    Some(ask_user(e))
}

fn g_reread(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    Some(reread(e, ctx))
}

fn g_wait(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    Some(Fix::Wait {
        retry_after_ms: 1000,
        call: Some(original(ctx, |_| {})),
    })
}

/// 参数错误（服务层报的，例如某个 operation 不收的字段）：问题全是该去掉的参数时，给去掉它们的同一调用；
/// 否则指向缺的、写错的那个参数。
fn g_invalid_argument(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    // 同步只有用户能开：换哪个 assign_to 都一样。
    if e.reason == Some("SYNC_OFF") {
        return Some(ask_user(e));
    }
    let problems: Vec<(&str, &str)> = e
        .details
        .get("problems")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| Some((p["path"].as_str()?, p["problem"].as_str()?)))
                .collect()
        })
        .unwrap_or_default();
    let refused = |kind: &str| matches!(kind, "unknown" | "conflict");
    if !problems.is_empty() && problems.iter().all(|(_, kind)| refused(kind)) {
        let mut args = Value::Object(ctx.args.clone());
        // 去掉的是必填项（例如批量里只能单独一条的 operation）就过不了校验：那种要调用方自己拆开。
        if problems
            .iter()
            .all(|(path, _)| remove_path(&mut args, path))
            && ctx.tool.validate(&args).is_ok()
        {
            return Some(Fix::Call {
                call: call(ctx, ctx.tool.name, obj(args)),
                why: without_refused_why(
                    problems
                        .iter()
                        .map(|(path, kind)| (*path, *kind == "conflict")),
                ),
            });
        }
    }
    let path = problems
        .iter()
        .find(|(_, kind)| *kind == "missing")
        .or_else(|| problems.iter().find(|(_, kind)| !refused(kind)))
        .or(problems.first())
        .map(|(path, _)| *path)
        .or_else(|| e.details.get("field").and_then(Value::as_str))?;
    Some(add_param(ctx, path, &e.message))
}

/// 要去掉、不是要补上或改正的参数：工具不收的，或者与别的参数冲突的。
pub fn refused(kind: ProblemKind) -> bool {
    matches!(kind, ProblemKind::Unknown | ProblemKind::Conflict)
}

/// 去掉参数时 `fix.why` 的说法：点名去掉了什么（`(路径, 是不是冲突)`），提醒想要的效果另找收的写法。
pub fn without_refused_why<'a>(paths: impl Iterator<Item = (&'a str, bool)>) -> String {
    let (conflict, unknown): (Vec<_>, Vec<_>) = paths.partition(|(_, conflict)| *conflict);
    let named = |list: Vec<(&str, bool)>| {
        let named: Vec<String> = list.iter().map(|(p, _)| format!("`{p}`")).collect();
        named.join("、")
    };
    let what = match (unknown.is_empty(), conflict.is_empty()) {
        (_, true) => format!("这里不收 {}", named(unknown)),
        (true, _) => format!("{} 与别的参数冲突", named(conflict)),
        _ => format!(
            "这里不收 {}，{} 与别的参数冲突",
            named(unknown),
            named(conflict)
        ),
    };
    format!(
        "{what}：下面是去掉后的同一调用。要的效果如果靠它们，看 problems[].allowed 换成收的写法"
    )
}

/// `add_param` 指向哪一个问题：缺的必填项优先，其次是写错的值；不收的、冲突的参数要的是去掉，排在最后。
pub fn param_to_fix(problems: &[Problem]) -> Option<&Problem> {
    problems
        .iter()
        .find(|p| p.problem == ProblemKind::Missing)
        .or_else(|| problems.iter().find(|p| !refused(p.problem)))
        .or(problems.first())
}

/// 按 problems 的路径（`note`、`items[0].note`、`a.b`）删掉一个参数；路径不存在时返回 false。
pub(crate) fn remove_path(v: &mut Value, path: &str) -> bool {
    enum Seg<'a> {
        Key(&'a str),
        Index(usize),
    }
    let mut segs = Vec::new();
    for part in path.split('.') {
        let mut pieces = part.split('[');
        let name = pieces.next().unwrap_or_default();
        if !name.is_empty() {
            segs.push(Seg::Key(name));
        }
        for idx in pieces {
            match idx.strip_suffix(']').and_then(|i| i.parse().ok()) {
                Some(i) => segs.push(Seg::Index(i)),
                None => return false,
            }
        }
    }
    let Some((Seg::Key(last), parents)) = segs.split_last() else {
        return false;
    };
    let mut cur = v;
    for seg in parents {
        let next = match seg {
            Seg::Key(k) => cur.get_mut(*k),
            Seg::Index(i) => cur.get_mut(*i),
        };
        let Some(next) = next else {
            return false;
        };
        cur = next;
    }
    cur.as_object_mut()
        .is_some_and(|m| m.remove(*last).is_some())
}

fn g_validation(e: &DomainError, ctx: &Ctx<'_>, s: Option<&Value>) -> Option<Fix> {
    g_next(e, ctx, s).or_else(|| g_invalid_argument(e, ctx, s))
}

/// 版本冲突：任务上换成当前版本重发（自己领着的直接省掉版本）；改内容的 edit / cancel / reopen 先读，
/// 不能拿新版本盲写；检查项走服务给的 next；知识先按 id 取编辑版。
fn g_version_conflict(e: &DomainError, ctx: &Ctx<'_>, state: Option<&Value>) -> Option<Fix> {
    if let Some(fix) = g_next(e, ctx, state) {
        return Some(fix);
    }
    if ctx.is("atm_knowledge_save") {
        let id = ctx.str("id")?;
        return Some(Fix::Reread {
            call: call(
                ctx,
                "atm_knowledge_get",
                obj(json!({"id": id, "for_edit": true})),
            ),
            why: "知识已被改过：取最新的编辑版，合并后再带新的 expected_revision_id 保存".into(),
        });
    }
    let key = ctx.task_key(e)?;
    if !ctx.is("atm_task_patch") {
        return None;
    }
    let mut args = ctx.args.clone();
    let flat = !matches!(args.get("items"), Some(Value::Array(_)));
    let items: Vec<&mut Map<String, Value>> = if flat {
        vec![&mut args]
    } else {
        match args.get_mut("items") {
            Some(Value::Array(list)) => list.iter_mut().filter_map(Value::as_object_mut).collect(),
            _ => Vec::new(),
        }
    };
    let mut same: Vec<&mut Map<String, Value>> = items
        .into_iter()
        .filter(|m| m.get("task_key").and_then(Value::as_str) == Some(key.as_str()))
        .collect();
    let content = same.iter().any(|m| {
        matches!(
            m.get("operation").and_then(Value::as_str),
            Some("edit" | "cancel" | "reopen")
        )
    });
    if same.is_empty() || content {
        return Some(reread(e, ctx));
    }
    // 库里的当前版本（批内冲突时事务已回滚，details 里的是批内接力后的值，不能用）。
    let current = state.map(|s| s["version"].clone())?;
    let owner = mine(state);
    for (i, m) in same.iter_mut().enumerate() {
        if i == 0 && !owner {
            m.insert("expected_version".into(), current.clone());
        } else {
            // 自己领着的不需要版本；同一任务第二次出现起由前一条接力（R11 P1-1）。
            m.remove("expected_version");
        }
    }
    let why = if owner {
        "你持有该任务，可以不带 expected_version；同一任务的后续条目由前一条接力"
    } else {
        "换上当前版本重发；同一任务的后续条目由前一条接力，不写版本"
    };
    Some(Fix::Call {
        call: call(ctx, "atm_task_patch", args),
        why: why.into(),
    })
}

/// 原调用里这个任务的 operation。
fn op_of(ctx: &Ctx<'_>, key: &str) -> Option<String> {
    if !ctx.is("atm_task_patch") {
        return None;
    }
    let pick = |m: &Map<String, Value>| {
        (m.get("task_key").and_then(Value::as_str) == Some(key))
            .then(|| {
                m.get("operation")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .flatten()
    };
    match ctx.args.get("items") {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_object).find_map(pick),
        _ => pick(ctx.args),
    }
}

fn item_mut<'a>(args: &'a mut Value, key: &str) -> Option<&'a mut Map<String, Value>> {
    let m = args.as_object_mut()?;
    if m.contains_key("items") {
        return m
            .get_mut("items")?
            .as_array_mut()?
            .iter_mut()
            .filter_map(Value::as_object_mut)
            .find(|x| x.get("task_key").and_then(Value::as_str) == Some(key));
    }
    Some(m)
}

/// 完成门：缺「先 start」就给 start；只差检查项没勾时，给预填了检查项 id 的同一个 complete；其余先读全貌。
fn g_gate(e: &DomainError, ctx: &Ctx<'_>, state: Option<&Value>) -> Option<Fix> {
    if let Some(fix) = start_then_complete(e, ctx) {
        return Some(fix);
    }
    if let Some(fix) = g_next(e, ctx, state) {
        return Some(fix);
    }
    let reasons = e.details.get("reasons")?.as_array()?;
    let all_items =
        !reasons.is_empty() && reasons.iter().all(|r| r["code"] == "CHECKLIST_INCOMPLETE");
    let key = ctx.task_key(e)?;
    if all_items && op_of(ctx, &key).as_deref() == Some("complete") {
        let checklist: Vec<Value> = reasons
            .iter()
            .map(|r| json!({"item": r["checklist_id"], "status": "DONE"}))
            .collect();
        let extra = obj(json!({"checklist": checklist}));
        return patch(ctx, &key, Some("complete"), &extra).map(|call| Fix::Call {
            call,
            why: "这些检查项还没勾：确认都做完了，就随 complete 一起勾上".into(),
        });
    }
    // ATM-T-1211：卡在子任务或前置上时，把它们连状态和版本一起列出来，不是重读这个任务自己。
    let blocking: Vec<&str> = reasons
        .iter()
        .filter(|r| {
            matches!(
                r["code"].as_str(),
                Some("CHILD_INCOMPLETE" | "DEPENDENCY_INCOMPLETE")
            )
        })
        .filter_map(|r| r["task_key"].as_str())
        .collect();
    if let Some(fix) = list_tasks(
        ctx,
        &blocking,
        "这些子任务或前置还没结束（列出了它们的状态与版本）：先把它们做完或处置掉，再 complete",
    ) {
        return Some(fix);
    }
    Some(reread(e, ctx))
}

/// 按 key 列出几个任务（`atm_task_list` 的 query 认任务 key，ATM-T-1206）。
fn list_tasks(ctx: &Ctx<'_>, keys: &[&str], why: &str) -> Option<Fix> {
    if keys.is_empty() || ctx.project().is_none() {
        return None;
    }
    let query = keys.join(" ");
    // query 有长度上限：放不下就交给调用方的兜底。
    if query.chars().count() > 500 {
        return None;
    }
    Some(Fix::Reread {
        call: call(
            ctx,
            "atm_task_list",
            obj(json!({"query": query, "limit": keys.len().min(100)})),
        ),
        why: why.into(),
    })
}

/// ATM-T-1211：等待中、阻塞中的任务直接 complete 被状态门挡下、服务说要先 start 时，给出一次原子的
/// `[start, complete]`（原 complete 带的 note、evidence、checklist 照留），不是只给 start、做完再试一次。
/// 只处理单条 complete 的原调用；批里有别的条目时交给通常的出路。
fn start_then_complete(e: &DomainError, ctx: &Ctx<'_>) -> Option<Fix> {
    let next = e.details.get("next")?.as_object()?;
    if next.get("operation").and_then(Value::as_str) != Some("start") {
        return None;
    }
    let key = ctx.task_key(e)?;
    if op_of(ctx, &key).as_deref() != Some("complete") {
        return None;
    }
    let mut item: Map<String, Value> = match ctx.args.get("items").and_then(Value::as_array) {
        Some(list) => match list.as_slice() {
            [Value::Object(one)] => one.clone(),
            _ => return None,
        },
        // 顶层写法：只搬一条 patch 自己的字段。根上还有 project、session、op_id，以及桥补上的
        // expected_target（resolve 的结果，只能在根上）；搬进 items 就过不了 schema，fix 退回重读。
        None => {
            let names = tools::patch_item_names();
            ctx.args
                .iter()
                .filter(|(k, _)| names.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        }
    };
    // 调用方给的版本保护的是起始状态：挪到 start 上；complete 不带版本，靠批内接力拿 start 之后的版本
    // （peer r1 P1-01：留在 complete 上，start 推了一次版本，complete 必然 VERSION_CONFLICT）。
    let mut start = obj(json!({"task_key": key, "operation": "start"}));
    if let Some(v) = item.remove("expected_version") {
        start.insert("expected_version".into(), v);
    }
    // 接管过期领取的意图同理属于 start（peer r2 P2-05）；start 之后领取已在本会话，complete 不需要它。
    if let Some(v) = item.remove("takeover_stale") {
        start.insert("takeover_stale".into(), v);
    }
    Some(Fix::Call {
        call: call(ctx, "atm_task_patch", obj(json!({"items": [start, item]}))),
        why:
            "等待或阻塞中的任务要先 start 才能 complete：这一次调用在同一事务里先 start 再 complete"
                .into(),
    })
}

/// ATM-T-1191：completed 却还攥着在做的任务。能直接照做的出路是改成 paused（给每个写交接、照常释放）；
/// 真做完了的，先逐个 complete 再结束——那几个 key 在 why 和 detail.items 里。
fn g_unfinished(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    let keys: Vec<&str> = e
        .details
        .get("items")?
        .as_array()?
        .iter()
        .filter_map(|i| i["task_key"].as_str())
        .collect();
    Some(Fix::Call {
        call: original(ctx, |a| {
            a.insert("outcome".into(), json!("paused"));
        }),
        why: format!(
            "{} 还没结束：真做完了就先逐个 complete（带证据）再 atm_end；没做完就按这个调用以 paused 结束，下一个会话从 brief 的 stale 接回",
            keys.join("、")
        ),
    })
}

/// 没有会话：补上 begin 返回的 session（A3）。
fn g_session_required(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    let why = if e.details.contains_key("connection_sessions") {
        "这条连接上 ATM 无法可靠确定当前是哪个对话，每次调用都要带 session：用你 atm_begin 拿到的那个\
         （connection_sessions 列出这条连接上在线的会话，可凭项目、目录、持有的任务认出自己）；\
         认不出就 atm_begin(cwd, resume:false) 开新会话，别借用别人的"
    } else {
        "带上 atm_begin 返回的 session；还没开会话就先 atm_begin"
    };
    Some(add_param(ctx, "session", why))
}

/// 承载多个对话的连接上报 SESSION_REQUIRED 时，附上这条连接上在线的会话（ATM-T-1210）。
/// 单对话客户端有默认 session，不会走到这里；查不到或出错时原样返回，不让附加信息挡住错误本身。
fn with_connection_sessions(e: DomainError, ctx: &Ctx<'_>) -> DomainError {
    if e.code != ErrorCode::SESSION_REQUIRED
        || crate::write::single_conversation(ctx.principal.client_group())
    {
        return e;
    }
    let Some(group) = ctx.principal.client_group() else {
        return e;
    };
    let project = ctx.str("project").filter(|p| p.trim() != "*");
    let project = project.as_deref();
    match ctx
        .svc
        .connection_sessions(ctx.principal, group, project, 5)
    {
        Ok(list) if !list.is_empty() => e.detail("connection_sessions", list),
        _ => e,
    }
}

/// session 不存在：知道是哪个 Agent 就重新 begin（resume:auto 会接上能接的）；不知道就换一个有效的 session。
fn g_session_not_found(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    if let Some(fix) = begin_needs_cwd(ctx) {
        return Some(fix);
    }
    let Some(mut c) = begin(ctx, Map::new()) else {
        return Some(add_param(
            ctx,
            "session",
            "这个 session 不存在：换成 atm_begin 返回的 session",
        ));
    };
    if let Some(m) = c.arguments.as_object_mut() {
        m.remove("session");
        // 指名要接续的那个不存在：带着它重试还是同一个错误。
        let missing = e.details.get("session_id").and_then(Value::as_str);
        let named = m.get("predecessor_session_id").and_then(Value::as_str);
        if named.map(str::trim) == missing {
            m.remove("predecessor_session_id");
        }
    }
    Some(Fix::Call {
        call: c,
        why: "这个 session 不存在：重新 atm_begin，用返回的 session".into(),
    })
}

/// 后继不唯一：候选里挑一个，按服务说的参数（session 或 predecessor_session_id）带上。
fn g_ambiguous(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    let first = e.details.get("candidates")?.as_array()?.first()?;
    let id = first
        .as_str()
        .or_else(|| first["session"].as_str())
        .or_else(|| first["id"].as_str())?;
    let fix_call = match e.details.get("resolution").and_then(Value::as_str) {
        Some("predecessor_session_id") => begin(
            ctx,
            obj(json!({"predecessor_session_id": id, "resume": true})),
        )?,
        _ => original(ctx, |m| {
            m.insert("session".into(), json!(id));
        }),
    };
    Some(Fix::Call {
        call: fix_call,
        why: "有多个候选：用 candidates 里的第一个，不对就换另一个".into(),
    })
}

/// 装编号的参数（工具 schema 里引用任务、记录、评审的字段）：整个值就是一个编号，或是编号的数组。
const KEY_FIELDS: &[&str] = &[
    "task_key",
    "parent_key",
    "parent",
    "request_key",
    "review_task_key",
    "work_item_key",
    "depends_on",
    "discovered_from",
    "duplicate_of",
    "superseded_by",
    "supersedes",
];

/// 编号查询的参数：列表与搜索的 `query`。服务只在**整句都是编号**时才按编号解析（不像编号的段落让整句按文字查），
/// 所以歧义只会来自其中某个编号段落：按空白与逗号、顿号切开，只换等于歧义编号的那一段，分隔符与其他段落原样保留。
const QUERY_FIELDS: &[&str] = &["query"];

/// 一个编号引用在哪：装编号的参数、编号查询的参数，或证据里**结构化**的任务、记录引用
/// （`{kind: atm_task|atm_record, value}` 的 `value`）。纯文本证据（`Evidence::Text`）、`note`、标题、正文等一律不动。
#[derive(Clone, Copy, PartialEq)]
enum KeySlot {
    Key,
    Query,
    None,
}

fn key_slot(object: &Map<String, Value>, field: &str) -> KeySlot {
    let evidence_ref = object
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|k| matches!(k, "atm_task" | "atm_record"));
    if KEY_FIELDS.contains(&field) || (evidence_ref && field == "value") {
        KeySlot::Key
    } else if QUERY_FIELDS.contains(&field) {
        KeySlot::Query
    } else {
        KeySlot::None
    }
}

/// 查询里等于 `same` 的编号段落换成 `key`，其余字符原样；返回换没换过。
fn swap_query_tokens(query: &str, same: &dyn Fn(&str) -> bool, key: &str) -> Option<String> {
    let mut out = String::with_capacity(query.len());
    let mut token = String::new();
    let mut changed = false;
    let mut flush = |token: &mut String, out: &mut String| {
        if !token.is_empty() {
            if same(token) {
                out.push_str(key);
                changed = true;
            } else {
                out.push_str(token);
            }
            token.clear();
        }
    };
    for ch in query.chars() {
        if ch.is_whitespace() || matches!(ch, ',' | '，' | '、') {
            flush(&mut token, &mut out);
            out.push(ch);
        } else {
            token.push(ch);
        }
    }
    flush(&mut token, &mut out);
    changed.then_some(out)
}

/// 编号有不止一种含义（规格 §6.7.3），fix 只在这一处生成：
/// - `PROJECT_CODE`：原调用带上第一个候选的 `project` 重试，编号不动；
/// - 其余（`RENUMBERED`、`SUFFIX`）：把原调用里编号引用（[`key_slot`]）中等于 `details.input` 的编号换成第一个候选的
///   可直接写的编号；被换的是操作目标 `task_key` 时，同一对象里的 `expected_version` 换成候选的当前版本。
fn g_key_ambiguous(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    let input = e.details.get("input")?.as_str()?;
    let first = e.details.get("candidates")?.as_array()?.first()?;
    if e.reason == Some("PROJECT_CODE") {
        let project = first["project"].as_str()?;
        return Some(Fix::Call {
            call: original(ctx, |m| {
                m.insert("project".into(), json!(project));
            }),
            why: format!(
                "编号 {input} 可以是不止一个项目的：按 candidates 里的第一个项目（{project}）重试"
            ),
        });
    }
    let key = first["key"].as_str()?;
    let version = first.get("version").filter(|v| v.is_i64()).cloned();
    let same = |s: &str| s.trim().eq_ignore_ascii_case(input.trim());
    /// 换掉子树里编号引用中等于 `input` 的编号，返回换没换过。
    fn swap(
        v: &mut Value,
        same: &dyn Fn(&str) -> bool,
        key: &str,
        version: Option<&Value>,
    ) -> bool {
        match v {
            Value::Object(m) => {
                let slots: Vec<(String, KeySlot)> =
                    m.keys().map(|k| (k.clone(), key_slot(m, k))).collect();
                let (mut any, mut target) = (false, false);
                for (name, slot) in slots {
                    let Some(x) = m.get_mut(&name) else {
                        continue;
                    };
                    match (slot, x) {
                        (KeySlot::Key, Value::String(s)) if same(s) => {
                            *s = key.to_owned();
                            any = true;
                            target |= name == "task_key";
                        }
                        (KeySlot::Key, Value::Array(list)) => {
                            for i in list.iter_mut() {
                                if let Value::String(s) = i
                                    && same(s)
                                {
                                    *s = key.to_owned();
                                    any = true;
                                }
                            }
                        }
                        (KeySlot::Query, Value::String(s)) => {
                            if let Some(next) = swap_query_tokens(s, same, key) {
                                *s = next;
                                any = true;
                            }
                        }
                        (_, other) => any |= swap(other, same, key, version),
                    }
                }
                if target && let (Some(v), Some(slot)) = (version, m.get_mut("expected_version")) {
                    *slot = v.clone();
                }
                any
            }
            Value::Array(list) => list.iter_mut().fold(false, |any, x| {
                // 每一项都要换（不能短路）。
                let here = swap(x, same, key, version);
                any | here
            }),
            _ => false,
        }
    }
    let mut args = Value::Object(ctx.args.clone());
    if !swap(&mut args, &same, key, version.as_ref()) {
        return None;
    }
    Some(Fix::Call {
        call: call(ctx, ctx.tool.name, obj(args)),
        why: format!(
            "编号 {input} 有不止一种含义：按 candidates 里的第一个（{key}）重试，不对就换另一个"
        ),
    })
}

fn g_identity_mismatch(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    let mut c = begin(ctx, obj(json!({"resume": false})))?;
    if let Some(m) = c.arguments.as_object_mut() {
        m.remove("session");
        m.remove("predecessor_session_id");
    }
    Some(Fix::Call {
        call: c,
        why: "身份对不上：开一个新的会话".into(),
    })
}

/// 项目代码打错：用最像的那个；begin 找不到项目：允许建项目。
fn g_project_not_found(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    if let Some(code) = e
        .details
        .get("did_you_mean")
        .and_then(|d| d.as_array().and_then(|a| a.first()).or(Some(d)))
        .and_then(Value::as_str)
    {
        return Some(Fix::Call {
            call: original(ctx, |m| {
                m.insert("project".into(), json!(code));
            }),
            why: format!("没有这个项目，最像的是 {code}"),
        });
    }
    // begin 是按目录认项目的：写错的、想新建的，去掉 project 都走得通。
    if ctx.tool.name == "atm_begin" && ctx.args.contains_key("cwd") {
        return Some(Fix::Call {
            call: original(ctx, |m| {
                m.remove("project");
            }),
            why: format!(
                "{}：不带 project，按 cwd 认{}",
                e.message,
                if ctx.args.get("allow_project_create") == Some(&json!(true)) {
                    "；还没有就按目录名新建"
                } else {
                    ""
                }
            ),
        });
    }
    Some(add_param(ctx, "project", &e.message))
}

/// 另一台电脑还领着的：等领取过期再拿过来。其余按服务给的下一步。
fn g_claimed(e: &DomainError, ctx: &Ctx<'_>, s: Option<&Value>) -> Option<Fix> {
    if let Some(ms) = e.details.get("retry_after_ms").and_then(Value::as_u64) {
        return Some(Fix::Wait {
            retry_after_ms: ms,
            call: next_call(e, ctx),
        });
    }
    g_next(e, ctx, s)
}

fn g_project_required(e: &DomainError, ctx: &Ctx<'_>, s: Option<&Value>) -> Option<Fix> {
    g_next(e, ctx, s).or_else(|| {
        // 同步来的项目里挑一个（ADR-021）。
        if e.reason == Some("SYNCED_PROJECT_UNBOUND") {
            return Some(add_param(ctx, "project", &e.message));
        }
        let first = e.details.get("candidates")?.as_array()?.first()?.as_str()?;
        Some(Fix::Call {
            call: original(ctx, |m| {
                m.insert("project".into(), json!(first));
            }),
            why: "session 同时出现在多个项目里：显式带上 project（candidates 里挑）".into(),
        })
    })
}

/// 领取过期需要接管：release 带 takeover_stale 与当前版本。
fn g_claim_owner(e: &DomainError, ctx: &Ctx<'_>, state: Option<&Value>) -> Option<Fix> {
    let mut c = next_call(e, ctx)?;
    let key = ctx.task_key(e)?;
    if c.name == "atm_task_patch"
        && let (Some(m), Some(v)) = (
            item_mut(&mut c.arguments, &key),
            state.map(|s| s["version"].clone()),
        )
    {
        m.insert("expected_version".into(), v);
    }
    Some(Fix::Call {
        call: c,
        why: "领取已过期：先接管释放，再领取".into(),
    })
}

fn g_idempotency(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    let op_id = ctx.str("op_id")?;
    let project = ctx.project()?;
    let _ = e;
    Some(Fix::Reread {
        call: call(
            ctx,
            "atm_search",
            obj(json!({"project": project, "op_id": op_id})),
        ),
        why: "这个 op_id 已经用在别的内容上：先回查它做了什么；确认是一笔新操作才换 op_id".into(),
    })
}

fn g_too_large(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    let max = ctx.tool.fields.iter().find_map(|f| match (f.name, f.ty) {
        ("max_chars", crate::schema::Ty::Int { max, .. }) => Some(max),
        _ => None,
    })?;
    let now = ctx.args.get("max_chars").and_then(Value::as_i64);
    if now.is_some_and(|n| n >= max) {
        return None;
    }
    Some(Fix::Call {
        call: original(ctx, |m| {
            m.insert("max_chars".into(), json!(max));
            m.remove("cursor");
        }),
        why: "放大 max_chars 再读".into(),
    })
}

fn g_dependency(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    // ATM-T-1211：列出没完成的那几个前置（状态与版本），不是泛泛地列就绪任务。
    let keys: Vec<&str> = e
        .details
        .get("dependencies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| d["task_key"].as_str())
        .collect();
    list_tasks(
        ctx,
        &keys,
        "前置还没完成（列出了它们的状态与版本）：先把它们做完，或者 edit 去掉这条依赖，再回来",
    )
    .or_else(|| {
        Some(Fix::Call {
            call: call(ctx, "atm_task_list", obj(json!({"ready_only": true}))),
            why: "前置任务还没完成：先做就绪的任务".into(),
        })
    })
}

fn g_work_item_not_found(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    let key = ctx.task_key(e)?;
    ctx.project()?;
    Some(Fix::Reread {
        call: call(ctx, "atm_task_list", obj(json!({"query": key}))),
        why: "没有这个任务：按关键字找一下".into(),
    })
}

fn g_record_not_found(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    let project = ctx.project()?;
    Some(Fix::Reread {
        call: call(
            ctx,
            "atm_search",
            obj(json!({"project": project, "list": "records"})),
        ),
        why: "没有这条记录：列出现有记录".into(),
    })
}

fn g_blocked_reason(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    field(ctx.tool, "blocked_reason")?;
    Some(add_param(ctx, "blocked_reason", "block 要写清阻塞原因"))
}

fn g_waiting_for(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    field(ctx.tool, "waiting_for")?;
    Some(add_param(ctx, "waiting_for", "wait_* 要写清在等什么"))
}

fn g_project_param(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    Some(add_param(ctx, "project", &e.message))
}

fn g_drop_cursor(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    ctx.args.get("cursor")?;
    Some(Fix::Call {
        call: original(ctx, |m| {
            m.remove("cursor");
        }),
        why: "游标失效：不带 cursor 从头读".into(),
    })
}

fn g_drop_op_id(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    Some(Fix::Call {
        call: original(ctx, |m| {
            m.remove("op_id");
        }),
        why: "op_id 不合法：省略它，由 ATM 签发".into(),
    })
}

fn g_slug_conflict(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    let id = e.details.get("holder_id")?.as_str()?;
    Some(Fix::Reread {
        call: call(
            ctx,
            "atm_knowledge_get",
            obj(json!({"id": id, "for_edit": true})),
        ),
        why: "这个 slug 已经有条目：取它的编辑版，按更新（带 id 与 expected_revision_id）保存"
            .into(),
    })
}

fn g_restored(e: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    Some(match reread(e, ctx) {
        Fix::Reread { call, .. } => Fix::Reread {
            call,
            why: "数据被恢复到较早的版本：先读现状，不要盲目重做".into(),
        },
        other => other,
    })
}

fn g_target_changed(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    Some(Fix::Call {
        // 不带上下文的原调用，也就是一次新签发。
        call: original(ctx, unsign),
        why: "写入目标变了：不带旧的目标重新发起，是否发起由你决定".into(),
    })
}

/// ATM-T-1278：review_request 的 `note` 就是重新评估。占位要换成真实的评估再调。
pub const REEVALUATION_NOTE: &str =
    "重新评估：<缩范围 / 接受风险并写进文档 / 换方案 / 请用户决定>，理由：<为什么>";

fn g_reevaluate(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    if !ctx.is("atm_task_patch") {
        return None;
    }
    let note = json!(REEVALUATION_NOTE);
    Some(Fix::Call {
        // review_request 是复合操作，只能单条：顶层或 items 里唯一的那条。
        call: original(ctx, |m| match m.get_mut("items") {
            Some(Value::Array(items)) => {
                if let Some(Value::Object(first)) = items.first_mut() {
                    first.insert("note".into(), note);
                }
            }
            _ => {
                m.insert("note".into(), note);
            }
        }),
        why: "已连续两轮 CHANGES_REQUESTED：先想清楚这一轮怎么收（缩范围、接受风险、换方案或请用户决定），把结论写进 note 再发起".into(),
    })
}

fn g_retry_same(_: &DomainError, ctx: &Ctx<'_>, _: Option<&Value>) -> Option<Fix> {
    ctx.args.get("op_id")?;
    Some(Fix::Call {
        call: original(ctx, |_| {}),
        why: "结果未知：用同一个 op_id 原样重试，已经写入的会按重放返回".into(),
    })
}

/// 码 → 生成器。U-4：`ErrorCode::ALL` 里每个码都要有一项（静态检查）。
pub static GENERATORS: &[(ErrorCode, Gen)] = {
    use ErrorCode as C;
    &[
        // 参数与形状
        (C::INVALID_ARGUMENT, g_invalid_argument),
        (C::VALIDATION_ERROR, g_validation),
        (C::BLOCKED_REASON_REQUIRED, g_blocked_reason),
        (C::WAITING_FOR_REQUIRED, g_waiting_for),
        (C::INVALID_PROJECT_CODE, g_project_param),
        (C::INVALID_WORK_ITEM_KEY, g_work_item_not_found),
        (C::KEY_AMBIGUOUS, g_key_ambiguous),
        (C::INVALID_CURSOR, g_drop_cursor),
        (C::CONTINUATION_CONFLICT, g_drop_cursor),
        (C::OPERATION_ID_INVALID, g_drop_op_id),
        (C::RESULT_TOO_LARGE, g_too_large),
        // 版本与状态
        (C::VERSION_CONFLICT, g_version_conflict),
        (C::EXPECTED_VERSION_REQUIRED, g_next),
        (C::INVALID_TRANSITION, g_next),
        (C::COMPLETION_GATE_FAILED, g_gate),
        (C::WORK_ITEM_TERMINAL, g_next),
        (C::DEPENDENCY_NOT_READY, g_dependency),
        (C::DEPENDENCY_CYCLE, g_reread),
        (C::HIERARCHY_CYCLE, g_reread),
        (C::HIERARCHY_DEPTH, g_reread),
        (C::PLANNING_TARGET_CLOSED, g_reread),
        (C::IMMUTABLE_RECORD, g_record_not_found),
        // 领取
        (C::CLAIM_NOT_OWNED, g_next),
        (C::TASK_ALREADY_CLAIMED, g_claimed),
        (C::CLAIM_OWNER_REQUIRED, g_claim_owner),
        // 找不到
        (C::WORK_ITEM_NOT_FOUND, g_work_item_not_found),
        (C::DEPENDENCY_REF_NOT_FOUND, g_reread),
        (C::PARENT_REF_NOT_FOUND, g_reread),
        (C::DISCOVERED_FROM_REF_NOT_FOUND, g_reread),
        (C::MILESTONE_NOT_FOUND, g_reread),
        (C::MILESTONE_OBJECTIVE_MISMATCH, g_reread),
        (C::OBJECTIVE_NOT_FOUND, g_reread),
        (C::OBJECTIVE_REQUIRED, g_reread),
        (C::RECORD_NOT_FOUND, g_record_not_found),
        (C::PROGRESS_NOT_FOUND, g_reread),
        (C::OPERATION_NOT_FOUND, g_reread),
        (C::NOT_FOUND, g_reread),
        (C::CHECKLIST_NOT_FOUND, g_reread),
        (C::CHECKLIST_TASK_MISMATCH, g_reread),
        // 检查项与评审
        (C::CANDIDATE_HASH_MISMATCH, g_reread),
        (C::REVIEWER_REQUIRED, g_next),
        (C::REVIEWER_SESSION_REQUIRED, g_next),
        (C::REVIEW_IDENTITY_MISMATCH, g_next),
        (C::REVIEW_TASK_INVALID, g_reread),
        (C::REVIEW_TASK_CLOSED, g_reread),
        (C::REVIEW_ALREADY_SUBMITTED, g_reread),
        (C::REVIEW_BINDING_MISMATCH, g_reread),
        (C::REVIEW_CHECKLIST_CLOSED, g_reread),
        (C::REVIEW_REQUEST_CONFLICT, g_reread),
        (C::REVIEW_REQUEST_NOT_FOUND, g_reread),
        (C::REVIEW_REQUEST_REQUIRES_SESSION, g_session_required),
        (C::REVIEW_SELF_NOT_ALLOWED, g_ask_user),
        (C::REVIEW_REEVALUATION_REQUIRED, g_reevaluate),
        // 会话
        (C::SESSION_REQUIRED, g_session_required),
        (C::SESSION_NOT_FOUND, g_session_not_found),
        (C::SESSION_CLOSED, g_next),
        (C::SESSION_NOT_RETIRED, g_next),
        (C::UNFINISHED_CLAIMS, g_unfinished),
        (C::SESSION_SUCCESSOR_AMBIGUOUS, g_ambiguous),
        (C::SESSION_SUCCESSOR_AGENT_MISMATCH, g_identity_mismatch),
        (C::SESSION_SUCCESSOR_IDENTITY_MISMATCH, g_identity_mismatch),
        // 项目
        (C::PROJECT_NOT_FOUND, g_project_not_found),
        (C::PROJECT_REQUIRED, g_project_required),
        (C::PROJECT_ALREADY_EXISTS, g_reread),
        (C::PROJECT_CODE_CONFLICT, g_project_param),
        (C::PROJECT_CODE_EXHAUSTED, g_ask_user),
        (C::PROJECT_PATH_CONFLICT, g_ask_user),
        (C::PROJECT_LIFECYCLE_CONFLICT, g_reread),
        (C::PROJECT_DB_UNAVAILABLE, g_ask_user),
        (C::PROJECT_DB_QUICK_CHECK_FAILED, g_ask_user),
        (C::PROJECT_META_MISSING, g_ask_user),
        (C::PROJECT_RESTORE_REQUEST_DECIDED, g_reread),
        (C::PROJECT_RESTORE_REQUEST_NOT_FOUND, g_reread),
        (C::PROJECT_UPDATE_DRAFT_NOT_FOUND, g_reread),
        (C::PROJECT_UPDATE_NOT_FOUND, g_reread),
        // 幂等、恢复、目标
        (C::IDEMPOTENCY_CONFLICT, g_idempotency),
        (C::OPERATION_UNDONE_BY_RESTORE, g_restored),
        (C::SCOPE_RESTORED, g_restored),
        (C::TARGET_CHANGED, g_target_changed),
        (C::RESULT_UNKNOWN, g_retry_same),
        // 忙与不可用
        (C::STORE_BUSY, g_wait),
        (C::SERVICE_UNAVAILABLE, g_wait),
        (C::DATABASE_DAMAGED, g_ask_user),
        (C::INVALID_RESPONSE, g_wait),
        (C::KNOWLEDGE_UNAVAILABLE, g_wait),
        // 知识
        (C::KNOWLEDGE_SLUG_CONFLICT, g_slug_conflict),
        // 只有用户能做的
        (C::USER_AUTHORIZATION_REQUIRED, g_ask_user),
        (C::PRINCIPAL_CAPABILITY_DENIED, g_ask_user),
        (C::FORBIDDEN, g_ask_user),
        (C::UNAUTHORIZED, g_ask_user),
        (C::METHOD_NOT_ALLOWED, g_ask_user),
        (C::MCP_CLIENT_UNSUPPORTED, g_ask_user),
        (C::COMMAND_EXPIRED, g_ask_user),
        (C::IMPORT_OBJECTIVE_MISSING, g_ask_user),
        (C::IMPORT_SOURCE_CHANGED, g_ask_user),
        (C::SAVED_VIEW_NAME_REQUIRED, g_ask_user),
        (C::SETTING_KEY_INVALID, g_ask_user),
        (C::NOTIFICATION_MODE_INVALID, g_ask_user),
        // 加密密钥库（ADR-020 §7）：都要用户在桌面端处理。
        (C::VAULT_UNAVAILABLE, g_ask_user),
        (C::VAULT_NAME_TAKEN, g_ask_user),
        (C::VAULT_ITEMS_FULL, g_ask_user),
        (C::VAULT_ITEM_TOO_LARGE, g_ask_user),
        (C::VAULT_AUDIT_UNAVAILABLE, g_wait),
        (C::VAULT_CLIPBOARD_UNAVAILABLE, g_wait),
        (C::VAULT_EXPORT_PATH_REFUSED, g_ask_user),
        // 授权命令与运行只经 `atm_secret`（WI-05）：在那之前请用户处理；WI-05 把 `NONE` 改成一次可直接执行的
        // `atm_secret(op:"request")`，WI-04 给 SECRET_VALUE_IN_TEXT 换成「改成 vault:<条目名>」的原调用。
        (C::SECRET_COMMAND_NOT_GRANTED, g_ask_user),
        (C::SECRET_COMMAND_INVALID, g_ask_user),
        (C::SECRET_ITEM_MISSING, g_wait),
        (C::SECRET_RUN_LIMIT, g_wait),
        (C::SECRET_RUN_NOT_FOUND, g_ask_user),
        (C::SECRET_REQUEST_LIMIT, g_ask_user),
        (C::SECRET_VALUE_IN_TEXT, g_ask_user),
        (C::PROJECT_PATH_UNBOUND, g_ask_user),
        (C::COUNTER_NOT_FOUND, g_ask_user),
        (C::BACKUP_FILE_MISSING, g_ask_user),
        (C::BACKUP_HASH_MISMATCH, g_ask_user),
        (C::BACKUP_INTEGRITY_FAILED, g_ask_user),
        (C::BACKUP_MANIFEST_MISMATCH, g_ask_user),
        (C::BACKUP_MANIFEST_MISSING, g_ask_user),
        (C::BACKUP_NOT_FOUND, g_ask_user),
        (C::BACKUP_PROJECT_IDENTITY_MISMATCH, g_ask_user),
        (C::BACKUP_RESTORE_SCOPE_UNSUPPORTED, g_ask_user),
        (C::AGENT_DOCS_MISSING, g_ask_user),
        (C::AGENT_GUIDE_MISSING, g_ask_user),
        (C::AGENT_RULE_MODIFIED_REQUIRES_REPAIR, g_ask_user),
        (C::AGENT_RULE_NEEDS_EXPLICIT_UPDATE, g_ask_user),
        (C::AGENT_SKILLS_MISSING, g_ask_user),
        (C::AGENT_SKILL_MISSING, g_ask_user),
        (C::AGENT_SKILL_MODIFIED_REQUIRES_REPAIR, g_ask_user),
        // ATM 自身的问题（Agent 只能转告用户）
        (C::DUPLICATE_TOOL_DEFINITION, g_ask_user),
        (C::EXTERNAL_NAME_MISSING, g_ask_user),
        (C::INVALID_TOOL_DESCRIPTION, g_ask_user),
        (C::MIGRATION_FILE_MISSING, g_ask_user),
        (C::MIGRATION_GAP, g_ask_user),
        (C::MIGRATION_HASH_MISMATCH, g_ask_user),
        (C::MIGRATION_HASH_ORIGIN, g_ask_user),
        (C::MIGRATION_HISTORY_GAP, g_ask_user),
        (C::MIGRATION_NAME_MISMATCH, g_ask_user),
        (C::MIGRATION_PLAN_EMPTY, g_ask_user),
        (C::SQLITE_FTS5_TRIGRAM_REQUIRED, g_ask_user),
        (C::SQLITE_VERSION_UNSAFE, g_ask_user),
        (C::INTERNAL_ERROR, g_internal),
    ]
};
