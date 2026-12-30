//! 局域网中继（ADR-021 §1）：主机的 ATM 进程里带的一个小中继，另一台电脑直接连它。
//!
//! 与自建的 `atm-relay` 同一套文档接口、同样的错误码，只做桌面连接器用得到的部分：
//!
//! ```text
//! GET    /v1/apps/atm                     文档数与字节数
//! GET    /v1/apps/atm/documents           按前缀分页列出
//! GET    /v1/apps/atm/documents?since=N   这之后变了哪些键（连接器每轮一个请求，见 [`Relay`]）
//! GET    /v1/apps/atm/documents/{键}
//! PUT    /v1/apps/atm/documents/{键}      {expected_revision, data}
//! DELETE /v1/apps/atm/documents/{键}?expected_revision=N
//! ```
//!
//! 它只见到密文。局域网里是明文 http，令牌可能被同网段的人看到，所以只许追加：覆盖只许名册，删除只许密钥库的旧
//! 版本与随任务带过去的代码（取走就删）；只收一个空间；只收局域网里的来源；浏览器发来的一律拒绝。主机自己的连接器在
//! 进程内直接调 [`Relay::handle`]，不走网络。Agent 的接口不在这里，这个端口上也够不着。

pub mod net;
mod server;
mod store;

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use atm_sync_protocol::desk::keys::{code_prefix, roster_key, space_prefix, vault_prefix};
use atm_sync_protocol::desk::lan::is_lan_ip;
use atm_sync_protocol::keys::is_doc_key;
use serde_json::{Value, json};

pub use server::{Server, bind, bind_free};
use store::{Doc, Store};

/// 请求体、单个文档 `data` 的上限：与 `apps/relay/src/limits.ts` 相同。
pub const MAX_BODY: usize = 300 * 1024;
pub const MAX_DATA: usize = 256 * 1024;
/// `since` 一页最多这么多个键。
pub const CHANGES_PAGE: usize = 20_000;
const LIST_PAGE_MAX: usize = 500;

/// 请求带的数据库结构版本：与主机不同就拒绝，免得旧版把新字段写空。
pub const SCHEMA_HEADER: &str = "X-ATM-Schema";
/// 请求来自几号机：主机据此记「另一台上次什么时候来过」。
pub const SITE_HEADER: &str = "X-ATM-Site";
/// 版本不同时的 `(状态, 码)`。
pub const SCHEMA_MISMATCH: (u16, &str) = (412, "SCHEMA_MISMATCH");

const APP: &str = "/v1/apps/atm";

/// 一个请求的头部。`from` 是来源地址；主机自己在进程内调用时是 `None`。
#[derive(Clone, Copy)]
pub struct Head<'a> {
    pub method: &'a str,
    /// 未解码的路径。
    pub path: &'a str,
    /// 未解码的查询串，不带 `?`。
    pub query: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub from: Option<IpAddr>,
}

impl Head<'_> {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
    }

    fn param(&self, name: &str) -> Option<String> {
        self.query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(n, _)| *n == name)
            .and_then(|(_, v)| decode(v))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// JSON 文本；204 时为空。
    pub body: Vec<u8>,
}

impl Response {
    fn json(status: u16, body: &Value) -> Response {
        Response {
            status,
            body: body.to_string().into_bytes(),
        }
    }

    fn error(status: u16, code: &str, message: &str) -> Response {
        Self::json(
            status,
            &json!({ "error": { "code": code, "message": message } }),
        )
    }
}

type Handled = Result<Response, Response>;

fn invalid(message: &str) -> Response {
    Response::error(400, "INVALID_ARGUMENT", message)
}

fn forbidden(message: &str) -> Response {
    Response::error(403, "FORBIDDEN", message)
}

fn missing() -> Response {
    Response::error(404, "NOT_FOUND", "不存在")
}

fn broken(e: rusqlite::Error) -> Response {
    // 磁盘满时说清楚；别的只说内部错误，不把本机路径之类带给对方。
    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
        return Response::error(507, "INSUFFICIENT_STORAGE", "主机的磁盘满了");
    }
    Response::error(500, "INTERNAL", "中继内部错误")
}

/// `%XX` 解码；不合法或不是 UTF-8 是 `None`。
fn decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let hex = [bytes.next()?, bytes.next()?];
        out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
    }
    String::from_utf8(out).ok()
}

/// 常量时间比较：耗时只取决于长度。
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub struct Relay {
    store: Mutex<Store>,
    token: String,
    schema: String,
    /// `atm2/<空间>/`：只收这个空间的键。
    space: String,
    roster: String,
    /// 许删的两个前缀：密钥库、随任务带过去的代码。
    removable: [String; 2],
    /// 机器号 → 最近一次请求的 Unix 毫秒。只算从网络来、令牌与版本都对的。
    seen: Mutex<HashMap<u16, i64>>,
    /// 主机自己的 `(机器号, 用过的机器号都小于它)`（[`Relay::introduce`]）。
    host: Mutex<(Option<u16>, u32)>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Relay {
    /// 打开（没有就建）一个空间的中继库。库里是别的空间的数据（上一次托管留下的）时先清空。
    /// `schema` 是主机的数据库结构版本。
    pub fn open(path: &Path, space_id: &str, token: &str, schema: i64) -> Result<Relay, String> {
        let key = |r: atm_sync_protocol::Result<String>| r.map_err(|e| e.to_string());
        let space = key(space_prefix(space_id))?;
        let store = Store::open(path, &space).map_err(|e| e.to_string())?;
        Ok(Relay {
            store: Mutex::new(store),
            token: token.to_owned(),
            schema: schema.to_string(),
            roster: key(roster_key(space_id))?,
            removable: [key(vault_prefix(space_id))?, key(code_prefix(space_id))?],
            space,
            seen: Mutex::default(),
            host: Mutex::default(),
        })
    }

    /// 上次用的端口；第一次是 `None`。
    pub fn port(&self) -> Option<u16> {
        lock(&self.store).port().ok().flatten()
    }

    pub fn set_port(&self, port: u16) -> Result<(), String> {
        lock(&self.store).set_port(port).map_err(|e| e.to_string())
    }

    /// 另一台电脑连过来、建好名册了没有。
    pub fn has_roster(&self) -> bool {
        matches!(lock(&self.store).get(&self.roster), Ok(Some(_)))
    }

    /// 主机自己是几号机（退出过又来的是它原来的号），以及它的数据里用到过的机器号都小于 `used`。随列表告诉另一台：
    /// 它才知道连着的是谁；建名册时也才避得开这些号。
    pub fn introduce(&self, site: Option<u16>, used: u32) {
        *lock(&self.host) = (site, used);
    }

    /// `site` 号机最近一次来的时间（Unix 毫秒）；主机这次启动之后没来过是 `None`。
    pub fn last_seen(&self, site: u16) -> Option<i64> {
        lock(&self.seen).get(&site).copied()
    }

    /// 放行还是拒绝，读请求体之前就能定。顺序就是检查顺序。
    pub fn admit(&self, head: &Head<'_>) -> Result<(), Response> {
        if head.from.is_some_and(|ip| !is_lan_ip(ip)) {
            return Err(forbidden("只接受局域网里的电脑"));
        }
        let browser = head.headers.iter().any(|(n, _)| {
            let n = n.to_ascii_lowercase();
            n == "origin" || n.starts_with("sec-fetch-")
        });
        if browser {
            return Err(forbidden("不接受来自浏览器页面的请求"));
        }
        let presented = head
            .header("Authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or_default();
        if !same(presented.as_bytes(), self.token.as_bytes()) {
            return Err(Response::error(401, "UNAUTHORIZED", "令牌不对"));
        }
        if head.header(SCHEMA_HEADER) != Some(&self.schema) {
            let (status, code) = SCHEMA_MISMATCH;
            return Err(Response::error(status, code, "两台电脑的 ATM 版本不一样"));
        }
        if head.from.is_some()
            && let Some(site) = head.header(SITE_HEADER).and_then(|s| s.parse().ok())
        {
            lock(&self.seen).insert(site, now_ms());
        }
        Ok(())
    }

    pub fn handle(&self, head: &Head<'_>, body: &[u8]) -> Response {
        match self.admit(head).and_then(|()| self.route(head, body)) {
            Ok(r) | Err(r) => r,
        }
    }

    fn route(&self, head: &Head<'_>, body: &[u8]) -> Handled {
        let rest = head.path.strip_prefix(APP).ok_or_else(missing)?;
        let key = rest.strip_prefix("/documents/");
        match (head.method, rest, key) {
            ("GET", "", _) => self.detail(),
            ("GET", "/documents", _) => match head.param("since") {
                Some(since) => self.changes(head, &since),
                None => self.list(head),
            },
            (method, _, Some(key)) => {
                let key = self.key(&decode(key).ok_or_else(|| invalid("文档键不合法"))?)?;
                match method {
                    "GET" => self.get(&key),
                    "PUT" => self.put(&key, body),
                    "DELETE" => self.delete(&key, head),
                    _ => Err(Response::error(405, "METHOD_NOT_ALLOWED", "不支持这个方法")),
                }
            }
            (_, "" | "/documents", _) => {
                Err(Response::error(405, "METHOD_NOT_ALLOWED", "不支持这个方法"))
            }
            _ => Err(missing()),
        }
    }

    /// 键合法，而且属于这个空间。
    fn key(&self, key: &str) -> Result<String, Response> {
        let whole = key.split('/').all(|s| !matches!(s, "" | "." | ".."));
        if !is_doc_key(key) || !whole {
            return Err(invalid("文档键不合法"));
        }
        if !key.starts_with(&self.space) {
            return Err(forbidden("不是这个配对的空间"));
        }
        Ok(key.to_owned())
    }

    fn detail(&self) -> Handled {
        let (documents, bytes) = lock(&self.store).usage().map_err(broken)?;
        Ok(Response::json(
            200,
            &json!({
                "id": "atm",
                "name": "ATM",
                "document_count": documents,
                "storage_bytes": bytes,
                "relay": { "name": "atm-lan", "version": env!("CARGO_PKG_VERSION"), "long_poll": false },
            }),
        ))
    }

    /// `since` 之后变过的键，按先后：
    /// `{"changed":[[键, 修订号]…],"deleted":[键…],"latest":N,"more":bool,"host":主机的机器号,"used":M}`；下一次从
    /// `latest` 接着问。只按整个空间问。`host`、`used` 见 [`Relay::introduce`]。
    fn changes(&self, head: &Head<'_>, since: &str) -> Handled {
        let since: i64 = since.parse().map_err(|_| invalid("since 不合法"))?;
        if head.param("prefix").as_deref() != Some(&self.space) {
            return Err(forbidden("不是这个配对的空间"));
        }
        let rows = lock(&self.store)
            .since(since, CHANGES_PAGE + 1)
            .map_err(broken)?;
        let more = rows.len() > CHANGES_PAGE;
        let page = &rows[..rows.len().min(CHANGES_PAGE)];
        let changed: Vec<Value> = page
            .iter()
            .filter(|c| !c.deleted)
            .map(|c| json!([c.key, c.revision]))
            .collect();
        let deleted: Vec<&str> = page
            .iter()
            .filter(|c| c.deleted)
            .map(|c| c.key.as_str())
            .collect();
        let (host, used) = *lock(&self.host);
        Ok(Response::json(
            200,
            &json!({
                "changed": changed,
                "deleted": deleted,
                "latest": page.last().map_or(since, |c| c.revision),
                "more": more,
                "host": host,
                "used": used,
            }),
        ))
    }

    fn list(&self, head: &Head<'_>) -> Handled {
        let prefix = head.param("prefix").unwrap_or_default();
        if !prefix.starts_with(&self.space) {
            return Err(forbidden("不是这个配对的空间"));
        }
        let limit = match head.param("limit") {
            None => 100,
            Some(l) => l
                .parse::<usize>()
                .map_err(|_| invalid("limit 不合法"))?
                .clamp(1, LIST_PAGE_MAX),
        };
        // 游标就是上一页的最后一个键。
        let after = head.param("cursor").unwrap_or_default();
        let docs = lock(&self.store)
            .list(&prefix, &after, limit + 1)
            .map_err(broken)?;
        let page = &docs[..docs.len().min(limit)];
        Ok(Response::json(
            200,
            &json!({
                "documents": page.iter().map(meta).collect::<Vec<_>>(),
                "next_cursor": if docs.len() > limit { page.last().map(|d| &d.key) } else { None },
            }),
        ))
    }

    fn get(&self, key: &str) -> Handled {
        let doc = lock(&self.store).get(key).map_err(broken)?;
        doc.map(|d| Response {
            status: 200,
            body: with_data(&d).into_bytes(),
        })
        .ok_or_else(missing)
    }

    fn put(&self, key: &str, body: &[u8]) -> Handled {
        if body.len() > MAX_BODY {
            return Err(Response::error(413, "PAYLOAD_TOO_LARGE", "请求体太大"));
        }
        let body: Value = serde_json::from_slice(body)
            .map_err(|_| Response::error(400, "BAD_REQUEST", "请求体不是 JSON"))?;
        let expected = body
            .get("expected_revision")
            .and_then(Value::as_i64)
            .filter(|n| *n >= 0)
            .ok_or_else(|| invalid("缺少 expected_revision"))?;
        let data = body
            .get("data")
            .ok_or_else(|| invalid("缺少 data"))?
            .to_string();
        if data.len() > MAX_DATA {
            return Err(Response::error(
                413,
                "PAYLOAD_TOO_LARGE",
                "单个文档不能超过 256 KiB",
            ));
        }
        if expected != 0 && key != self.roster {
            return Err(forbidden("只许追加：除了名册，写过的文档不能改"));
        }
        let mut store = lock(&self.store);
        let current = store.get(key).map_err(broken)?;
        if current.as_ref().map_or(0, |d| d.revision) != expected {
            return Err(conflict(current.as_ref()));
        }
        let created = current.is_none();
        let doc = store.write(key, data).map_err(broken)?;
        Ok(Response {
            status: if created { 201 } else { 200 },
            body: with_data(&doc).into_bytes(),
        })
    }

    fn delete(&self, key: &str, head: &Head<'_>) -> Handled {
        let expected: i64 = head
            .param("expected_revision")
            .and_then(|r| r.parse().ok())
            .ok_or_else(|| invalid("缺少 expected_revision"))?;
        if !self.removable.iter().any(|p| key.starts_with(p)) {
            return Err(forbidden(
                "只许追加：除了密钥库的旧版本和随任务带过去的代码，写过的文档不能删",
            ));
        }
        let mut store = lock(&self.store);
        let current = store.get(key).map_err(broken)?.ok_or_else(missing)?;
        if current.revision != expected {
            return Err(conflict(Some(&current)));
        }
        store.remove(key).map_err(broken)?;
        Ok(Response {
            status: 204,
            body: Vec::new(),
        })
    }
}

/// 文档的元数据，字段与 `apps/relay/src/documents.ts` 的 `metaOf` 相同。
fn meta(d: &Doc) -> Value {
    json!({
        "key": d.key,
        "schema_version": 1,
        "revision": d.revision,
        "updated_at": d.at,
        "updated_by_device": null,
        "size_bytes": d.size,
    })
}

/// 元数据加上原文；`data` 直接拼接，不来回解析。
fn with_data(d: &Doc) -> String {
    let meta = meta(d).to_string();
    format!("{},\"data\":{}}}", &meta[..meta.len() - 1], d.data)
}

fn conflict(current: Option<&Doc>) -> Response {
    let error = json!({ "code": "REVISION_CONFLICT", "message": "文档已被其它设备修改" });
    let current = current.map_or("null".to_owned(), with_data);
    Response {
        status: 409,
        body: format!("{{\"error\":{error},\"current\":{current}}}").into_bytes(),
    }
}
