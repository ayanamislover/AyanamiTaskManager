//! 密钥库的界面路由（规格 §8.3 用户路由；WI-02）。只经 ui-bridge 的 User；Agent HTTP 上同一批路径是拒绝桩
//! （`atm_http::rest`、`atm_http::vault_routes`）。
//!
//! - 值只出现在写入的请求里（`POST /items`、`PATCH /items/:id`）与「显示」的响应里（#135，规格 §6.12），其余响应
//!   不回值；「复制」（#136）交给宿主的剪贴板，响应里没有值。错误只有常量说明与允许字段（§6.14）：
//!   这里的参数错误不回显输入。
//! - **值的写法**：`valueBase64`（RFC 4648 §5 base64url，不带补位）。只有这一种；客户端把文本值先按 UTF-8 编成它。
//! - **明文的生命周期**（评审 r1 P1-02、r2 P1-03）：这两条路由不经通用的 [`Input`] 正文（那会把整份正文复制进
//!   普通的 `serde_json::Map`），也不经 serde：[`WriteBody`] 用会清零的 [`atm_vault::json`] 解析请求体，字符串不经
//!   解析器的临时缓冲，任何一步失败（语法、字段、服务拒绝）时已经解出的字符串都在释放前抹掉；值直接解码进会清零的
//!   [`SecretBytes`]，备注移交给 [`SecretText`]。请求体本身由宿主持有并在请求结束时清零（`host/src/ui_api.rs`）。
//! - **大小**（评审 r1 P1-06）：这两条路由的请求体上限是 [`WRITE_BODY_MAX`]，按 `FILE_MAX` 的明文经 base64url
//!   编码、再加上名字与（最坏全部转义的）备注算出；解码后仍按明文字节检查 `ENV_MAX` / `FILE_MAX`。

use crate::input::Input;
use crate::{Reply, Ui, domain_reply, error_reply};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::Principal;
use atm_service::vault::access::Scope;
use atm_service::vault::items::{ItemPatch, NewItem, Written};
use atm_service::vault::restore::RestoreWhen;
use atm_vault::json::Doc;
use atm_vault::local::Kind;
use atm_vault::plain::b64url_decode_secret;
use atm_vault::secret::{SecretBytes, SecretText};
use serde_json::{Value, json};

type Out = Result<Reply, Reply>;

/// 参数错误：说明是常量，只带字段名（不回显输入）。
fn invalid(field: &'static str) -> Reply {
    error_reply(
        400,
        ErrorCode::INVALID_ARGUMENT.as_str(),
        "密钥库请求的参数不合格",
        false,
        Some(json!({ "field": field })),
    )
}

fn svc<T>(r: Result<T, DomainError>) -> Result<T, Reply> {
    r.map_err(domain_reply)
}

fn written(w: Written) -> Value {
    json!({ "id": w.id, "version": w.version })
}

/// 写入路由的请求体上限：`FILE_MAX` 的 base64url 长度，加上名字（`NAME_MAX` 个 ASCII 字符）、最坏全部写成
/// `\u00XX` 的备注（`NOTE_MAX` × 6）与键名、引号、版本号这些固定开销。
pub const WRITE_BODY_MAX: usize = atm_vault::limits::b64url_len(atm_vault::limits::FILE_MAX)
    + atm_vault::limits::NAME_MAX
    + atm_vault::limits::NOTE_MAX * 6
    + 1024;

/// 写入正文的解析预算（评审 r3 P2-02）：一层对象、至多七个字段。单个字符串不另设更紧的上限：值超过
/// `FILE_MAX` 时要由服务按明文字节报 `VAULT_ITEM_TOO_LARGE`（契约），而不是在解析时报正文不合格。
const WRITE_JSON: atm_vault::json::Limits = atm_vault::json::Limits {
    input: WRITE_BODY_MAX,
    depth: 2,
    string: WRITE_BODY_MAX,
    number: 32,
    nodes: 16,
};

/// 带值的两条写入路由（#125 新建、#126 修改）：正文不经通用解析。
pub(crate) fn takes_secret_body(n: u16) -> bool {
    matches!(n, 125 | 126)
}

/// 写入路由正文里认得的字段（其余一律拒绝，同原来的 `deny_unknown_fields`）。
const WRITE_FIELDS: [&str; 7] = [
    "name",
    "kind",
    "valueBase64",
    "note",
    "sync",
    "version",
    "group",
];

/// 写入路由的正文（评审 r2 P1-03）：用会清零的 [`atm_vault::json::parse_strict`] 解析请求体，不经 serde。
/// 字符串不经 serde_json 的临时缓冲；解析到一半失败、字段检查不通过、服务拒绝时，已经解出的字符串（值的 base64
/// 文本、备注）都随 [`Doc`] 在释放前抹掉。备注直接移交给 [`SecretText`]（不复制），值从 base64url 直接解码进
/// [`SecretBytes`]。
struct WriteBody(Doc);

fn parse_body(body: Option<&[u8]>) -> Result<WriteBody, Reply> {
    let doc = atm_vault::json::parse_strict(body.unwrap_or_default(), &WRITE_JSON)
        .map_err(|_| invalid("body"))?;
    match &*doc {
        Value::Object(map) if map.keys().all(|k| WRITE_FIELDS.contains(&k.as_str())) => {
            Ok(WriteBody(doc))
        }
        _ => Err(invalid("body")),
    }
}

impl WriteBody {
    /// 没给或为 `null` 时是 `None`；类型不对是正文不合格（同原来的反序列化）。
    fn field(&self, key: &str) -> Option<&Value> {
        self.0.get(key).filter(|v| !v.is_null())
    }

    fn str(&self, key: &str) -> Result<Option<&str>, Reply> {
        match self.field(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(invalid("body")),
        }
    }

    fn bool(&self, key: &str) -> Result<Option<bool>, Reply> {
        match self.field(key) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(invalid("body")),
        }
    }

    fn i64(&self, key: &str) -> Result<Option<i64>, Reply> {
        match self.field(key) {
            None => Ok(None),
            Some(v) => v.as_i64().map(Some).ok_or_else(|| invalid("body")),
        }
    }

    fn kind(&self) -> Result<Kind, Reply> {
        self.str("kind")?
            .and_then(Kind::parse)
            .ok_or_else(|| invalid("kind"))
    }

    /// `valueBase64` 解码进会清零的缓冲区；没给时是 `None`。
    fn value(&self) -> Result<Option<SecretBytes>, Reply> {
        self.str("valueBase64")?
            .map(|text| b64url_decode_secret(text).ok_or_else(|| invalid("valueBase64")))
            .transpose()
    }

    /// 备注整份移交给 [`SecretText`]（不复制）。
    fn note(&mut self) -> Result<Option<SecretText>, Reply> {
        self.str("note")?;
        Ok(match self.0.get_mut("note") {
            Some(Value::String(text)) => Some(SecretText::new(std::mem::take(text))),
            _ => None,
        })
    }

    fn validate(&self) -> Result<(), Reply> {
        self.str("name")?;
        self.str("kind")?;
        self.str("valueBase64")?;
        self.str("note")?;
        self.bool("sync")?;
        self.str("group")?;
        self.i64("version")?;
        Ok(())
    }
}

/// #125、#126：请求体由调用方持有（宿主在请求结束时清零），这里只借用。
pub(crate) fn write(ui: &Ui, p: &Principal, n: u16, i: &Input, body: Option<&[u8]>) -> Reply {
    let s = &ui.svc;
    let out = (|| -> Out {
        let mut b = parse_body(body)?;
        b.validate()?;
        match n {
            125 => {
                let item = NewItem {
                    name: b.str("name")?.ok_or_else(|| invalid("name"))?.to_owned(),
                    kind: b.kind()?,
                    value: b.value()?.ok_or_else(|| invalid("valueBase64"))?,
                    note: b.note()?.unwrap_or_default(),
                    sync: b.bool("sync")?.unwrap_or(false),
                    group: b.str("group")?.unwrap_or_default().to_owned(),
                };
                svc(s.vault_create_item(p, item)).map(|w| Reply::created(written(w)))
            }
            126 => {
                let patch = ItemPatch {
                    version: b.i64("version")?.ok_or_else(|| invalid("version"))?,
                    name: b.str("name")?.map(str::to_owned),
                    value: b.value()?,
                    note: b.note()?,
                    group: b.str("group")?.map(str::to_owned),
                };
                svc(s.vault_update_item(p, i.param("id"), patch))
                    .map(|w| Reply::ok(json!({ "version": w.version })))
            }
            _ => Err(unwired()),
        }
    })();
    match out {
        Ok(r) | Err(r) => r,
    }
}

fn unwired() -> Reply {
    error_reply(
        500,
        ErrorCode::INTERNAL_ERROR.as_str(),
        "密钥库的界面路由没有接到服务上",
        true,
        None,
    )
}

/// 正文里的一列字符串（没写是空的），不多于密钥库装得下的条目数。
fn strings(i: &Input, field: &'static str) -> Result<Vec<String>, Reply> {
    let list: Option<Vec<String>> = match i.get(field) {
        None => Some(Vec::new()),
        Some(Value::Array(list)) => list.iter().map(|v| v.as_str().map(str::to_owned)).collect(),
        Some(_) => None,
    };
    list.filter(|list| list.len() <= atm_vault::limits::ITEMS_LOCAL_MAX)
        .ok_or_else(|| invalid(field))
}

/// 正文里的 `itemIds`：至少一个。
fn item_ids(i: &Input) -> Result<Vec<String>, Reply> {
    let ids = strings(i, "itemIds")?;
    if ids.is_empty() {
        return Err(invalid("itemIds"));
    }
    Ok(ids)
}

fn need_version(i: &Input) -> Result<i64, Reply> {
    i.i64("version").ok_or_else(|| invalid("version"))
}

/// 路由编号见 `atm_http::rest::ROUTES` 的 #123～#132、#135～#138、#142（#125、#126 带值，走 [`write`]，不经通用正文）。
pub(crate) fn route(ui: &Ui, p: &Principal, n: u16, i: &Input) -> Out {
    let s = &ui.svc;
    match n {
        123 => svc(s.vault_status(p)).map(Reply::ok),
        124 => svc(s.vault_list_items(p)).map(|v| Reply::ok(Value::Array(v))),
        127 => {
            let version = i.q_i64("version")?.ok_or_else(|| invalid("version"))?;
            svc(s.vault_delete_item(p, i.param("id"), version)).map(|()| Reply::ok(json!({})))
        }
        128 => svc(s.vault_item_history(p, i.param("id"))).map(|v| Reply::ok(Value::Array(v))),
        129 => {
            // 阶段 A 只有「已删除的条目」这一种历史视图（§8.3 `GET /history?deleted=1`）。
            if !matches!(i.q("deleted"), Some("1" | "true")) {
                return Err(invalid("deleted"));
            }
            svc(s.vault_deleted_items(p)).map(|v| Reply::ok(Value::Array(v)))
        }
        130 => {
            let when = match (i.get("version"), i.get("absent")) {
                (Some(_), None) => RestoreWhen::Version(need_version(i)?),
                (None, Some(Value::Bool(true))) => RestoreWhen::Absent,
                _ => return Err(invalid("version")),
            };
            svc(s.vault_restore_history(p, i.param("id"), i.param("hid"), when))
                .map(|w| Reply::ok(written(w)))
        }
        131 => svc(s.vault_audit(p, i.q("cursor"))).map(Reply::ok),
        132 => svc(s.vault_rotate_lk(p)).map(|v| Reply::ok(json!({ "lkVer": v }))),
        135 => svc(s.vault_reveal_item(p, i.param("id"))).map(Reply::ok),
        136 => match &ui.clipboard {
            Some(clipboard) => {
                svc(s.vault_copy_item(p, i.param("id"), clipboard.as_ref())).map(Reply::ok)
            }
            None => Err(domain_reply(DomainError::new(
                ErrorCode::VAULT_CLIPBOARD_UNAVAILABLE,
                "这个 ATM 宿主没有接上剪贴板",
            ))),
        },
        137 => svc(s.vault_project_access(p)).map(Reply::ok),
        138 => {
            let Some(Value::Bool(allow)) = i.get("allow") else {
                return Err(invalid("allow"));
            };
            // `scope` 只在授权时给：`ALL`，或 `SELECTED` 加 `itemIds`、`groups`（合起来至少一个）；不给时沿用
            // 上次的范围。
            let (items, groups) = (strings(i, "itemIds")?, strings(i, "groups")?);
            let listed = i.get("itemIds").is_some() || i.get("groups").is_some();
            let scope = match (allow, i.get("scope")) {
                (false, None) if !listed => None,
                (true, None) if !listed => Some(Scope::Keep),
                (true, Some(Value::String(s))) if s == "ALL" && !listed => Some(Scope::All),
                (true, Some(Value::String(s)))
                    if s == "SELECTED" && !(items.is_empty() && groups.is_empty()) =>
                {
                    Some(Scope::Selected { items, groups })
                }
                _ => return Err(invalid("scope")),
            };
            svc(s.vault_set_project_access(p, i.param("code"), scope))
                .map(|()| Reply::ok(json!({})))
        }
        142 => {
            let Some(Value::String(group)) = i.get("group") else {
                return Err(invalid("group"));
            };
            // 整组（改名、解散）写 `from`，否则写明是哪些条目。
            let moved = match (i.get("from"), i.get("itemIds")) {
                (Some(Value::String(from)), None) => svc(s.vault_rename_group(p, from, group)),
                (None, _) => svc(s.vault_group_items(p, item_ids(i)?, group)),
                _ => return Err(invalid("from")),
            };
            moved.map(|moved| Reply::ok(json!({ "moved": moved })))
        }
        _ => Err(unwired()),
    }
}
