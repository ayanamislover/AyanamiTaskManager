//! 密钥库的界面路由（规格 §8.3 用户路由；WI-02）。只经 ui-bridge 的 User；Agent HTTP 上同一批路径是拒绝桩
//! （`atm_http::rest`、`atm_http::vault_routes`）。
//!
//! - 值只出现在请求里（`POST /items`、`PATCH /items/:id`），响应不回值；错误只有常量说明与允许字段（§6.14）：
//!   这里的参数错误不回显输入。
//! - 值的写法：`value` 是 UTF-8 文本，或者 `valueBase64`（RFC 4648 §5 base64url，不带补位；`file` 的二进制值用它），
//!   两者给且只给一个。
//! - 已知的限制：ui-bridge 的请求体上限是 2 MiB（[`crate::MAX_BODY_BYTES`]），`FILE_MAX`（2 MiB）的值经 JSON
//!   传不完整；`.env` / 文件导入走宿主对话框（WI-06），不经这里。

use crate::input::Input;
use crate::{Reply, Ui, domain_reply, error_reply};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::Principal;
use atm_service::vault::items::{ItemPatch, NewItem, Written};
use atm_service::vault::restore::RestoreWhen;
use atm_vault::local::Kind;
use atm_vault::secret::SecretBytes;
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

fn kind(i: &Input) -> Result<Kind, Reply> {
    match i.get("kind").and_then(Value::as_str) {
        Some(k) => Kind::parse(k).ok_or_else(|| invalid("kind")),
        None => Err(invalid("kind")),
    }
}

/// `value` 或 `valueBase64`，给且只给一个；`required = false` 时两个都没给是 `None`。
fn value(i: &Input, required: bool) -> Result<Option<SecretBytes>, Reply> {
    match (i.get("value"), i.get("valueBase64")) {
        (Some(Value::String(text)), None) => Ok(Some(SecretBytes::new(text.as_bytes().to_vec()))),
        (None, Some(Value::String(b64))) => atm_vault::codec::from_base64url(b64)
            .map(|bytes| Some(SecretBytes::new(bytes)))
            .ok_or_else(|| invalid("valueBase64")),
        (None, None) if !required => Ok(None),
        _ => Err(invalid("value")),
    }
}

fn text(i: &Input, field: &'static str) -> Result<Option<String>, Reply> {
    match i.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(invalid(field)),
    }
}

fn need_version(i: &Input) -> Result<i64, Reply> {
    i.i64("version").ok_or_else(|| invalid("version"))
}

/// 路由编号见 `atm_http::rest::ROUTES` 的 #116～#125。
pub(crate) fn route(ui: &Ui, p: &Principal, n: u16, i: &Input) -> Out {
    let s = &ui.svc;
    match n {
        116 => svc(s.vault_status(p)).map(Reply::ok),
        117 => svc(s.vault_list_items(p)).map(|v| Reply::ok(Value::Array(v))),
        118 => {
            let item = NewItem {
                name: text(i, "name")?.ok_or_else(|| invalid("name"))?,
                kind: kind(i)?,
                value: value(i, true)?.ok_or_else(|| invalid("value"))?,
                note: text(i, "note")?.unwrap_or_default(),
                sync: match i.get("sync") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => return Err(invalid("sync")),
                },
            };
            svc(s.vault_create_item(p, item)).map(|w| Reply::created(written(w)))
        }
        119 => {
            let patch = ItemPatch {
                version: need_version(i)?,
                name: text(i, "name")?,
                value: value(i, false)?,
                note: text(i, "note")?,
            };
            svc(s.vault_update_item(p, i.param("id"), patch))
                .map(|w| Reply::ok(json!({ "version": w.version })))
        }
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
        _ => Err(error_reply(
            500,
            ErrorCode::INTERNAL_ERROR.as_str(),
            "密钥库的界面路由没有接到服务上",
            true,
            None,
        )),
    }
}
