//! MCP 工具 → 服务入口（W4c 读工具；写工具在 W4d）。参数已经过 [`crate::schema`] 校验与规范化，
//! 这里只做字段映射、省略项的推断（R11 A3：project 按最终生效的 session 推出）和错误装信封。

use crate::Agent;
use crate::mcp::Handler;
use crate::schema::{Checked, Tool};
use atm_domain::error::{Committed, DomainError, Envelope, ErrorCode};
use atm_domain::principal::Principal;
use atm_domain::text::js_trim;
use atm_service::read::{
    BriefRequest, DeltaRequest, KnowledgeGetRequest, KnowledgeSearchRequest, Part,
    ReconcileRequest, SearchRequest, TaskGetRequest, TaskListRequest, TaskSort, TaskView,
};
use atm_service::write::Service;
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// 目录形态默认的预算：现有七十来条，每条（id、标题、截短的使用场景、标签）两三百字，要一次放下。
const CATALOG_MAX_CHARS: i64 = 24_000;

/// Agent 面：一个服务实例上的全部 MCP 工具。
pub struct Surface {
    pub(crate) svc: Arc<Service>,
}

impl Surface {
    pub fn new(svc: Arc<Service>) -> Arc<Surface> {
        Arc::new(Surface { svc })
    }

    /// 交给 [`crate::mcp::routes`] 的处理器。
    pub fn handler(self: &Arc<Surface>) -> Handler {
        let me = self.clone();
        Arc::new(
            move |agent: &Agent, tool: &'static Tool, checked: Checked| {
                me.call(&agent.0, tool, checked)
            },
        )
    }

    pub(crate) fn call(
        &self,
        p: &Principal,
        tool: &'static Tool,
        checked: Checked,
    ) -> Result<Value, Envelope> {
        let defaulted = self.connection_session(p, tool, &checked.args);
        let a = Args(defaulted.as_ref().unwrap_or(&checked.args));
        let out = match tool.name {
            "atm_brief" => self.brief(p, &a).inspect(|_| self.touch(p, &a)),
            "atm_task_list" => self.task_list(p, &a).inspect(|_| self.touch(p, &a)),
            "atm_task_get" => self.task_get(p, &a).inspect(|_| self.touch(p, &a)),
            "atm_search" => self.search(p, &a),
            "atm_knowledge_search" => self.knowledge_search(p, &a),
            "atm_knowledge_get" => self.knowledge_get(p, &a),
            "atm_delta" => self.delta(p, &a),
            _ => return self.write(p, tool, &a, &checked.normalized),
        };
        out.map_err(|e| self.envelope(p, tool, &checked.args, e, Committed::No))
    }

    /// 带出路与状态的错误信封（W4e，[`crate::fix`]）。
    pub(crate) fn envelope(
        &self,
        p: &Principal,
        tool: &'static Tool,
        args: &Map<String, Value>,
        e: DomainError,
        committed: Committed,
    ) -> Envelope {
        crate::fix::envelope(
            e,
            committed,
            &crate::fix::Ctx {
                svc: &self.svc,
                principal: p,
                tool,
                args,
            },
        )
    }

    /// 要项目的读（`atm_brief`、`atm_task_list`、`atm_task_get`、可调用的旧名 `atm_delta`，以及按列表或 op_id
    /// 回查的 `atm_search`）既没带 project 也没带 session 时，用本连接的默认 session
    /// （与写入经 resolve 拿到的同一个，A1：只给白名单单对话客户端）。上下文压缩后照 instructions 调
    /// 无参的 brief 就能拿回 working set，不用再找 session（U-2 W7）。其余情况原样不动。
    fn connection_session(
        &self,
        p: &Principal,
        tool: &'static Tool,
        args: &Map<String, Value>,
    ) -> Option<Map<String, Value>> {
        // 要项目的读（U-1：W4 里 Claude Code 不带 session 调 task_get 拿检查项 id）。atm_search 只有
        // 列表与操作回查要项目，全文搜索不受影响。atm_delta 不在 tools/list 里，但旧名仍可调用：
        // 照 2.x 的恢复流程调它的 Agent 同样不带 session。
        let needs_project = match tool.name {
            "atm_brief" | "atm_task_list" | "atm_task_get" | "atm_delta" => true,
            "atm_search" => args.contains_key("list") || args.contains_key("op_id"),
            _ => false,
        };
        if !needs_project || args.contains_key("session") || args.contains_key("project") {
            return None;
        }
        let single = crate::write::single_conversation(p.client_group());
        let session = self.svc.connection_session(p, single).ok().flatten()?;
        let mut filled = args.clone();
        filled.insert("session".into(), Value::String(session));
        Some(filled)
    }

    /// owner 的读也续租（R11 P3）：读成功、而且带着读者自己的 session 时，刷新心跳并给它的领取续租。
    /// 尽力而为：续租失败（例如存储正忙）不影响这次读的结果，下一次读或写还会再续。
    fn touch(&self, p: &Principal, a: &Args<'_>) {
        if let Some(session) = a.str("session") {
            let _ = self.svc.touch_session(p, &session);
        }
    }

    /// 省略 project 时按 session 推出（R11 A3）；两者都没有就要先 begin 或补 session。
    pub(crate) fn project(&self, p: &Principal, a: &Args<'_>) -> Result<String, DomainError> {
        if let Some(project) = a.str("project") {
            return Ok(project);
        }
        match a.str("session") {
            Some(session) => Ok(self.svc.session_scope(p, &session)?.project),
            None => Err(DomainError::new(
                ErrorCode::SESSION_REQUIRED,
                "没有 project，也没有可以推出项目的 session：先 atm_begin，或带上 project / session",
            )
            .detail("next", serde_json::json!({"operation": "begin"}))),
        }
    }

    fn brief(&self, p: &Principal, a: &Args<'_>) -> Result<Value, DomainError> {
        let project = self.project(p, a)?;
        let mut r = BriefRequest {
            session: a.str("session"),
            task_key: a.str("task_key"),
            since_seq: a.int("since_seq"),
            cursor: a.str("cursor"),
            include: a.strs("include"),
            ..BriefRequest::default()
        };
        if let Some(n) = a.usize("max_chars") {
            r.max_chars = n;
        }
        self.svc.brief(p, &project, &r)
    }

    fn task_list(&self, p: &Principal, a: &Args<'_>) -> Result<Value, DomainError> {
        // ATM-T-1207：project 写 * 就是跨全部项目。
        let all = a.str("project").as_deref().map(str::trim) == Some("*");
        let project = if all {
            String::new()
        } else {
            self.project(p, a)?
        };
        let mine_session = if a.bool("mine") {
            Some(a.str("session").ok_or_else(|| {
                DomainError::new(
                    ErrorCode::SESSION_REQUIRED,
                    "mine:true 要知道是哪个会话：带上 session",
                )
            })?)
        } else {
            None
        };
        let mut r = TaskListRequest {
            status: a.str("status"),
            owner: a.str("owner"),
            parent_key: a.str("parent_key"),
            milestone_id: a.str("milestone_id"),
            ready_only: a.bool("ready_only"),
            query: a.str("query"),
            mine_session,
            cursor: a.str("cursor"),
            field_mask: a.strs("field_mask"),
            ..TaskListRequest::default()
        };
        if all {
            // 跨项目只按更新时间倒序、只出 core：没写 sort 就是 updated_desc；写了别的、或要别的视图（含
            // reconcile），交给服务明确拒绝。
            r.sort = match a.str("sort") {
                Some(s) => TaskSort::parse(&s).unwrap_or(TaskSort::Priority),
                None => TaskSort::UpdatedDesc,
            };
            if let Some(v) = a.str("view") {
                r.view = TaskView::parse(&v).unwrap_or(TaskView::Full);
            }
            if let Some(n) = a.usize("limit") {
                r.limit = n;
            }
            if let Some(n) = a.usize("max_chars") {
                r.max_chars = n;
            }
            return self.svc.task_list_all(p, &r);
        }
        if a.str("view").as_deref() == Some("reconcile") {
            // 对账视图只看 include_active、limit、cursor、field_mask、max_chars（与 2.x 相同）。
            let mut rr = ReconcileRequest {
                include_active: a.bool("include_active"),
                cursor: a.str("cursor"),
                field_mask: a.strs("field_mask"),
                ..ReconcileRequest::default()
            };
            if let Some(n) = a.usize("limit") {
                rr.limit = n;
            }
            if let Some(n) = a.usize("max_chars") {
                rr.max_chars = n;
            }
            return self.svc.reconcile(p, &project, &rr);
        }
        if let Some(view) = a.str("view").and_then(|v| TaskView::parse(&v)) {
            r.view = view;
        }
        if let Some(sort) = a.str("sort").and_then(|s| TaskSort::parse(&s)) {
            r.sort = sort;
        }
        if let Some(n) = a.usize("limit") {
            r.limit = n;
        }
        if let Some(n) = a.usize("max_chars") {
            r.max_chars = n;
        }
        self.svc.task_list(p, &project, &r)
    }

    /// 读单个任务落在哪个项目：显式 project；没有就看编号里的项目（本机确有它时）；再没有才按 session 推。
    /// 编号自己写着项目，读它不必先有会话，也不该因为带着别的项目的 session 就去错的项目里找。
    fn task_project(&self, p: &Principal, a: &Args<'_>) -> Result<String, DomainError> {
        if !a.has("project")
            && let Some(key) = a.str("task_key")
        {
            match self.svc.task_key_project(p, &key) {
                Ok(Some(code)) => return Ok(code),
                Ok(None) => {}
                // 两个项目都认得这个编号：有 session 就按它的项目读，没有才让调用方挑。
                Err(_) if a.has("session") => {}
                Err(e) => return Err(e),
            }
        }
        self.project(p, a)
    }

    fn task_get(&self, p: &Principal, a: &Args<'_>) -> Result<Value, DomainError> {
        let project = self.task_project(p, a)?;
        let mut r = TaskGetRequest::new(a.str("task_key").unwrap_or_default());
        if let Some(view) = a.str("view").and_then(|v| TaskView::parse(&v)) {
            r.view = view;
        }
        r.field_mask = a.strs("field_mask");
        r.cursor = a.str("cursor");
        r.last_progress = a.int("last_progress");
        if let Some(n) = a.usize("max_chars") {
            r.max_chars = n;
        }
        self.svc.task_get(p, &project, &r)
    }

    fn search(&self, p: &Principal, a: &Args<'_>) -> Result<Value, DomainError> {
        let mut r = SearchRequest {
            list: a.str("list"),
            project: a.str("project"),
            query: a.str("query"),
            op_id: a.str("op_id"),
            session: a.str("session"),
            cursor: a.str("cursor"),
            field_mask: a.strs("field_mask"),
            task_key: a.str("task_key"),
            ..SearchRequest::default()
        };
        // 列表与操作回查要项目：省略时按 session 推出。
        if r.project.is_none() && (r.list.is_some() || r.op_id.is_some()) && r.session.is_some() {
            r.project = Some(self.project(p, a)?);
        }
        // session 只有按 op_id 回查时起作用。begin 要求「之后每次调用都带上」，所以别的搜索带着它不算错，
        // 只是用不上（服务不收）。
        if r.op_id.is_none() {
            r.session = None;
        }
        if let Some(n) = a.usize("limit") {
            r.limit = n;
        }
        if let Some(n) = a.usize("max_chars") {
            r.max_chars = n;
        }
        self.svc.search(p, &r)
    }

    fn knowledge_search(&self, p: &Principal, a: &Args<'_>) -> Result<Value, DomainError> {
        let catalog = a.str("view").as_deref() == Some("catalog");
        let mut r = KnowledgeSearchRequest {
            query: a.str("query").unwrap_or_default(),
            tag: a.str("tag"),
            include_archived: a.bool("include_archived"),
            cursor: a.str("cursor"),
            catalog,
            ..KnowledgeSearchRequest::default()
        };
        if catalog {
            // 目录一行一百多字，现有的七十来条要一次放下。
            r.limit = atm_service::read::knowledge::MAX_CATALOG_LIMIT;
            r.max_chars = CATALOG_MAX_CHARS;
        }
        if let Some(n) = a.int("limit") {
            r.limit = n;
        }
        if let Some(n) = a.int("max_chars") {
            r.max_chars = n;
        }
        let mut out = self.svc.knowledge_search(p, &r)?;
        // 放宽之后还是 0 条：告诉 Agent 下一步，不只回一个空数组（ATM-T-1219）。它是提示，max_chars
        // 放不下时省略，不让回执超出调用方给的预算（peer ATM-T-1218 r1 F2）。
        if !catalog
            && !js_trim(&r.query).is_empty()
            && out["hits"].as_array().is_some_and(Vec::is_empty)
        {
            let mut with_next = out.clone();
            with_next["next"] = json!({
                "call": { "name": "atm_knowledge_search", "arguments": { "view": "catalog" } },
                "why": "没有条目含这些词。目录列出全部条目的标题和使用场景，从里面挑；都不相关就是库里还没有",
            });
            let len =
                serde_json::to_string(&with_next).map_or(usize::MAX, |s| s.encode_utf16().count());
            if i64::try_from(len).is_ok_and(|n| n <= r.max_chars) {
                out = with_next;
            }
        }
        Ok(out)
    }

    fn knowledge_get(&self, p: &Principal, a: &Args<'_>) -> Result<Value, DomainError> {
        let mut r = KnowledgeGetRequest::new(a.str("id").unwrap_or_default());
        r.for_edit = a.bool("for_edit");
        r.revision_id = a.str("revision_id");
        r.section = a.str("section");
        r.cursor = a.str("cursor");
        if a.str("part").as_deref() == Some("metadata") {
            r.part = Part::Metadata;
        }
        if let Some(n) = a.int("max_chars") {
            r.max_chars = n;
        }
        self.svc.knowledge_get(p, &r)
    }

    fn delta(&self, p: &Principal, a: &Args<'_>) -> Result<Value, DomainError> {
        let project = self.project(p, a)?;
        let mut r = DeltaRequest {
            since_seq: a.int("since_seq"),
            types: a.strs("types"),
            ..DeltaRequest::default()
        };
        if let Some(n) = a.usize("limit") {
            r.limit = n;
        }
        if let Some(n) = a.usize("max_chars") {
            r.max_chars = n;
        }
        self.svc.delta(p, &project, &r)
    }
}

/// 规范化之后的参数（键已是规范名，枚举已是规范写法，`null` 已去掉）。
pub(crate) struct Args<'a>(pub(crate) &'a Map<String, Value>);

impl<'a> Args<'a> {
    pub(crate) fn str(&self, k: &str) -> Option<String> {
        self.0.get(k).and_then(Value::as_str).map(str::to_owned)
    }

    pub(crate) fn int(&self, k: &str) -> Option<i64> {
        self.0.get(k).and_then(Value::as_i64)
    }

    pub(crate) fn usize(&self, k: &str) -> Option<usize> {
        self.int(k).and_then(|n| usize::try_from(n).ok())
    }

    pub(crate) fn bool(&self, k: &str) -> bool {
        self.0.get(k).and_then(Value::as_bool).unwrap_or(false)
    }

    pub(crate) fn strs(&self, k: &str) -> Vec<String> {
        self.0
            .get(k)
            .and_then(Value::as_array)
            .map(|v| {
                v.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn get(&self, k: &str) -> Option<&'a Value> {
        self.0.get(k)
    }

    pub(crate) fn has(&self, k: &str) -> bool {
        self.0.contains_key(k)
    }

    pub(crate) fn num(&self, k: &str) -> Option<f64> {
        self.0.get(k).and_then(Value::as_f64)
    }

    /// 布尔，省略时取 `default`。
    pub(crate) fn flag(&self, k: &str, default: bool) -> bool {
        self.0.get(k).and_then(Value::as_bool).unwrap_or(default)
    }

    /// nullable 字段：省略是 `None`，显式 `null` 是 `Some(None)`（清空）。有的客户端把参数都当字符串传，写不出
    /// JSON 的 null：空串和 `"null"`（不分大小写）同样是清空，不当成叫这个名字的任务或 Agent。
    pub(crate) fn nullable(&self, k: &str) -> Option<Option<String>> {
        Some(match self.0.get(k)?.as_str() {
            Some(s) if !js_trim(s).is_empty() && !js_trim(s).eq_ignore_ascii_case("null") => {
                Some(s.to_owned())
            }
            _ => None,
        })
    }

    /// 给了就是 `Some`（可以是空数组）。
    pub(crate) fn list(&self, k: &str) -> Option<Vec<String>> {
        self.0.get(k).map(|_| self.strs(k))
    }
}
