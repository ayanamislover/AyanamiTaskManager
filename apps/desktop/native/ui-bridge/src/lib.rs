//! ui-bridge（W5，03 §2.1、06 §2、10 R8）：界面 API 的进程内分发，以及 User 主体的唯一构造点。
//!
//! - React 界面照旧发 REST 形状的请求（`runtimeRequest({path, method, body})`）；这里按常量路由表
//!   （[`routes::UI_ROUTES`]）分发到服务，回给界面 2.0 TS daemon 的原样形状（06 T-COMPAT）。
//! - 请求在解析之前先核对：目标必须是 `/api/v1/` 下的相对路径（绝对 URL、`//`、`..`、编码的分隔符都拒绝），
//!   body 不超过 2 MiB，方法与路径都在表里（10 R8）。
//! - 错误是 2.0 的信封 `{error: {code, message, retryable, details?}, request_id}`：界面的客户端只认这个形状。
//! - User 主体只在这里（WebView、托盘）与 e2e 适配器里构造（P-003，`domain/tests/principal_guard.rs`）。
//!   WebView 的 `(generation, epoch)` 写进主体，投递应答时宿主再核对一次（03 U4、P-013）。

mod handlers;
mod input;
pub mod routes;
pub mod vault;

use atm_domain::error::{DomainError, Envelope, ErrorCode};
use atm_domain::principal::{Principal, UiSurface};
use atm_http::agent::Surface;
use atm_service::write::Service;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub use routes::{UI_ROUTES, UiRoute};

/// body 的上限（03 U7：先于解析检查）。
pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// 任何一条界面路由接受的最大请求体：密钥库带值的写入路由按 `FILE_MAX` 的 base64url 编码另算
/// （[`vault::WRITE_BODY_MAX`]），其余仍是 [`MAX_BODY_BYTES`]。宿主按这个数挡越界消息。
pub const MAX_ANY_BODY_BYTES: usize = if vault::WRITE_BODY_MAX > MAX_BODY_BYTES {
    vault::WRITE_BODY_MAX
} else {
    MAX_BODY_BYTES
};
/// 目标（路径加 query）的上限，与 2.0 宿主的 `runtime-request.ts` 一致。
pub const MAX_TARGET_BYTES: usize = 4096;

/// 运行时补进 `/system/status` 的部分（版本、启动时间、转换状态）。服务层不知道这些。
pub type RuntimeStatus = Arc<dyn Fn() -> Value + Send + Sync>;

/// 一次界面请求。`target` 是路径加 query（`/api/v1/projects?x=1`），不是 URL。
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub method: &'a str,
    pub target: &'a str,
    pub body: Option<&'a [u8]>,
}

/// 应答：HTTP 状态与 JSON body。
#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

impl Reply {
    fn ok(body: Value) -> Reply {
        Reply { status: 200, body }
    }
    fn created(body: Value) -> Reply {
        Reply { status: 201, body }
    }
}

/// 界面 API。宿主（WebView 的 `runtimeRequest`、托盘）与 e2e 适配器共用这一个分发。
pub struct Ui {
    pub(crate) svc: Arc<Service>,
    pub(crate) surface: Arc<Surface>,
    pub(crate) runtime: RuntimeStatus,
    /// 本次服务启动的时间：进度条（#61）的 `since`（2.0 用 daemon 的 startedAt）。
    pub(crate) started_at: String,
    /// 手机同步与 Claude 派单（W7e，#88–96）。`None`：这个宿主没有启用（2.0 的独立 daemon 也是这样）。
    pub(crate) mobile: Option<Arc<atm_dispatch::mobile::Features>>,
    /// 多台电脑同步的管理入口（#116–121、#145–147）。`None`：这个宿主没有起（界面按「功能不可用」安静处理）。
    pub(crate) desk: Option<Arc<atm_sync::desk_admin::DeskAdmin>>,
    /// 评审派单（ATM-T-1286，#133–134）。`None`：这个宿主没有启用。
    pub(crate) reviews: Option<atm_dispatch::review_dispatch::ReviewDispatcher>,
    /// 密钥库「复制」用的剪贴板（#136）。`None`：这个宿主没有接上。
    pub(crate) clipboard: Option<Arc<dyn atm_vault::clipboard::SecretClipboard>>,
}

static REQUESTS: AtomicU64 = AtomicU64::new(0);

fn request_id() -> String {
    let n = REQUESTS.fetch_add(1, Ordering::Relaxed) + 1;
    format!("ui-{}-{n}", std::process::id())
}

/// 2.0 的错误信封。
pub(crate) fn error_reply(
    status: u16,
    code: &str,
    message: &str,
    retryable: bool,
    details: Option<Value>,
) -> Reply {
    let mut error = Map::new();
    error.insert("code".into(), json!(code));
    error.insert("message".into(), json!(message));
    error.insert("retryable".into(), json!(retryable));
    if let Some(d) = details.filter(|d| d.as_object().is_some_and(|m| !m.is_empty())) {
        error.insert("details".into(), d);
    }
    Reply {
        status,
        body: json!({ "error": error, "request_id": request_id() }),
    }
}

/// 服务的错误 → 2.0 信封（状态码按错误码）。
pub(crate) fn domain_reply(e: DomainError) -> Reply {
    use atm_domain::error::Committed;
    let status = e.code.http_status();
    let mut details = e.details;
    // 服务确知已提交（或不确定）时照实带上，与 Agent 信封一致（envelope_reply）；
    // 已提交的不再按错误码标成可重试，免得界面把一次已经生效的写入再发一遍。
    let committed = e.committed.filter(|c| *c != Committed::No);
    if let Some(c) = &committed {
        details.insert("committed".into(), json!(c));
    }
    let retryable = e.code.retryable() && committed != Some(Committed::Yes);
    let details = if details.is_empty() {
        None
    } else {
        Some(Value::Object(details))
    };
    with_reason(
        error_reply(status, e.code.as_str(), &e.message, retryable, details),
        e.reason,
    )
}

/// 通用码的子码只进界面信封（ADR-018 第 3 节第 5 条）：`error.reason`，与 `code` 同级。
pub(crate) fn with_reason(mut reply: Reply, reason: Option<&'static str>) -> Reply {
    if let (Some(reason), Some(error)) = (reason, reply.body.get_mut("error")) {
        error["reason"] = json!(reason);
    }
    reply
}

/// Agent 工具处理器的信封（共用 schema 的写）→ 2.0 信封。`problems` 放进 details（2.0 的 INVALID_ARGUMENT 也是这样）。
pub(crate) fn envelope_reply(e: Envelope) -> Reply {
    let mut details = e.details;
    if let Some(problems) = e.problems {
        details.insert("issues".into(), problems);
    }
    if e.committed != atm_domain::error::Committed::No {
        details.insert("committed".into(), json!(e.committed));
    }
    with_reason(
        error_reply(
            e.code.http_status(),
            e.code.as_str(),
            &e.message,
            e.retryable,
            Some(Value::Object(details)),
        ),
        e.reason,
    )
}

fn too_large() -> Reply {
    error_reply(
        413,
        ErrorCode::INVALID_ARGUMENT.as_str(),
        "请求体超过上限",
        false,
        None,
    )
}

fn not_found() -> Reply {
    error_reply(404, "NOT_FOUND", "没有这个界面接口", false, None)
}

/// 目标的形状检查（10 R8）。通过时给出已解码的路径段与原样的 query。
fn parse_target(target: &str) -> Result<(Vec<String>, Option<&str>), Reply> {
    let bad = |why: &str| {
        Err(error_reply(
            400,
            ErrorCode::INVALID_ARGUMENT.as_str(),
            &format!("界面请求的目标不合格：{why}"),
            false,
            None,
        ))
    };
    if target.len() > MAX_TARGET_BYTES {
        return bad("太长");
    }
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };
    if path.contains('#') || query.is_some_and(|q| q.contains('#')) {
        return bad("带了片段");
    }
    // 只认相对路径：`http://…`、`//host/…`、`\…` 都不是。
    let Some(rest) = path.strip_prefix("/api/v1/") else {
        return bad("只接受 /api/v1/ 下的路径");
    };
    let mut segments = Vec::new();
    for raw in std::iter::once("api")
        .chain(std::iter::once("v1"))
        .chain(rest.split('/'))
    {
        if raw.is_empty() {
            return bad("路径里有空段");
        }
        let Some(decoded) = input::percent_decode(raw, false) else {
            return bad("路径里的编码不合格");
        };
        if decoded.contains(['/', '\\'])
            || decoded == "."
            || decoded == ".."
            || decoded.contains('\0')
        {
            return bad("路径段不能是 .、.. 或含分隔符");
        }
        segments.push(decoded);
    }
    Ok((segments, query))
}

impl Ui {
    pub fn new(svc: Arc<Service>, runtime: RuntimeStatus, started_at: impl Into<String>) -> Ui {
        Ui {
            surface: Surface::new(svc.clone()),
            svc,
            runtime,
            started_at: started_at.into(),
            mobile: None,
            desk: None,
            reviews: None,
            clipboard: None,
        }
    }

    /// 接上剪贴板（密钥库的「复制」，规格 §6.12）。宿主给系统剪贴板。
    pub fn with_clipboard(
        mut self,
        clipboard: Arc<dyn atm_vault::clipboard::SecretClipboard>,
    ) -> Ui {
        self.clipboard = Some(clipboard);
        self
    }

    /// 接上评审派单（宿主在入口发布后起的那一份）。
    pub fn with_reviews(mut self, reviews: atm_dispatch::review_dispatch::ReviewDispatcher) -> Ui {
        self.reviews = Some(reviews);
        self
    }

    /// 接上手机同步与派单（宿主在入口发布后起的那一份）。
    pub fn with_mobile(mut self, mobile: Arc<atm_dispatch::mobile::Features>) -> Ui {
        self.mobile = Some(mobile);
        self
    }

    /// 接上多台电脑同步的管理入口（宿主在入口发布后起的那一份）。
    pub fn with_desk(mut self, desk: Arc<atm_sync::desk_admin::DeskAdmin>) -> Ui {
        self.desk = Some(desk);
        self
    }

    /// 分发一次界面请求。主体由调用方给：宿主的 [`webview`]、[`tray`]，或 e2e 适配器。
    pub fn dispatch(&self, principal: &Principal, req: Request<'_>) -> Reply {
        if principal.kind() != atm_domain::principal::PrincipalKind::User {
            return error_reply(
                403,
                "USER_AUTHORIZATION_REQUIRED",
                "界面接口只给桌面端用户",
                false,
                None,
            );
        }
        if req.body.is_some_and(|b| b.len() > MAX_ANY_BODY_BYTES) {
            return too_large();
        }
        let method = req.method.to_ascii_uppercase();
        if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
            return error_reply(405, "METHOD_NOT_ALLOWED", "不支持的方法", false, None);
        }
        let (segments, query) = match parse_target(req.target) {
            Ok(t) => t,
            Err(reply) => return reply,
        };
        let (route, params) = match routes::find(&method, &segments) {
            routes::Matched::Route(route, params) => (route, params),
            routes::Matched::WrongMethod => {
                return error_reply(
                    405,
                    "METHOD_NOT_ALLOWED",
                    "这个接口不接受这个方法",
                    false,
                    None,
                );
            }
            routes::Matched::NotFound => return not_found(),
        };
        // 密钥库带值的写入（#125、#126）：正文不进通用解析（那会复制进普通的 JSON 容器），由 `vault::write` 借用
        // 请求体解析；上限按 `FILE_MAX` 的 base64url 编码算（评审 r1 P1-02、P1-06）。
        if vault::takes_secret_body(route.n) {
            if req.body.is_some_and(|b| b.len() > vault::WRITE_BODY_MAX) {
                return too_large();
            }
            return match input::Input::parse(params, query, None, route.method) {
                Ok(input) => vault::write(self, principal, route.n, &input, req.body),
                Err(reply) => reply,
            };
        }
        if req.body.is_some_and(|b| b.len() > MAX_BODY_BYTES) {
            return too_large();
        }
        let input = match input::Input::parse(params, query, req.body, route.method) {
            Ok(i) => i,
            Err(reply) => return reply,
        };
        handlers::handle(self, principal, route, &input)
    }
}

/// WebView 里可信顶层文档发来的请求：宿主核对完来源、框架、方法白名单与大小之后才调（03 U1–U9）。
pub fn webview(generation: u64, epoch: u64) -> Principal {
    Principal::trusted_ui(UiSurface::WebView { generation, epoch })
}

/// 托盘菜单（03 §2.4：只有白名单里的动作）。
pub fn tray() -> Principal {
    Principal::trusted_ui(UiSurface::Tray)
}

#[cfg(test)]
mod reason_tests {
    use super::*;
    use atm_domain::error::{Committed, Fix};

    /// ADR-018 第 3 节第 5 条：两条 reply 路径都把子码写成 `error.reason`；没有子码时不出现这个字段。
    #[test]
    fn both_reply_paths_carry_the_ui_only_reason() {
        let e = DomainError::new(ErrorCode::VALIDATION_ERROR, "x")
            .detail("field", "title")
            .reason("TITLE_REQUIRED");
        assert_eq!(
            domain_reply(e.clone()).body["error"]["reason"],
            json!("TITLE_REQUIRED")
        );
        let envelope = Envelope::new(e, Committed::No, None, Fix::None);
        assert_eq!(
            envelope_reply(envelope).body["error"]["reason"],
            json!("TITLE_REQUIRED")
        );
        let plain = domain_reply(DomainError::new(ErrorCode::VALIDATION_ERROR, "x"));
        assert!(plain.body["error"].get("reason").is_none());
    }
}
