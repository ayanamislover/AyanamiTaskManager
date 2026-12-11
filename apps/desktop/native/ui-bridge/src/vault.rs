//! 密钥库的界面路由（规格 §8.3 用户路由；WI-02）。只经 ui-bridge 的 User；Agent HTTP 上同一批路径是拒绝桩
//! （`atm_http::rest`、`atm_http::vault_routes`）。
//!
//! - 值只出现在请求里（`POST /items`、`PATCH /items/:id`），响应不回值；错误只有常量说明与允许字段（§6.14）：
//!   这里的参数错误不回显输入。
//! - **值的写法**：`valueBase64`（RFC 4648 §5 base64url，不带补位）。只有这一种：base64url 里没有需要 JSON 转义的
//!   字符，解析时直接借用请求体，不经 serde_json 的临时缓冲；客户端把文本值先按 UTF-8 编成它。
//! - **明文的生命周期**（评审 r1 P1-02）：这两条路由不经通用的 [`Input`] 正文（那会把整份正文复制进普通的
//!   `serde_json::Map`），而是用 [`WriteBody`] 借用请求体解析，值直接解码进会清零的 [`SecretBytes`]，备注复制进
//!   [`SecretText`]；请求体本身由宿主持有并在请求结束时清零（`host/src/ui_api.rs`）。框架内部的残留：备注带转义时
//!   serde_json 先解到解析器内部的临时缓冲再复制出来（随后由 `WriteBody` 的析构抹掉那份复制），临时缓冲在解析
//!   返回前释放、不清零，外面拿不到；正文 JSON 不合格而解析中途失败时，已经解出来的带转义的字符串同样不受控。
//! - **大小**（评审 r1 P1-06）：这两条路由的请求体上限是 [`WRITE_BODY_MAX`]，按 `FILE_MAX` 的明文经 base64url
//!   编码、再加上名字与（最坏全部转义的）备注算出；解码后仍按明文字节检查 `ENV_MAX` / `FILE_MAX`。

use crate::input::Input;
use crate::{Reply, Ui, domain_reply, error_reply};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::Principal;
use atm_service::vault::items::{ItemPatch, NewItem, Written};
use atm_service::vault::restore::RestoreWhen;
use atm_vault::local::Kind;
use atm_vault::plain::b64url_decode_secret;
use atm_vault::secret::{SecretBytes, SecretText};
use serde::Deserialize;
use serde_json::{Value, json};
use std::borrow::Cow;
use zeroize::Zeroize;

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
pub const WRITE_BODY_MAX: usize = b64url_len(atm_vault::limits::FILE_MAX)
    + atm_vault::limits::NAME_MAX
    + atm_vault::limits::NOTE_MAX * 6
    + 1024;

const fn b64url_len(n: usize) -> usize {
    n / 3 * 4
        + match n % 3 {
            0 => 0,
            1 => 2,
            _ => 3,
        }
}

/// 带值的两条写入路由（#118 新建、#119 修改）：正文不经通用解析。
pub(crate) fn takes_secret_body(n: u16) -> bool {
    matches!(n, 118 | 119)
}

/// 写入路由的正文。字符串字段借用请求体（没有转义时）；有转义时 serde 给出的那份复制在析构时抹掉。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteBody<'a> {
    #[serde(borrow, default)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    kind: Option<Cow<'a, str>>,
    #[serde(rename = "valueBase64", borrow, default)]
    value_base64: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    note: Option<Cow<'a, str>>,
    #[serde(default)]
    sync: Option<bool>,
    #[serde(default)]
    version: Option<i64>,
}

impl Drop for WriteBody<'_> {
    fn drop(&mut self) {
        for field in [&mut self.value_base64, &mut self.note] {
            if let Some(Cow::Owned(text)) = field {
                text.zeroize();
            }
        }
    }
}

fn parse_body(body: Option<&[u8]>) -> Result<WriteBody<'_>, Reply> {
    serde_json::from_slice(body.unwrap_or_default()).map_err(|_| invalid("body"))
}

fn kind(b: &WriteBody<'_>) -> Result<Kind, Reply> {
    b.kind
        .as_deref()
        .and_then(Kind::parse)
        .ok_or_else(|| invalid("kind"))
}

/// `valueBase64` 解码进会清零的缓冲区；没给时是 `None`。
fn value(b: &WriteBody<'_>) -> Result<Option<SecretBytes>, Reply> {
    b.value_base64
        .as_deref()
        .map(|text| b64url_decode_secret(text).ok_or_else(|| invalid("valueBase64")))
        .transpose()
}

fn note(b: &WriteBody<'_>) -> Option<SecretText> {
    b.note.as_deref().map(SecretText::copy_from)
}

/// #118、#119：请求体由调用方持有（宿主在请求结束时清零），这里只借用。
pub(crate) fn write(ui: &Ui, p: &Principal, n: u16, i: &Input, body: Option<&[u8]>) -> Reply {
    let s = &ui.svc;
    let out = (|| -> Out {
        let b = parse_body(body)?;
        match n {
            118 => {
                let item = NewItem {
                    name: b.name.as_deref().ok_or_else(|| invalid("name"))?.to_owned(),
                    kind: kind(&b)?,
                    value: value(&b)?.ok_or_else(|| invalid("valueBase64"))?,
                    note: note(&b).unwrap_or_default(),
                    sync: b.sync.unwrap_or(false),
                };
                svc(s.vault_create_item(p, item)).map(|w| Reply::created(written(w)))
            }
            119 => {
                let patch = ItemPatch {
                    version: b.version.ok_or_else(|| invalid("version"))?,
                    name: b.name.as_deref().map(str::to_owned),
                    value: value(&b)?,
                    note: note(&b),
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

fn need_version(i: &Input) -> Result<i64, Reply> {
    i.i64("version").ok_or_else(|| invalid("version"))
}

/// 路由编号见 `atm_http::rest::ROUTES` 的 #116～#125（#118、#119 带值，走 [`write`]，不经通用正文）。
pub(crate) fn route(ui: &Ui, p: &Principal, n: u16, i: &Input) -> Out {
    let s = &ui.svc;
    match n {
        116 => svc(s.vault_status(p)).map(Reply::ok),
        117 => svc(s.vault_list_items(p)).map(|v| Reply::ok(Value::Array(v))),
        120 => {
            let version = i.q_i64("version")?.ok_or_else(|| invalid("version"))?;
            svc(s.vault_delete_item(p, i.param("id"), version)).map(|()| Reply::ok(json!({})))
        }
        121 => svc(s.vault_item_history(p, i.param("id"))).map(|v| Reply::ok(Value::Array(v))),
        122 => {
            // 阶段 A 只有「已删除的条目」这一种历史视图（§8.3 `GET /history?deleted=1`）。
            if !matches!(i.q("deleted"), Some("1" | "true")) {
                return Err(invalid("deleted"));
            }
            svc(s.vault_deleted_items(p)).map(|v| Reply::ok(Value::Array(v)))
        }
        123 => {
            let when = match (i.get("version"), i.get("absent")) {
                (Some(_), None) => RestoreWhen::Version(need_version(i)?),
                (None, Some(Value::Bool(true))) => RestoreWhen::Absent,
                _ => return Err(invalid("version")),
            };
            svc(s.vault_restore_history(p, i.param("id"), i.param("hid"), when))
                .map(|w| Reply::ok(written(w)))
        }
        124 => svc(s.vault_audit(p, i.q("cursor"))).map(Reply::ok),
        125 => svc(s.vault_rotate_lk(p)).map(|v| Reply::ok(json!({ "lkVer": v }))),
        _ => Err(unwired()),
    }
}
