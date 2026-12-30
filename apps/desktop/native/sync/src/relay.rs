//! 中继客户端（2.x `packages/sync-protocol/src/relay-client.ts`）：AyanamiCloud「应用数据」子集的 6 个接口，
//! atm-relay 与 AyanamiCloud 共用。见 docs/mobile-sync.md §3。
//!
//! **中继不可信。** 它本来就看得到请求里的 Authorization：只要回一个 `error.message = <收到的 token>` 的 500，
//! 把原文带进错误的实现就会让 token 进到连接器状态与日志（2.x peer R1-01）。所以 [`RelayError`] 的码只取
//! 白名单（而且要与 HTTP 状态配对），文字只用这里写死的中文；中继返回的码与文字原文不进任何会被打印、
//! 序列化或返回的字段。网络层报错的文字同理不取（证书错误会列出对方证书的名字）。

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use atm_lan_relay::{SCHEMA_HEADER, SCHEMA_MISMATCH, SITE_HEADER};
use atm_sync_protocol::desk::lan::normalize_desk_url;
use atm_sync_protocol::encoding::js_trim;
use atm_sync_protocol::keys::{is_app_id, is_doc_key};
use atm_sync_protocol::pairing::normalize_relay_url;
use serde_json::{Map, Value, json};

use crate::transport::{Cancel, HttpRequest, HttpResponse, NetFailure, Transport};

/// 错误码。前 13 个是中继会返回的（atm-relay 与 AyanamiCloud 实测一致的那些），各绑定唯一合法的 HTTP 状态；
/// 之后是客户端自己判定的（status 0）；对不上白名单的一律 [`RelayErrorCode::RelayError`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayErrorCode {
    BadRequest,
    InvalidArgument,
    Unauthorized,
    Forbidden,
    NotFound,
    MethodNotAllowed,
    RevisionConflict,
    CursorExpired,
    PayloadTooLarge,
    RateLimited,
    TooManyWaiters,
    Internal,
    InsufficientStorage,
    /// 局域网里的主机与本机的数据库结构版本不同（ADR-021）。
    SchemaMismatch,
    Network,
    /// 这个系统上没有连别处中继的实现：重试、查网络都没有用。
    Unsupported,
    KeyInvalid,
    AppIdInvalid,
    AppMismatch,
    EmptyResponse,
    RelayError,
    /// 会话或这一次调用被取消（2.x 里是原样抛出的 `AbortSignal.reason`）。不是中继的结论，调用方只管退出。
    Aborted,
}

const REMOTE: &[(RelayErrorCode, &str, u16, &str)] = &[
    (
        RelayErrorCode::BadRequest,
        "BAD_REQUEST",
        400,
        "中继读不懂这个请求",
    ),
    (
        RelayErrorCode::InvalidArgument,
        "INVALID_ARGUMENT",
        400,
        "中继认为请求参数不合法",
    ),
    (
        RelayErrorCode::Unauthorized,
        "UNAUTHORIZED",
        401,
        "中继不认这个 token（没带、填错或已吊销）",
    ),
    (
        RelayErrorCode::Forbidden,
        "FORBIDDEN",
        403,
        "这个 token 无权访问该应用",
    ),
    (
        RelayErrorCode::NotFound,
        "NOT_FOUND",
        404,
        "中继上没有请求的内容",
    ),
    (
        RelayErrorCode::MethodNotAllowed,
        "METHOD_NOT_ALLOWED",
        405,
        "中继不支持这个请求方法",
    ),
    (
        RelayErrorCode::RevisionConflict,
        "REVISION_CONFLICT",
        409,
        "文档已被其它设备修改",
    ),
    (
        RelayErrorCode::CursorExpired,
        "CURSOR_EXPIRED",
        410,
        "增量游标已过期，需要全量重新同步",
    ),
    (
        RelayErrorCode::PayloadTooLarge,
        "PAYLOAD_TOO_LARGE",
        413,
        "内容超过中继允许的大小",
    ),
    (
        RelayErrorCode::RateLimited,
        "RATE_LIMITED",
        429,
        "请求过于频繁，中继要求稍后再试",
    ),
    (
        RelayErrorCode::TooManyWaiters,
        "TOO_MANY_WAITERS",
        429,
        "中继上挂起的长轮询太多，稍后再试",
    ),
    (RelayErrorCode::Internal, "INTERNAL", 500, "中继内部出错"),
    (
        RelayErrorCode::InsufficientStorage,
        "INSUFFICIENT_STORAGE",
        507,
        "中继的存储空间已满",
    ),
    (
        RelayErrorCode::SchemaMismatch,
        SCHEMA_MISMATCH.1,
        SCHEMA_MISMATCH.0,
        "两台电脑的 ATM 版本不一样",
    ),
];

const LOCAL: &[(RelayErrorCode, &str, &str)] = &[
    (RelayErrorCode::Network, "NETWORK", "连不上中继"),
    (
        RelayErrorCode::Unsupported,
        "UNSUPPORTED",
        "这台 Mac 还不能连别处的中继：请在「多台电脑」里让另一台电脑连到这台",
    ),
    (RelayErrorCode::KeyInvalid, "KEY_INVALID", "文档键不合法"),
    (
        RelayErrorCode::AppIdInvalid,
        "APP_ID_INVALID",
        "应用 ID 只能是小写字母、数字、- 和 _",
    ),
    (
        RelayErrorCode::AppMismatch,
        "APP_MISMATCH",
        "中继返回的应用与配置不一致",
    ),
    (
        RelayErrorCode::EmptyResponse,
        "EMPTY_RESPONSE",
        "中继没有返回文档",
    ),
    (RelayErrorCode::Aborted, "ABORTED", "同步已停止"),
];

impl RelayErrorCode {
    pub fn as_str(self) -> &'static str {
        if self == RelayErrorCode::RelayError {
            return "RELAY_ERROR";
        }
        REMOTE
            .iter()
            .find(|r| r.0 == self)
            .map(|r| r.1)
            .or_else(|| LOCAL.iter().find(|l| l.0 == self).map(|l| l.1))
            .unwrap_or("RELAY_ERROR")
    }
}

/// 中继要求的等待（秒）的上限；连接器自己另有 60 s 上限。
const MAX_RETRY_AFTER_SECONDS: f64 = 600.0;

/// 409 时中继返回的当前版本里，协议只用得上这几个数字；字符串与 `data` 一概不留。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConflictCurrent {
    pub revision: f64,
    pub schema_version: f64,
    pub size_bytes: f64,
}

/// 中继错误。`status` 为 0 表示本地判定。`message` 是本地写死的中文，不含中继返回的任何原文。
#[derive(Debug, Clone, PartialEq)]
pub struct RelayError {
    pub status: u16,
    pub code: RelayErrorCode,
    pub message: String,
    pub retry_after: Option<f64>,
    pub current: Option<ConflictCurrent>,
}

impl fmt::Display for RelayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RelayError {}

impl RelayError {
    /// HTTP 错误：`code` 不在白名单、或与 `status` 对不上时归为 `RELAY_ERROR`。文字一律用白名单里的。
    pub fn http(status: u16, code: &str) -> RelayError {
        let (code, message) = match REMOTE.iter().find(|r| r.1 == code) {
            Some(r) if r.2 == status => (r.0, r.3),
            _ if status >= 500 => (RelayErrorCode::RelayError, "中继暂时不可用"),
            _ => (RelayErrorCode::RelayError, "中继拒绝了这个请求"),
        };
        RelayError {
            status,
            code,
            message: message.to_owned(),
            retry_after: None,
            current: None,
        }
    }

    /// 本地判定的错误，用固定文字。
    pub fn local(code: RelayErrorCode) -> RelayError {
        let message = LOCAL
            .iter()
            .find(|l| l.0 == code)
            .map_or("中继请求失败", |l| l.2);
        RelayError::local_with(code, message.to_owned())
    }

    /// 本地判定的错误，文字由调用方给（只能是本地写死的文字）。
    fn local_with(code: RelayErrorCode, message: String) -> RelayError {
        RelayError {
            status: 0,
            code,
            message,
            retry_after: None,
            current: None,
        }
    }

    pub fn aborted() -> RelayError {
        RelayError::local(RelayErrorCode::Aborted)
    }

    pub fn is_aborted(&self) -> bool {
        self.code == RelayErrorCode::Aborted
    }

    /// 地址里的名字解析不到（系统错误码在 [`network_error`] 里只留名字）。
    pub fn is_unknown_name(&self) -> bool {
        self.code == RelayErrorCode::Network && self.message.contains("NAME_NOT_RESOLVED")
    }

    /// token 无效、被撤销或无权访问该应用：重试没有意义。
    pub fn is_auth_failure(&self) -> bool {
        self.status == 401 || self.status == 403
    }
}

/// 只认非负的有限数，向上取整，最多 600。
fn retry_after_seconds(value: Option<f64>) -> Option<f64> {
    value
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v.ceil().min(MAX_RETRY_AFTER_SECONDS))
}

/// 系统错误码名：`^[A-Z][A-Z0-9_]{2,47}$`。
fn is_system_code(code: &str) -> bool {
    let b = code.as_bytes();
    (3..=48).contains(&b.len())
        && b[0].is_ascii_uppercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
}

fn network_error(failure: NetFailure) -> RelayError {
    match failure {
        NetFailure::Cancelled => RelayError::aborted(),
        NetFailure::Unsupported => RelayError::local(RelayErrorCode::Unsupported),
        NetFailure::Timeout => {
            RelayError::local_with(RelayErrorCode::Network, "连接中继超时".to_owned())
        }
        NetFailure::Failed { code } => {
            let detail = code
                .filter(|c| is_system_code(c))
                .map(|c| format!("（{c}）"))
                .unwrap_or_default();
            RelayError::local_with(RelayErrorCode::Network, format!("连不上中继{detail}"))
        }
    }
}

// ─── 有界限流等待的中继句柄 ───

/// 一个请求遇到限流（429）最多重试的次数。
pub const PATIENT_RETRIES: u32 = 4;
/// 一次等待的上限（中继给的 `retry_after` 超过它也只等这么久）；没给时等 1 秒。
pub const PATIENT_WAIT_MAX: Duration = Duration::from_secs(2);
/// 一个句柄（密钥库的一轮）里累计等待的上限：到了就把限流交给调用方（停在半路，下一轮接着做）。
pub const PATIENT_WAIT_TOTAL: Duration = Duration::from_secs(10);

/// 自带有界 429 等待重试的中继句柄（评审 vault-sync R3-1）：读（含列表翻页）、写、删都只经这里的四个方法，
/// 共用同一份等待额度。拿到它的一方（密钥库这一步）碰不到底下的 [`RelayClient`]，所以不会有「某个方向没接重试」。
///
/// 写与删的 `still` 在每次等完、重发之前问一次（出站暂停之类）：返回 `false` 就不重发，把这次限流交出去。重发的是
/// 同一个请求（同样的键、同样的 CAS 修订号与内容），版本条件不因等待而放宽。
pub struct Patient<'a> {
    client: &'a RelayClient,
    waited: std::cell::Cell<Duration>,
}

impl<'a> Patient<'a> {
    pub fn new(client: &'a RelayClient) -> Patient<'a> {
        Patient {
            client,
            waited: std::cell::Cell::new(Duration::ZERO),
        }
    }

    /// 这是限流、这个请求的重试次数与这个句柄的等待额度都还有余量：等一会儿，返回 `true`（重发同一个请求）。
    fn backoff(&self, e: &RelayError, tries: u32) -> bool {
        if e.code != RelayErrorCode::RateLimited || tries >= PATIENT_RETRIES {
            return false;
        }
        let wait = e
            .retry_after
            .map_or(Duration::from_secs(1), Duration::from_secs_f64)
            .min(PATIENT_WAIT_MAX);
        let total = self.waited.get() + wait;
        if total > PATIENT_WAIT_TOTAL {
            return false;
        }
        self.waited.set(total);
        std::thread::sleep(wait);
        true
    }

    fn retry<T>(
        &self,
        still: impl Fn() -> bool,
        mut send: impl FnMut() -> Result<T, RelayError>,
    ) -> Result<T, RelayError> {
        let mut tries = 0;
        loop {
            match send() {
                Err(e) if self.backoff(&e, tries) && still() => tries += 1,
                other => return other,
            }
        }
    }

    pub fn get_document(&self, key: &str) -> Result<Option<Document>, RelayError> {
        self.retry(|| true, || self.client.get_document(key, None))
    }

    /// 列表的每一页各自重试；已经读到的页不重读。
    pub fn list_documents(&self, prefix: &str) -> Result<Vec<DocumentMeta>, RelayError> {
        self.client
            .list_documents_with(prefix, |e, tries| self.backoff(e, tries))
    }

    pub fn put_document(
        &self,
        key: &str,
        expected_revision: f64,
        data: &Value,
        still: impl Fn() -> bool,
    ) -> Result<Document, RelayError> {
        self.retry(still, || {
            self.client.put_document(key, expected_revision, data)
        })
    }

    pub fn delete_document(
        &self,
        key: &str,
        expected_revision: f64,
        still: impl Fn() -> bool,
    ) -> Result<bool, RelayError> {
        self.retry(still, || {
            self.client.delete_document(key, expected_revision)
        })
    }
}

// ─── 中继返回的结构 ───

#[derive(Debug, Clone, PartialEq)]
pub struct DocumentMeta {
    pub key: String,
    pub revision: f64,
    pub schema_version: f64,
    pub updated_at: String,
    pub updated_by_device: Option<String>,
    pub size_bytes: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub meta: DocumentMeta,
    /// 缺了是 `None`（2.x 的 `undefined`），与 `null` 区分开。
    pub data: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeOp {
    Put,
    Delete,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub seq: f64,
    pub key: String,
    pub revision: f64,
    pub op: ChangeOp,
    pub device_id: Option<String>,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChangesPage {
    pub changes: Vec<Change>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub app_id: String,
    /// 服务端支持 `changes?wait=` 长轮询（atm-relay 扩展）。
    pub long_poll: bool,
    pub max_wait: f64,
    pub server: String,
    pub version: Option<String>,
}

/// JS 的 `typeof x === "number" && Number.isFinite(x) ? x : fallback`。
/// 应用的用量（`GET /v1/apps/{app}`）。上限只有 atm-relay 给（`relay.max_documents`、`relay.max_app_bytes`），
/// AyanamiCloud 没有就是 `None`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub documents: u64,
    pub bytes: u64,
    pub max_documents: Option<u64>,
    pub max_bytes: Option<u64>,
}

fn num(value: Option<&Value>, fallback: f64) -> f64 {
    value
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .unwrap_or(fallback)
}

fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

/// JS 的 `String(raw ?? "")`。
fn js_string(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => js_number_text(n.as_f64().unwrap_or(0.0)),
        Some(Value::Array(_)) | Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

/// 数在 JSON 与查询串里按 JS 的写法（`String(n)`）。
use crate::snapshot::js_number_text;

fn js_number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0 {
        Value::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
    }
}

/// 非负安全整数，否则取 fallback。
fn count(value: Option<&Value>, fallback: f64) -> f64 {
    match value.and_then(Value::as_f64) {
        Some(n) if n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n) => n,
        _ => fallback,
    }
}

/// 中继自报的名字与版本只当标签：`^[A-Za-z0-9][A-Za-z0-9.+-]{0,31}$`，不合就丢掉。
fn label(value: Option<&Value>) -> Option<String> {
    let s = value?.as_str()?;
    let b = s.as_bytes();
    ((1..=32).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(c)))
    .then(|| s.to_owned())
}

/// 2.x `parseObject`：空正文或不是 JSON 是 `None`；数组与对象都算「对象」（`typeof` 都是 object），
/// 数组上取不到任何字段，这里当作空对象。
fn parse_object(body: &[u8]) -> Option<Map<String, Value>> {
    if body.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(body);
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    match serde_json::from_str::<Value>(text).ok()? {
        Value::Object(m) => Some(m),
        Value::Array(_) => Some(Map::new()),
        _ => None,
    }
}

fn as_object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

fn to_meta(raw: &Map<String, Value>) -> DocumentMeta {
    DocumentMeta {
        key: js_string(raw.get("key")),
        revision: num(raw.get("revision"), 0.0),
        schema_version: num(raw.get("schema_version"), 1.0),
        updated_at: text(raw.get("updated_at")).unwrap_or_default(),
        updated_by_device: text(raw.get("updated_by_device")),
        size_bytes: num(raw.get("size_bytes"), 0.0),
    }
}

fn to_document(raw: &Map<String, Value>) -> Document {
    Document {
        meta: to_meta(raw),
        data: raw.get("data").cloned(),
    }
}

fn to_change(raw: &Value) -> Change {
    let empty = Map::new();
    let raw = raw.as_object().unwrap_or(&empty);
    Change {
        seq: num(raw.get("seq"), 0.0),
        key: js_string(raw.get("key")),
        revision: num(raw.get("revision"), 0.0),
        op: if raw.get("op").and_then(Value::as_str) == Some("delete") {
            ChangeOp::Delete
        } else {
            ChangeOp::Put
        },
        device_id: text(raw.get("device_id")),
        at: text(raw.get("at")).unwrap_or_default(),
    }
}

/// 数组里的每一项；不是数组就是空。数组里不是对象的项照 2.x 当作空对象处理。
fn items(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// HTTP 错误响应 → RelayError。只读三样结构化数据：错误码（交给白名单）、等待秒数（只认数字）、
/// 409 的当前修订号等数字。
fn error_from_response(response: &HttpResponse, body: Option<&Map<String, Value>>) -> RelayError {
    let empty = Map::new();
    let detail = body
        .and_then(|b| b.get("error"))
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let code = detail
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("RELAY_ERROR");
    let mut error = RelayError::http(response.status, code);
    let header = js_trim(response.header("Retry-After").unwrap_or(""));
    let retry = match detail.get("retry_after") {
        Some(Value::Number(n)) => n.as_f64(),
        _ if (1..=6).contains(&header.len()) && header.bytes().all(|b| b.is_ascii_digit()) => {
            header.parse::<f64>().ok()
        }
        _ => None,
    };
    error.retry_after = retry_after_seconds(retry);
    if response.status == 409
        && let Some(current) = as_object(body.and_then(|b| b.get("current")))
    {
        error.current = Some(ConflictCurrent {
            revision: count(current.get("revision"), 0.0),
            schema_version: count(current.get("schema_version"), 1.0),
            size_bytes: count(current.get("size_bytes"), 0.0),
        });
    }
    error
}

/// `encodeURIComponent`。
pub fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn assert_key(key: &str) -> Result<(), RelayError> {
    // 键可能来自中继的变更流或列表，不把它拼进错误文字。
    if is_doc_key(key) {
        Ok(())
    } else {
        Err(RelayError::local(RelayErrorCode::KeyInvalid))
    }
}

/// 列文档最多翻这么多页（每页 500，即 5 万个）。翻完还有游标就报错，不把截断的列表当成全部（评审 sync-tail R1-6）。
pub const MAX_LIST_PAGES: usize = 100;
/// 列文档每页的条数。
pub const LIST_PAGE: usize = 500;

/// 列文档翻完预算还没列完时的说明（本地写死，不含中继原文）。
pub const LIST_TRUNCATED: &str = "中继上这一类文档超过 5 万个，客户端列不完：为免把不完整的列表当成全部，这次停下（请清理中继上的旧数据）";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);

/// 一个中继、一个应用、一枚 token。`Debug` 不打印 token。
#[derive(Clone)]
pub struct RelayClient {
    base_url: String,
    app_id: String,
    token: String,
    transport: Arc<dyn Transport>,
    timeout: Duration,
    lifetime: Option<Cancel>,
    lan: Option<Arc<Lan>>,
}

/// 连局域网里的主机时多出来的（ADR-021）：每个请求带上结构版本与本机机器号；键表留在内存里，每轮一个请求取新增的
/// （[`RelayClient::refresh`]），列表就地回答。
struct Lan {
    schema: String,
    site: Option<String>,
    index: Mutex<Index>,
}

#[derive(Default)]
struct Index {
    /// 已经取到主机的第几次写入。
    latest: i64,
    keys: BTreeMap<String, f64>,
    /// 主机自己的机器号、它用到过的号都小于几（`atm_lan_relay::Relay::introduce`）。
    host: Option<u16>,
    used: u32,
}

impl Lan {
    fn index(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl fmt::Debug for RelayClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayClient")
            .field("base_url", &self.base_url)
            .field("app_id", &self.app_id)
            .finish_non_exhaustive()
    }
}

pub struct RelayClientOptions {
    pub base_url: String,
    pub app_id: String,
    pub token: String,
    pub transport: Arc<dyn Transport>,
    /// 普通请求超时，默认 20 s。长轮询在 wait 之上再加 15 s。
    pub timeout: Option<Duration>,
    /// 会话的生命周期：取消后在途与之后的请求都立即失败。
    pub lifetime: Option<Cancel>,
}

struct Reply {
    body: Option<Map<String, Value>>,
}

impl RelayClient {
    /// 地址不合法时返回协议层的 `RELAY_URL_INVALID`，应用 ID 不合法时返回 `APP_ID_INVALID`。
    pub fn new(options: RelayClientOptions) -> Result<RelayClient, ClientError> {
        let base_url = normalize_relay_url(&options.base_url).map_err(ClientError::Url)?;
        Self::build(options, base_url, None)
    }

    /// 连局域网里的主机（ADR-021）：地址按桌面的规则，`schema` 是本机的数据库结构版本，`site` 是本机机器号。
    pub fn lan(
        options: RelayClientOptions,
        schema: i64,
        site: Option<u16>,
    ) -> Result<RelayClient, ClientError> {
        let base_url = normalize_desk_url(&options.base_url).map_err(ClientError::Url)?;
        let lan = Lan {
            schema: schema.to_string(),
            site: site.map(|s| s.to_string()),
            index: Mutex::default(),
        };
        Self::build(options, base_url, Some(Arc::new(lan)))
    }

    fn build(
        options: RelayClientOptions,
        base_url: String,
        lan: Option<Arc<Lan>>,
    ) -> Result<RelayClient, ClientError> {
        if !is_app_id(&options.app_id) {
            return Err(ClientError::Relay(RelayError::local(
                RelayErrorCode::AppIdInvalid,
            )));
        }
        Ok(RelayClient {
            base_url,
            app_id: options.app_id,
            token: options.token,
            transport: options.transport,
            timeout: options.timeout.unwrap_or(DEFAULT_TIMEOUT),
            lifetime: options.lifetime,
            lan,
        })
    }

    pub fn is_lan(&self) -> bool {
        self.lan.is_some()
    }

    /// 掐断这个客户端在途与以后的请求（构造时给了 `lifetime` 的）。
    pub fn abort(&self) {
        if let Some(c) = &self.lifetime {
            c.cancel();
        }
    }

    /// 局域网主机自己的机器号（还没有是 `None`）与「它用到过的号都小于几」。
    pub fn host(&self) -> (Option<u16>, u32) {
        self.lan.as_ref().map_or((None, 0), |l| {
            let index = l.index();
            (index.host, index.used)
        })
    }

    /// 键表里这个键的修订号（局域网）；没有这个键是 `None`。
    pub fn revision_here(&self, key: &str) -> Option<f64> {
        self.lan.as_ref()?.index().keys.get(key).copied()
    }

    /// 取主机上新增、删掉的键，并进内存里的键表。`prefix` 是整个空间。没有变化时就是一个请求。连的不是局域网的主机
    /// 时什么都不做。
    pub fn refresh(&self, prefix: &str) -> Result<(), RelayError> {
        let Some(lan) = &self.lan else {
            return Ok(());
        };
        let not_a_host = || RelayError::local(RelayErrorCode::AppMismatch);
        loop {
            // 请求在路上时不占着键表：状态页也要看它。
            let since = lan.index().latest;
            let url = self.url(
                "/documents",
                &[
                    ("prefix", Some(prefix.to_owned())),
                    ("since", Some(since.to_string())),
                ],
            );
            let body = self
                .request("GET", url, None, None, None)?
                .body
                .ok_or_else(not_a_host)?;
            let (Some(changed), Some(latest)) = (
                body.get("changed").and_then(Value::as_array),
                body.get("latest").and_then(Value::as_i64),
            ) else {
                return Err(not_a_host());
            };
            let mut index = lan.index();
            for c in changed {
                let (Some(key), Some(revision)) = (
                    c.get(0).and_then(Value::as_str),
                    c.get(1).and_then(Value::as_f64),
                ) else {
                    return Err(not_a_host());
                };
                index.keys.insert(key.to_owned(), revision);
            }
            for key in items(body.get("deleted")).iter().filter_map(Value::as_str) {
                index.keys.remove(key);
            }
            let number = |name: &str| body.get(name).and_then(Value::as_u64);
            index.host = number("host").and_then(|h| u16::try_from(h).ok());
            index.used = number("used").map_or(0, |u| u32::try_from(u).unwrap_or(0));
            // 不往前走就停：对方说还有、却什么都没给时不会一直问下去。
            let more = body.get("more") == Some(&Value::Bool(true)) && latest > since;
            index.latest = latest;
            if !more {
                return Ok(());
            }
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn app_id(&self) -> &str {
        &self.app_id
    }

    fn url(&self, path: &str, query: &[(&str, Option<String>)]) -> String {
        let url = format!(
            "{}/v1/apps/{}{path}",
            self.base_url,
            encode_component(&self.app_id)
        );
        let params: Vec<String> = query
            .iter()
            .filter_map(|(name, value)| {
                value
                    .as_deref()
                    .filter(|v| !v.is_empty())
                    .map(|v| format!("{}={}", encode_component(name), encode_component(v)))
            })
            .collect();
        if params.is_empty() {
            url
        } else {
            format!("{url}?{}", params.join("&"))
        }
    }

    fn request(
        &self,
        method: &'static str,
        url: String,
        body: Option<Value>,
        timeout: Option<Duration>,
        cancel: Option<&Cancel>,
    ) -> Result<Reply, RelayError> {
        let mut headers = vec![
            ("Authorization", format!("Bearer {}", self.token)),
            ("Accept", "application/json".to_owned()),
        ];
        if let Some(lan) = &self.lan {
            headers.push((SCHEMA_HEADER, lan.schema.clone()));
            if let Some(site) = &lan.site {
                headers.push((SITE_HEADER, site.clone()));
            }
        }
        let body = body.map(|b| {
            headers.push(("Content-Type", "application/json".to_owned()));
            serde_json::to_vec(&b).unwrap_or_default()
        });
        let request = HttpRequest {
            method,
            url,
            headers,
            body,
            timeout: timeout.unwrap_or(self.timeout),
        };
        let mut tokens: Vec<&Cancel> = Vec::with_capacity(2);
        if let Some(c) = cancel {
            tokens.push(c);
        }
        if let Some(c) = &self.lifetime {
            tokens.push(c);
        }
        let response = self
            .transport
            .send(&request, &tokens)
            .map_err(network_error)?;
        let parsed = parse_object(&response.body);
        if response.status >= 400 {
            return Err(error_from_response(&response, parsed.as_ref()));
        }
        Ok(Reply { body: parsed })
    }

    pub fn probe(&self) -> Result<Probe, RelayError> {
        let reply = self.request("GET", self.url("", &[]), None, None, None)?;
        let body = reply
            .body
            .filter(|b| b.get("id").and_then(Value::as_str) == Some(self.app_id.as_str()))
            .ok_or_else(|| RelayError::local(RelayErrorCode::AppMismatch))?;
        let relay = as_object(body.get("relay"));
        let field = |name: &str| relay.and_then(|r| r.get(name));
        Ok(Probe {
            app_id: self.app_id.clone(),
            long_poll: field("long_poll") == Some(&Value::Bool(true)),
            max_wait: num(field("max_wait"), 0.0).clamp(0.0, 25.0),
            server: label(field("name")).unwrap_or_else(|| "app-data".to_owned()),
            version: label(field("version")),
        })
    }

    /// 应用的文档数与字节数，以及中继给出的上限。答复里没有文档数时是 `None`（读不出用量，不是错误）。
    pub fn usage(&self) -> Result<Option<Usage>, RelayError> {
        let reply = self.request("GET", self.url("", &[]), None, None, None)?;
        let Some(body) = reply
            .body
            .filter(|b| b.get("id").and_then(Value::as_str) == Some(self.app_id.as_str()))
        else {
            return Err(RelayError::local(RelayErrorCode::AppMismatch));
        };
        let count = |v: Option<&Value>| v.and_then(Value::as_u64);
        let relay = as_object(body.get("relay"));
        Ok(count(body.get("document_count")).map(|documents| Usage {
            documents,
            bytes: count(body.get("storage_bytes")).unwrap_or(0),
            max_documents: count(relay.and_then(|r| r.get("max_documents"))).filter(|n| *n > 0),
            max_bytes: count(relay.and_then(|r| r.get("max_app_bytes"))).filter(|n| *n > 0),
        }))
    }

    pub fn get_document(
        &self,
        key: &str,
        cancel: Option<&Cancel>,
    ) -> Result<Option<Document>, RelayError> {
        assert_key(key)?;
        let url = self.url(&format!("/documents/{}", encode_component(key)), &[]);
        match self.request("GET", url, None, None, cancel) {
            Ok(reply) => Ok(reply.body.as_ref().map(to_document)),
            Err(e) if e.status == 404 => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `expected_revision` 为 0 表示新建。修订号不符时是 409，`current` 带当前版本（若存在）。
    pub fn put_document(
        &self,
        key: &str,
        expected_revision: f64,
        data: &Value,
    ) -> Result<Document, RelayError> {
        assert_key(key)?;
        let url = self.url(&format!("/documents/{}", encode_component(key)), &[]);
        let body = json!({ "expected_revision": js_number(expected_revision), "data": data });
        let reply = self.request("PUT", url, Some(body), None, None)?;
        reply
            .body
            .as_ref()
            .map(to_document)
            .ok_or_else(|| RelayError::local(RelayErrorCode::EmptyResponse))
    }

    /// 已经不存在时返回 `false`。
    pub fn delete_document(&self, key: &str, expected_revision: f64) -> Result<bool, RelayError> {
        assert_key(key)?;
        let url = self.url(
            &format!("/documents/{}", encode_component(key)),
            &[("expected_revision", Some(js_number_text(expected_revision)))],
        );
        match self.request("DELETE", url, None, None, None) {
            Ok(_) => Ok(true),
            Err(e) if e.status == 404 => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn list_documents(&self, prefix: &str) -> Result<Vec<DocumentMeta>, RelayError> {
        self.list_documents_with(prefix, |_, _| false)
    }

    /// 内存里的键表在 `prefix` 下的那一段（局域网）。只有键与修订号，连接器也只用这两项。
    fn listed_here(&self, prefix: &str) -> Option<Vec<DocumentMeta>> {
        let index = self.lan.as_ref()?.index();
        Some(
            index
                .keys
                .range(prefix.to_owned()..)
                .take_while(|(k, _)| k.starts_with(prefix))
                .map(|(k, r)| DocumentMeta {
                    key: k.clone(),
                    revision: *r,
                    schema_version: 1.0,
                    updated_at: String::new(),
                    updated_by_device: None,
                    size_bytes: 0.0,
                })
                .collect(),
        )
    }

    /// [`Self::list_documents`]，某一页失败时先问 `retry(错误, 这一页已重试的次数)`：返回 `true` 就重读同一页
    /// （调用方在里面等限流），`false` 就把错误交出去。已经读到的页不重读。
    pub fn list_documents_with(
        &self,
        prefix: &str,
        mut retry: impl FnMut(&RelayError, u32) -> bool,
    ) -> Result<Vec<DocumentMeta>, RelayError> {
        if let Some(here) = self.listed_here(prefix) {
            return Ok(here);
        }
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_LIST_PAGES {
            let url = self.url(
                "/documents",
                &[
                    ("prefix", Some(prefix.to_owned())),
                    ("cursor", cursor.clone()),
                    ("limit", Some(LIST_PAGE.to_string())),
                ],
            );
            let mut tries = 0;
            let reply = loop {
                match self.request("GET", url.clone(), None, None, None) {
                    Err(e) if retry(&e, tries) => tries += 1,
                    other => break other?,
                }
            };
            let body = reply.body.unwrap_or_default();
            let documents = items(body.get("documents"));
            let empty = Map::new();
            out.extend(
                documents
                    .iter()
                    .map(|d| to_meta(d.as_object().unwrap_or(&empty))),
            );
            cursor = text(body.get("next_cursor"));
            if cursor.as_deref().is_none_or(str::is_empty) || documents.is_empty() {
                return Ok(out);
            }
        }
        Err(RelayError::local_with(
            RelayErrorCode::RelayError,
            LIST_TRUNCATED.to_owned(),
        ))
    }

    /// 变更流的一页。`wait > 0` 时长轮询（最多 25 s，请求超时在它之上再加 15 s）。
    pub fn changes(
        &self,
        cursor: Option<&str>,
        limit: Option<u32>,
        wait: f64,
        cancel: Option<&Cancel>,
    ) -> Result<ChangesPage, RelayError> {
        let wait = if wait > 0.0 {
            wait.floor().min(25.0)
        } else {
            0.0
        };
        let timeout = if wait > 0.0 {
            Duration::from_secs_f64(wait + 15.0)
        } else {
            self.timeout
        };
        let url = self.url(
            "/changes",
            &[
                ("cursor", cursor.map(str::to_owned)),
                ("limit", Some(limit.unwrap_or(500).to_string())),
                ("wait", (wait > 0.0).then(|| js_number_text(wait))),
            ],
        );
        let reply = self.request("GET", url, None, Some(timeout), cancel)?;
        let body = reply.body.unwrap_or_default();
        Ok(ChangesPage {
            changes: items(body.get("changes")).iter().map(to_change).collect(),
            // 没有新变更时 AyanamiCloud 原样返回游标；从头拉且为空时返回 null。
            next_cursor: text(body.get("next_cursor")).or_else(|| cursor.map(str::to_owned)),
            has_more: body.get("has_more") == Some(&Value::Bool(true)),
        })
    }
}

/// 构造客户端时的错误：地址不合法是协议层的错误，应用 ID 不合法是中继客户端的。
#[derive(Debug, Clone, PartialEq)]
pub enum ClientError {
    Url(atm_sync_protocol::SyncError),
    Relay(RelayError),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::Url(e) => f.write_str(&e.message()),
            ClientError::Relay(e) => f.write_str(&e.message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_bound_to_one_status() {
        assert_eq!(
            RelayError::http(409, "REVISION_CONFLICT").code,
            RelayErrorCode::RevisionConflict
        );
        let wrong = RelayError::http(500, "REVISION_CONFLICT");
        assert_eq!(
            (wrong.code, wrong.message.as_str()),
            (RelayErrorCode::RelayError, "中继暂时不可用")
        );
        for code in [
            "constructor",
            "__proto__",
            "NETWORK",
            "ABORTED",
            "RELAY_ERROR",
        ] {
            let e = RelayError::http(400, code);
            assert_eq!(
                (e.code, e.message.as_str()),
                (RelayErrorCode::RelayError, "中继拒绝了这个请求")
            );
        }
        for (code, name, status, _) in REMOTE {
            assert_eq!(RelayError::http(*status, name).code, *code);
            assert_eq!(code.as_str(), *name);
        }
    }

    /// 中继一直给游标：翻完预算就报错，不把截断的列表当成全部（评审 sync-tail R1-6）。
    #[test]
    fn a_listing_that_never_ends_is_an_error_not_a_short_list() {
        use crate::transport::{Cancel, HttpRequest, HttpResponse, NetFailure, Transport};
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Endless(AtomicUsize, usize);
        impl Transport for Endless {
            fn send(&self, _: &HttpRequest, _: &[&Cancel]) -> Result<HttpResponse, NetFailure> {
                let n = self.0.fetch_add(1, Ordering::SeqCst);
                let cursor = if n + 1 < self.1 {
                    json!(format!("c{n}"))
                } else {
                    Value::Null
                };
                let body = json!({
                    "documents": [{ "key": format!("atm2/x/{n}"), "revision": 1, "schema_version": 1,
                                    "updated_at": "2026-12-14T00:00:00.000Z", "size_bytes": 1 }],
                    "next_cursor": cursor,
                });
                Ok(HttpResponse {
                    status: 200,
                    headers: vec![("content-type".into(), "application/json".into())],
                    body: serde_json::to_vec(&body).unwrap(),
                })
            }
        }
        let client = |pages: usize| {
            RelayClient::new(RelayClientOptions {
                base_url: "https://relay.example.com".into(),
                app_id: "atm".into(),
                token: "t".into(),
                transport: std::sync::Arc::new(Endless(AtomicUsize::new(0), pages)),
                timeout: None,
                lifetime: None,
            })
            .unwrap()
        };
        // 正好在预算内列完：照常返回全部。
        assert_eq!(
            client(MAX_LIST_PAGES)
                .list_documents("atm2/")
                .unwrap()
                .len(),
            MAX_LIST_PAGES
        );
        // 多一页：报错。
        let e = client(MAX_LIST_PAGES + 1)
            .list_documents("atm2/")
            .unwrap_err();
        assert_eq!((e.status, e.code), (0, RelayErrorCode::RelayError));
        assert_eq!(e.message, LIST_TRUNCATED);
    }

    #[test]
    fn retry_after_is_clamped_and_rounded_up() {
        assert_eq!(retry_after_seconds(Some(2.1)), Some(3.0));
        assert_eq!(retry_after_seconds(Some(1e9)), Some(600.0));
        assert_eq!(retry_after_seconds(Some(-1.0)), None);
        assert_eq!(retry_after_seconds(None), None);
    }

    #[test]
    fn components_are_encoded_like_encode_uri_component() {
        assert_eq!(
            encode_component("atm1/a.b_c-d~e*f'(g)!"),
            "atm1%2Fa.b_c-d~e*f'(g)!"
        );
        assert_eq!(encode_component("空 &="), "%E7%A9%BA%20%26%3D");
    }

    #[test]
    fn numbers_render_like_javascript() {
        assert_eq!(js_number_text(3.0), "3");
        assert_eq!(js_number_text(1.5), "1.5");
        assert_eq!(js_number(7.0), json!(7));
        assert_eq!(js_string(Some(&json!(12))), "12");
        assert_eq!(js_string(Some(&json!(true))), "true");
        assert_eq!(js_string(None), "");
    }
}
