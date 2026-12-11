//! Renderer bridge (§5): `window.ayanamiDesktop` with the same methods the Electron
//! preload exposed, carried over WebView2 web messages. The host accepts messages only
//! from the entry document, only for listed methods, with typed arguments.

use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::assets::ipc_source_trusted;

/// Largest renderer → host message. The runtimeRequest body is capped by the ui-bridge
/// (`MAX_ANY_BODY_BYTES`, about 2.7 MiB for a vault write carrying `FILE_MAX` as base64url);
/// this leaves room for the outer JSON escaping (`bridge_limits_fit_the_largest_vault_write`).
pub const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// 渲染端消息的解析预算（评审 r3 P2-02）。深度与 serde_json 相同；数字的文本不超过 32 字节（JS 的
/// `JSON.stringify` 写出的数最长 24 字节）；值的个数 10 万（消息是小对象，请求体是一个字符串）。
const MESSAGE_JSON: atm_vault::json::Limits = atm_vault::json::Limits {
    input: MAX_MESSAGE_BYTES,
    depth: atm_vault::json::DEPTH_MAX,
    string: MAX_MESSAGE_BYTES,
    number: 32,
    nodes: 100_000,
};

/// 一条渲染端消息的正文。它可能带着密钥库的值（`runtimeRequest` 的请求体，ADR-020 §2.3）：`Debug` 只给长度，
/// 离开作用域清零（评审 r1 P1-02）。
pub struct Message(Zeroizing<String>);

impl Message {
    /// 接管 wry 交来的请求（评审 r2 P1-02）：wry 0.55 的 IPC 回调按值拿到 `Request<String>`，正文就是这一份 Rust
    /// 字符串，这里把它整个移进会清零的容器（不复制）。返回消息来源（顶层文档的 URL）与正文。
    pub fn from_request(request: wry::http::Request<String>) -> (String, Self) {
        let source = request.uri().to_string();
        (source, Self(Zeroizing::new(request.into_body())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Message({} bytes)", self.0.len())
    }
}

/// 一次调用的参数。同 [`Message`]：可能带着密钥库的值，`Debug` 只给个数，离开作用域把全部字符串抹掉。
#[derive(Clone, PartialEq, Default)]
pub struct Args(Vec<Value>);

impl Args {
    pub fn new(args: Vec<Value>) -> Self {
        Self(args)
    }

    /// 交出参数（不带值的宿主方法：Agent 接入等）。交出之后这里是空的。
    pub fn take(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.0)
    }
}

impl std::ops::Deref for Args {
    type Target = [Value];
    fn deref(&self) -> &[Value] {
        &self.0
    }
}

impl std::ops::DerefMut for Args {
    fn deref_mut(&mut self) -> &mut [Value] {
        &mut self.0
    }
}

impl Drop for Args {
    fn drop(&mut self) {
        self.0.iter_mut().for_each(atm_vault::plain::scrub_json);
    }
}

impl std::fmt::Debug for Args {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Args({} values)", self.0.len())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Local {
    NotifyRendererReady,
    GetAutoLaunch,
    SetAutoLaunch,
    CopyText,
    MinimizeWindow,
    ToggleMaximizeWindow,
    IsWindowMaximized,
    CloseWindow,
    /// 窗口外框归谁画："native"（系统的缩放边）或 "client"（Windows 10：界面贴边的把手发起缩放，frame.rs）。
    GetWindowFrame,
    /// 界面贴边的把手按下：交给系统的缩放循环。参数是固定的几个边名（frame::resize_direction）。
    StartWindowResize,
    /// 服务处在哪一步，数据源冲突时带上原因（07 §7）。服务没开也答得了。
    GetDataSource,
    /// 用户对数据源冲突的选择（`KEEP_V3` / `RECONVERT`）。只有这个可信的 WebView 能发（B2）。
    ChooseDataSource,
    /// 界面语言的当前状态 `{ preference, resolved, source, notice? }`（ADR-018 第 2 节）。
    GetLanguage,
    /// 保存语言偏好（只认 `system` / `zh-CN` / `en`），立即生效，重建托盘；答新的状态。
    SetLanguage,
    /// 首次升级提示：用户点了关闭或「切换为简体中文」之后记成 `done`。挂载、显示都不调。
    AckLanguageNotice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    Local(Local),
    /// Forwarded to the core under this protocol name (host-protocol.ts CORE_METHODS).
    Core(&'static str),
}

fn method(name: &str) -> Option<Method> {
    Some(match name {
        "notifyRendererReady" => Method::Local(Local::NotifyRendererReady),
        "getAutoLaunch" => Method::Local(Local::GetAutoLaunch),
        "setAutoLaunch" => Method::Local(Local::SetAutoLaunch),
        "copyText" => Method::Local(Local::CopyText),
        "minimizeWindow" => Method::Local(Local::MinimizeWindow),
        "toggleMaximizeWindow" => Method::Local(Local::ToggleMaximizeWindow),
        "isWindowMaximized" => Method::Local(Local::IsWindowMaximized),
        "closeWindow" => Method::Local(Local::CloseWindow),
        "getWindowFrame" => Method::Local(Local::GetWindowFrame),
        "startWindowResize" => Method::Local(Local::StartWindowResize),
        "getDataSource" => Method::Local(Local::GetDataSource),
        "chooseDataSource" => Method::Local(Local::ChooseDataSource),
        "getLanguage" => Method::Local(Local::GetLanguage),
        "setLanguage" => Method::Local(Local::SetLanguage),
        "ackLanguageNotice" => Method::Local(Local::AckLanguageNotice),
        "runtimeRequest" => Method::Core("runtimeRequest"),
        "getUpdateStatus" => Method::Core("getUpdateStatus"),
        "checkForUpdates" => Method::Core("checkForUpdates"),
        "applyUpdate" => Method::Core("applyUpdate"),
        "getMcpConfigs" => Method::Core("getMcpConfigs"),
        "getMcpBridges" => Method::Core("getMcpBridges"),
        "getMemoryProfile" => Method::Core("getMemoryProfile"),
        "setMemoryProfile" => Method::Core("setMemoryProfile"),
        "installMcp" => Method::Core("installMcp"),
        "getAgentIntegrations" => Method::Core("getAgentIntegrations"),
        "manageAgentIntegration" => Method::Core("manageAgentIntegration"),
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: u64,
    pub method: Method,
    pub args: Args,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejected {
    Source,
    TooLarge,
    Malformed,
    UnknownMethod,
    Arguments,
}

fn arity(method: &Method) -> usize {
    match method {
        Method::Local(
            Local::SetAutoLaunch
            | Local::CopyText
            | Local::ChooseDataSource
            | Local::StartWindowResize
            | Local::SetLanguage,
        ) => 1,
        Method::Core("runtimeRequest" | "setMemoryProfile" | "installMcp") => 1,
        Method::Core("manageAgentIntegration") => 2,
        _ => 0,
    }
}

/// Local arguments are checked here; core arguments are checked again by the core.
fn arguments_valid(method: &Method, args: &[Value]) -> bool {
    if args.len() != arity(method) {
        return false;
    }
    match method {
        Method::Local(Local::SetAutoLaunch) => args[0].is_boolean(),
        Method::Local(Local::CopyText) => {
            args[0].as_str().is_some_and(|text| text.len() <= 1 << 20)
        }
        Method::Local(Local::ChooseDataSource) => {
            matches!(args[0].as_str(), Some("KEEP_V3" | "RECONVERT"))
        }
        Method::Local(Local::SetLanguage) => args[0]
            .as_str()
            .is_some_and(|tag| atm_locale::Preference::parse(tag).is_some()),
        Method::Local(Local::StartWindowResize) => args[0]
            .as_str()
            .is_some_and(|edge| crate::frame::resize_direction(edge).is_some()),
        Method::Core("runtimeRequest") => args[0].is_object(),
        Method::Core("setMemoryProfile") => args[0].is_boolean(),
        Method::Core("installMcp") => args[0].is_string(),
        Method::Core("manageAgentIntegration") => args[0].is_string() && args[1].is_string(),
        _ => true,
    }
}

pub fn parse(source: &str, body: &str) -> Result<Call, Rejected> {
    if !ipc_source_trusted(source) {
        return Err(Rejected::Source);
    }
    if body.len() > MAX_MESSAGE_BYTES {
        return Err(Rejected::TooLarge);
    }
    // 会清零的解析（评审 r2 P1-03）：`body` 这一层是被再次转义的整段请求体，交给 serde_json 会先进它内部的临时
    // 缓冲；这里由我们自己解码，解析到一半失败时已经解出的字符串随之抹掉。解析结果由会清零的 [`Doc`] 持有：
    // 参数原样移出（不复制），其余在这次调用结束时抹掉。
    let mut whole =
        atm_vault::json::parse(body.as_bytes(), &MESSAGE_JSON).map_err(|_| Rejected::Malformed)?;
    let value = &mut *whole;
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .ok_or(Rejected::Malformed)?;
    let name = value
        .get("method")
        .and_then(Value::as_str)
        .ok_or(Rejected::Malformed)?;
    let method = method(name);
    let args = match value.get_mut("args").map(Value::take) {
        Some(Value::Array(items)) => Args::new(items),
        Some(mut other) => {
            atm_vault::plain::scrub_json(&mut other);
            return Err(Rejected::Malformed);
        }
        None => return Err(Rejected::Malformed),
    };
    let method = method.ok_or(Rejected::UnknownMethod)?;
    if !arguments_valid(&method, &args) {
        return Err(Rejected::Arguments);
    }
    Ok(Call { id, method, args })
}

/// JavaScript that settles one renderer promise. The whole payload goes through
/// serde_json, so task text inside a response can never break out of the literal.
pub fn resolve_script(frame: &Value) -> String {
    call_script("resolve", frame)
}

fn call_script(function: &str, payload: &Value) -> String {
    let json = serde_json::to_string(payload)
        .unwrap_or_else(|_| "{}".into())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    format!("window.__atmBridge&&window.__atmBridge.{function}({json})")
}

pub fn ok(id: u64, value: Value) -> Value {
    json!({ "id": id, "ok": true, "value": value })
}

pub fn error(id: u64, code: &str, message: &str) -> Value {
    json!({ "id": id, "ok": false, "error": { "code": code, "message": message } })
}

/// 带细节的错误（切换 memory profile 失败时的整份报告）。
pub fn error_with(id: u64, code: &str, message: &str, details: Option<Value>) -> Value {
    let mut frame = error(id, code, message);
    if let Some(details) = details {
        frame["error"]["details"] = details;
    }
    frame
}

pub fn emit_script(name: &str, value: Value) -> String {
    call_script("emit", &json!({ "event": name, "value": value }))
}

/// Injected before any page script runs, with the interface language already in it
/// (`window.ayanamiDesktop.language`, ADR-018 §2): the first frame is in the right language.
/// The state goes through serde_json like every other payload.
pub fn init_script(language: &Value) -> String {
    let json = serde_json::to_string(language)
        .unwrap_or_else(|_| "null".into())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    INIT_SCRIPT.replacen("__ATM_LANGUAGE__", &json, 1)
}

/// Only the top document gets a working bridge; frames are forbidden by CSP and the host,
/// and their messages never reach the handler.
const INIT_SCRIPT: &str = r#"(() => {
  if (window.top !== window || window.ayanamiDesktop) return;
  const post = (message) => window.ipc.postMessage(JSON.stringify(message));
  const pending = new Map();
  let next = 1;
  const call = (method, args) => new Promise((resolve, reject) => {
    const id = next++;
    pending.set(id, { resolve, reject });
    post({ id, method, args });
  });
  const listeners = { maximized: new Set(), navigate: new Set(), dataSource: new Set(), language: new Set() };
  const subscribe = (set) => (listener) => {
    set.add(listener);
    return () => set.delete(listener);
  };
  Object.defineProperty(window, "__atmBridge", {
    value: Object.freeze({
      resolve(message) {
        const entry = pending.get(message.id);
        if (!entry) return;
        pending.delete(message.id);
        if (message.ok) entry.resolve(message.value);
        else {
          const failure = new Error((message.error && message.error.message) || "ATM_BRIDGE_FAILED");
          failure.code = message.error && message.error.code;
          if (message.error && message.error.details !== undefined) failure.details = message.error.details;
          entry.reject(failure);
        }
      },
      emit(message) {
        const set = message.event === "maximized" ? listeners.maximized : message.event === "navigate" ? listeners.navigate : message.event === "dataSource" ? listeners.dataSource : message.event === "language" ? listeners.language : null;
        if (set) for (const listener of set) listener(message.value);
      },
    }),
  });
  const bridge = {
    language: Object.freeze(__ATM_LANGUAGE__),
    notifyRendererReady: () => post({ id: 0, method: "notifyRendererReady", args: [] }),
    runtimeRequest: (input) => call("runtimeRequest", [input]),
    setAutoLaunch: (enabled) => call("setAutoLaunch", [enabled]),
    getAutoLaunch: () => call("getAutoLaunch", []),
    getUpdateStatus: () => call("getUpdateStatus", []),
    checkForUpdates: () => call("checkForUpdates", []),
    applyUpdate: () => call("applyUpdate", []),
    getMcpConfigs: () => call("getMcpConfigs", []),
    getMcpBridges: () => call("getMcpBridges", []),
    getMemoryProfile: () => call("getMemoryProfile", []),
    setMemoryProfile: (enabled) => call("setMemoryProfile", [enabled]),
    installMcp: (client) => call("installMcp", [client]),
    getAgentIntegrations: () => call("getAgentIntegrations", []),
    manageAgentIntegration: (client, action) => call("manageAgentIntegration", [client, action]),
    copyText: (text) => call("copyText", [text]),
    minimizeWindow: () => call("minimizeWindow", []),
    toggleMaximizeWindow: () => call("toggleMaximizeWindow", []),
    isWindowMaximized: () => call("isWindowMaximized", []),
    closeWindow: () => call("closeWindow", []),
    getWindowFrame: () => call("getWindowFrame", []),
    startWindowResize: (edge) => call("startWindowResize", [edge]),
    getDataSource: () => call("getDataSource", []),
    chooseDataSource: (choice) => call("chooseDataSource", [choice]),
    onDataSourceChange: subscribe(listeners.dataSource),
    getLanguage: () => call("getLanguage", []),
    setLanguage: (preference) => call("setLanguage", [preference]),
    ackLanguageNotice: () => call("ackLanguageNotice", []),
    onLanguageChange: subscribe(listeners.language),
    onWindowMaximizedChange: subscribe(listeners.maximized),
    onNavigate: subscribe(listeners.navigate),
  };
  Object.defineProperty(window, "ayanamiDesktop", { value: Object.freeze(bridge) });
})();"#;

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "https://atm.localhost/index.html";

    #[test]
    fn source_method_and_arguments_are_checked() {
        let call = parse(SOURCE, r#"{"id":3,"method":"setAutoLaunch","args":[true]}"#).unwrap();
        assert_eq!(call.method, Method::Local(Local::SetAutoLaunch));
        assert_eq!(
            parse(
                "https://evil/index.html",
                r#"{"id":1,"method":"getAutoLaunch","args":[]}"#
            ),
            Err(Rejected::Source)
        );
        assert_eq!(
            parse(SOURCE, r#"{"id":1,"method":"eval","args":[]}"#),
            Err(Rejected::UnknownMethod)
        );
        assert_eq!(
            parse(
                SOURCE,
                r#"{"id":1,"method":"setAutoLaunch","args":["yes"]}"#
            ),
            Err(Rejected::Arguments)
        );
        assert_eq!(
            parse(SOURCE, r#"{"id":1,"method":"getAutoLaunch","args":[1]}"#),
            Err(Rejected::Arguments)
        );
        assert_eq!(
            parse(SOURCE, r#"{"id":-1,"method":"getAutoLaunch","args":[]}"#),
            Err(Rejected::Malformed)
        );
        assert_eq!(
            parse(SOURCE, &"x".repeat(MAX_MESSAGE_BYTES + 1)),
            Err(Rejected::TooLarge)
        );
        assert_eq!(
            parse(
                SOURCE,
                r#"{"id":2,"method":"runtimeRequest","args":[{"path":"/api/v1/overview"}]}"#
            )
            .unwrap()
            .method,
            Method::Core("runtimeRequest")
        );
    }

    /// 评审 r1 P1-02、P1-06：最大的合法密钥库写入（`FILE_MAX` 的 base64url、最长的名字、全部转义的备注）装得进
    /// 一条渲染端消息，宿主与 ui-bridge 都收；消息与参数的 `Debug` 不外显内容。
    #[test]
    fn bridge_limits_fit_the_largest_vault_write() {
        use atm_vault::limits::{FILE_MAX, NAME_MAX, NOTE_MAX};
        let b64 = "A".repeat(FILE_MAX / 3 * 4 + 3);
        let body = serde_json::to_string(&json!({
            "name": "N".repeat(NAME_MAX),
            "kind": "file",
            "valueBase64": b64,
            "note": "\u{1}".repeat(NOTE_MAX),
            "version": i64::MAX,
        }))
        .unwrap();
        assert!(
            body.len() <= atm_ui_bridge::vault::WRITE_BODY_MAX,
            "{}",
            body.len()
        );
        assert!(
            body.len() > atm_ui_bridge::MAX_BODY_BYTES,
            "the old 2 MiB limit would refuse it"
        );
        let message = serde_json::to_string(&json!({
            "id": 7,
            "method": "runtimeRequest",
            "args": [{"path": "/api/v1/vault/items/X", "method": "PATCH", "body": body}],
        }))
        .unwrap();
        assert!(message.len() <= MAX_MESSAGE_BYTES, "{}", message.len());
        let mut call = parse(SOURCE, &message).unwrap();
        assert_eq!(call.method, Method::Core("runtimeRequest"));
        let shown = format!(
            "{call:?} {:?}",
            Message::from_request(wry::http::Request::new(message.clone())).1
        );
        assert!(
            !shown.contains("AAAA") && !shown.contains("NNNN"),
            "{shown}"
        );
        let ui = crate::ui_api::parse(&mut call.args[0]).unwrap();
        assert_eq!(ui.body.as_ref().unwrap().len(), body.len());
    }

    /// 评审 r2 P1-02：IPC 接收边界接管 wry 交来的那一份正文（同一块内存，不复制）；宿主的 IPC 回调用的就是它。
    #[test]
    fn the_ipc_body_is_taken_over_not_copied() {
        let text = format!(
            "{{\"id\":1,\"method\":\"getAutoLaunch\",\"args\":[]}}{}",
            " ".repeat(64)
        );
        let at = text.as_ptr();
        let request = wry::http::Request::builder()
            .uri(SOURCE)
            .body(text)
            .unwrap();
        let (source, message) = Message::from_request(request);
        assert_eq!(source, SOURCE);
        assert_eq!(message.as_str().as_ptr(), at);
        assert!(parse(&source, message.as_str()).is_ok());
        let app = include_str!("app.rs");
        let handler = app
            .split(".with_ipc_handler(")
            .nth(1)
            .and_then(|rest| rest.split(".with_navigation_handler(").next())
            .expect("the IPC handler");
        assert!(
            handler.contains("bridge::Message::from_request(request)"),
            "{handler}"
        );
        assert!(!handler.contains("request.body()"), "{handler}");
    }

    /// 评审 r2 P1-03：渲染端消息在每条路径上（成功后析构、参数类型不对、未知方法、JSON 语法错误）都不留下没抹掉
    /// 的请求体：`body` 那一层由我们自己解码（不经 serde_json 的临时缓冲），释放前被写成全零。
    #[test]
    fn renderer_messages_are_scrubbed_on_every_path() {
        let body =
            r#"{"name":"K","kind":"env","valueBase64":"U0VOVElORUwtMDEyMzQ1Njc4OQ","note":"a\nb"}"#;
        let request = |method: &str, extra: &str| {
            serde_json::to_string(&json!({
                "id": 3,
                "method": method,
                "args": [{"path": "/api/v1/vault/items", "method": "POST", "body": body, "x": extra}],
            }))
            .unwrap()
        };
        let good = request("runtimeRequest", "");
        let cases = [
            ("success", good.clone(), true),
            ("arguments", request("setAutoLaunch", ""), false),
            ("unknown", request("noSuchMethod", ""), false),
            ("syntax", format!("{},", &good[..good.len() - 1]), false),
        ];
        for (name, message, ok) in cases {
            atm_vault::plain::observe::start();
            let parsed = parse(SOURCE, &message);
            assert_eq!(parsed.is_ok(), ok, "{name}");
            drop(parsed);
            let seen = atm_vault::plain::observe::finish();
            assert!(
                seen.iter().any(|b| b.len() == body.len()),
                "{name}: {:?}",
                seen.iter().map(Vec::len).collect::<Vec<_>>()
            );
            assert!(
                seen.iter().all(|b| b.iter().all(|&x| x == 0)),
                "{name}: a scrubbed string still holds data"
            );
        }
    }

    /// 评审 r3 P2-02：渲染端消息有解析预算。值的个数、数字长度超出时整条拒绝（4 MiB 以内也一样）。
    #[test]
    fn renderer_messages_have_a_parse_budget() {
        let many = format!(
            r#"{{"id":1,"method":"copyText","args":[[{}]]}}"#,
            vec!["0"; MESSAGE_JSON.nodes].join(",")
        );
        assert!(many.len() < MAX_MESSAGE_BYTES);
        assert_eq!(parse(SOURCE, &many).unwrap_err(), Rejected::Malformed);
        let ok = format!(
            r#"{{"id":1,"method":"getAutoLaunch","args":[],"x":{}}}"#,
            "1".repeat(MESSAGE_JSON.number)
        );
        assert!(parse(SOURCE, &ok).is_ok());
        let digits = format!(
            r#"{{"id":1,"method":"getAutoLaunch","args":[],"x":{}}}"#,
            "1".repeat(MESSAGE_JSON.number + 1)
        );
        assert_eq!(parse(SOURCE, &digits).unwrap_err(), Rejected::Malformed);
    }

    /// W8h：选数据来源只收两个取值；别的（含大小写不同、数组、对象）在桥上就被拒，到不了宿主。
    #[test]
    fn the_data_source_choice_takes_one_of_two_values() {
        for choice in ["KEEP_V3", "RECONVERT"] {
            let call = parse(
                SOURCE,
                &format!(r#"{{"id":4,"method":"chooseDataSource","args":["{choice}"]}}"#),
            )
            .unwrap();
            assert_eq!(call.method, Method::Local(Local::ChooseDataSource));
        }
        for args in [
            r#"["keep_v3"]"#,
            r#"["V3"]"#,
            r#"[1]"#,
            r#"[]"#,
            r#"["KEEP_V3","RECONVERT"]"#,
        ] {
            assert_eq!(
                parse(
                    SOURCE,
                    &format!(r#"{{"id":4,"method":"chooseDataSource","args":{args}}}"#)
                ),
                Err(Rejected::Arguments),
                "{args}"
            );
        }
        assert_eq!(
            parse(SOURCE, r#"{"id":5,"method":"getDataSource","args":[]}"#)
                .unwrap()
                .method,
            Method::Local(Local::GetDataSource)
        );
    }

    /// §9 负例「超大消息」：合法 JSON、白名单方法、类型正确的参数，只因体积超限就被拒。
    /// 上面那条用的是非 JSON 的填充，去掉体积检查也会以 Malformed 被拒，证明不了上限本身。
    #[test]
    fn oversized_but_well_formed_messages_are_rejected() {
        let message = |padding: usize| {
            format!(
                r#"{{"id":1,"method":"runtimeRequest","args":[{{"method":"PUT","path":"/api/v1/settings/x","body":"{}"}}]}}"#,
                "x".repeat(padding)
            )
        };
        let overhead = message(0).len();
        let at_limit = message(MAX_MESSAGE_BYTES - overhead);
        assert_eq!(at_limit.len(), MAX_MESSAGE_BYTES);
        assert!(parse(SOURCE, &at_limit).is_ok());
        let over = message(MAX_MESSAGE_BYTES - overhead + 1);
        assert_eq!(parse(SOURCE, &over), Err(Rejected::TooLarge));
        // 体积先于来源以外的一切检查：不解析超大消息。
        assert_eq!(
            parse(SOURCE, &message(8 * MAX_MESSAGE_BYTES)),
            Err(Rejected::TooLarge)
        );
    }

    /// §9 负例「伪造 origin」：只认 WebView2 报告的 Source，消息体里自报的来源一概不看；
    /// frame 与非顶层文档能报出来的各种 Source 都不等于入口文档。
    #[test]
    fn forged_origins_are_rejected_whatever_the_payload_claims() {
        let body = r#"{"id":1,"origin":"https://atm.localhost","source":"https://atm.localhost/index.html","method":"setAutoLaunch","args":[true]}"#;
        assert!(parse(SOURCE, body).is_ok());
        for forged in [
            "",
            "null",
            "about:blank",
            "about:srcdoc",
            "data:text/html,<script>1</script>",
            "blob:https://atm.localhost/0b1c2d3e-0000-4000-8000-000000000000",
            "https://atm.localhost",
            "https://atm.localhost/",
            "https://atm.localhost/index.html?x=1",
            "https://atm.localhost/assets/index.html",
            "https://atm.localhost./index.html",
            "https://ATM.LOCALHOST/index.html",
            "https://atm.localhost.evil.example/index.html",
            "https://evil.example/https://atm.localhost/index.html",
            "https://atm.localhost:443/index.html",
            "https://atm.localhost@evil.example/index.html",
            "atm://localhost/index.html",
            "file:///C:/renderer/index.html",
        ] {
            assert_eq!(parse(forged, body), Err(Rejected::Source), "{forged}");
        }
    }

    /// P-015：剪贴板只收 1 MiB 以内的文本；超出的整条拒掉，不截断。
    #[test]
    fn p015_copy_text_is_limited_to_one_mib() {
        let message = |len: usize| {
            format!(
                r#"{{"id":4,"method":"copyText","args":["{}"]}}"#,
                "x".repeat(len)
            )
        };
        let call = parse(SOURCE, &message(1 << 20)).unwrap();
        assert_eq!(call.method, Method::Local(Local::CopyText));
        // 反例：多一个字节就拒，整条消息仍远在 MAX_MESSAGE_BYTES 以内，拒它的是 copyText 自己的上限。
        assert_eq!(
            parse(SOURCE, &message((1 << 20) + 1)),
            Err(Rejected::Arguments)
        );
        assert_eq!(
            parse(SOURCE, r#"{"id":4,"method":"copyText","args":[7]}"#),
            Err(Rejected::Arguments)
        );
        // 2.x 宿主的 showItemInFolder / setNotificationMode 在 3.0 不是桥方法（通知方式只走托盘菜单的固定几项）：
        // 页面送来的路径和任意字符串根本到不了宿主。
        for name in ["showItemInFolder", "setNotificationMode", "openPath"] {
            assert_eq!(
                parse(
                    SOURCE,
                    &format!(r#"{{"id":5,"method":"{name}","args":["..\\x"]}}"#)
                ),
                Err(Rejected::UnknownMethod),
                "{name}"
            );
        }
    }

    /// 缩放把手只收固定的几个边名；顶边、大小写不同、数组、数字一律在桥上被拒。
    #[test]
    fn window_resize_takes_one_of_the_handle_edges() {
        for edge in [
            "left",
            "right",
            "bottom",
            "bottomLeft",
            "bottomRight",
            "topLeft",
            "topRight",
        ] {
            let call = parse(
                SOURCE,
                &format!(r#"{{"id":6,"method":"startWindowResize","args":["{edge}"]}}"#),
            )
            .unwrap();
            assert_eq!(call.method, Method::Local(Local::StartWindowResize));
        }
        for args in [
            r#"["top"]"#,
            r#"["Left"]"#,
            r#"["bottom-left"]"#,
            r#"[3]"#,
            r#"[]"#,
            r#"["left","right"]"#,
        ] {
            assert_eq!(
                parse(
                    SOURCE,
                    &format!(r#"{{"id":6,"method":"startWindowResize","args":{args}}}"#)
                ),
                Err(Rejected::Arguments),
                "{args}"
            );
        }
        assert_eq!(
            parse(SOURCE, r#"{"id":7,"method":"getWindowFrame","args":[]}"#)
                .unwrap()
                .method,
            Method::Local(Local::GetWindowFrame)
        );
    }

    /// ADR-018：语言偏好只收三个取值，别的（大小写不同、繁体标签、数组、数字）在桥上就被拒。
    #[test]
    fn the_language_preference_takes_one_of_three_values() {
        for preference in ["system", "zh-CN", "en"] {
            let call = parse(
                SOURCE,
                &format!(r#"{{"id":8,"method":"setLanguage","args":["{preference}"]}}"#),
            )
            .unwrap();
            assert_eq!(call.method, Method::Local(Local::SetLanguage));
        }
        for args in [
            r#"["zh-TW"]"#,
            r#"["EN"]"#,
            r#"["zh"]"#,
            r#"[""]"#,
            r#"[1]"#,
            r#"[]"#,
            r#"["en","zh-CN"]"#,
        ] {
            assert_eq!(
                parse(
                    SOURCE,
                    &format!(r#"{{"id":8,"method":"setLanguage","args":{args}}}"#)
                ),
                Err(Rejected::Arguments),
                "{args}"
            );
        }
        for (name, local) in [
            ("getLanguage", Local::GetLanguage),
            ("ackLanguageNotice", Local::AckLanguageNotice),
        ] {
            assert_eq!(
                parse(
                    SOURCE,
                    &format!(r#"{{"id":9,"method":"{name}","args":[]}}"#)
                )
                .unwrap()
                .method,
                Method::Local(local)
            );
            assert_eq!(
                parse(
                    SOURCE,
                    &format!(r#"{{"id":9,"method":"{name}","args":["x"]}}"#)
                ),
                Err(Rejected::Arguments)
            );
        }
    }

    /// 首帧语言写进注入脚本：占位符换成 JSON，状态里的文字跳不出字面量。
    #[test]
    fn the_init_script_carries_the_language() {
        let script =
            init_script(&json!({ "preference": "en", "resolved": "en", "source": "preference" }));
        assert!(!script.contains("__ATM_LANGUAGE__"));
        assert!(script.contains(
            r#"language: Object.freeze({"preference":"en","resolved":"en","source":"preference"})"#
        ));
        let hostile = init_script(&json!({ "x": "\u{2028}\"); alert(1); (\"" }));
        assert!(!hostile.contains('\u{2028}'));
        assert!(hostile.contains(r#"\"); alert(1); (\""#));
    }

    #[test]
    fn responses_cannot_break_out_of_the_script() {
        let script = resolve_script(&ok(1, json!("\"); alert(1); (\" \u{2028}")));
        assert!(script.starts_with("window.__atmBridge&&window.__atmBridge.resolve({"));
        assert!(!script.contains('\u{2028}'));
        assert!(script.contains(r#"\"); alert(1); (\""#));
    }
}
