//! 给用户看（ADR-020 §3.6，规格 §6.12）：显示与复制。
//!
//! 先记录后使用：一个写事务插使用记录、更新 `last_used_at` 并读出密文，提交之后才在事务外解密；记录写不进去就是
//! `VAULT_AUDIT_UNAVAILABLE`，不解密。明文只在「显示」的应答里，或者交给宿主的剪贴板。

use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::Principal;
use atm_vault::clipboard::{SecretClipboard, copyable};
use atm_vault::codec::to_base64url;
use atm_vault::limits::{CLIPBOARD_CLEAR_S, REVEAL_SECONDS};
use atm_vault::local::open_item;
use atm_vault::secret::SecretBytes;
use rusqlite::params;
use serde_json::{Value, json};

use super::allowed::{self, Allowed};
use super::audit::{self, Action, Entry, Outcome};
use super::items::{Current, current, not_found};
use super::keys::require_keys;
use super::{Keys, crypto_failed, store_failed};
use crate::project::write_error;
use crate::write::Service;

fn unavailable(code: ErrorCode, message: &'static str) -> DomainError {
    allowed::error(code, message, None, Vec::new())
}

/// 使用记录的事务没成：库的问题都归到「记录写不进去」（§6.12）；条目不存在、密钥库不可用原样。
pub(super) fn not_recorded(e: DomainError) -> DomainError {
    if matches!(
        e.code,
        ErrorCode::INTERNAL_ERROR | ErrorCode::STORE_BUSY | ErrorCode::SERVICE_UNAVAILABLE
    ) {
        return unavailable(
            ErrorCode::VAULT_AUDIT_UNAVAILABLE,
            "使用记录写不进去，没有取出这个值",
        );
    }
    e
}

/// 事务外解密一个条目的值。
pub(super) fn open_value(
    keys: &Keys,
    id: &str,
    item: &Current,
) -> Result<SecretBytes, DomainError> {
    open_item(
        keys.get(item.lk_ver)?,
        id,
        item.lk_ver,
        item.kind,
        &item.sealed,
    )
    .map(|plain| plain.value)
    .map_err(|_| crypto_failed())
}

/// 值的文本；不是 UTF-8 时 `None`。
pub(super) fn text_of(value: &SecretBytes) -> Option<String> {
    std::str::from_utf8(value.expose_secret())
        .ok()
        .map(str::to_owned)
}

impl Service {
    /// `POST /items/:id/reveal`：`{value | valueBase64, revealSeconds}`。文本给 `value`，不是 UTF-8 的给
    /// `valueBase64`（base64url，不带补位）。
    pub fn vault_reveal_item(&self, principal: &Principal, id: &str) -> Result<Value, DomainError> {
        self.vault_use_item(principal, id, Action::ItemReveal, |value| {
            let bytes = value.expose_secret();
            Ok(match std::str::from_utf8(bytes) {
                Ok(text) => json!({ "value": text, "revealSeconds": REVEAL_SECONDS }),
                Err(_) => {
                    json!({ "valueBase64": to_base64url(bytes), "revealSeconds": REVEAL_SECONDS })
                }
            })
        })
    }

    /// `POST /items/:id/copy`：放进 `clipboard`，回 `{clearAfterSeconds}`。只限文本。
    pub fn vault_copy_item(
        &self,
        principal: &Principal,
        id: &str,
        clipboard: &dyn SecretClipboard,
    ) -> Result<Value, DomainError> {
        self.vault_use_item(principal, id, Action::ItemCopy, |value| {
            if !copyable(&value) {
                return Err(allowed::error(
                    ErrorCode::INVALID_ARGUMENT,
                    "这个条目不是文本，不能复制",
                    Some("NOT_TEXT"),
                    vec![("field", Allowed::word("value"))],
                ));
            }
            if !clipboard.put(&value) {
                return Err(unavailable(
                    ErrorCode::VAULT_CLIPBOARD_UNAVAILABLE,
                    "剪贴板现在写不进去，可以改用「显示」",
                ));
            }
            Ok(json!({ "clearAfterSeconds": CLIPBOARD_CLEAR_S }))
        })
    }

    /// 先记录、再解密、再交给 `with`。没做成（解不开、放不上剪贴板）时把那条记录改成 `REFUSED:<错误码>`
    /// （评审 r1 R1-3）；改不动就留着「用过」，宁可多记。
    fn vault_use_item(
        &self,
        principal: &Principal,
        id: &str,
        action: Action,
        with: impl FnOnce(SecretBytes) -> Result<Value, DomainError>,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::VaultReveal)?;
        let recorded = self.vault_record_use(principal, id, action);
        let (record, item, keys) =
            self.vault_refusal_audit(principal, action, Some(id), recorded)?;
        let used = open_value(&keys, id, &item).and_then(with);
        if let Err(e) = &used {
            self.vault_settle_use(record, e.code);
        }
        used
    }

    /// 没做成的使用：把先记的那一条改成 `REFUSED:<错误码>`。
    pub(super) fn vault_settle_use(&self, record: String, code: ErrorCode) {
        let outcome = Outcome::Refused(code);
        let _ = self
            .store()
            .write(move |tx| audit::settle(tx, &record, outcome));
    }

    fn vault_record_use(
        &self,
        principal: &Principal,
        id: &str,
        action: Action,
    ) -> Result<(String, Current, Keys), DomainError> {
        let vault = self.vault()?.clone();
        let keys = vault.snapshot()?;
        let who = audit::principal_kind(principal);
        let now = self.vault_now();
        let item_id = id.to_owned();
        self.store()
            .write(move |tx| {
                require_keys(tx, &vault, &keys)?;
                let item = current(tx, &item_id)?.ok_or_else(not_found)?;
                tx.execute(
                    "UPDATE vault_items SET last_used_at = ?2 WHERE id = ?1",
                    params![item_id, now],
                )
                .map_err(store_failed)?;
                let record = audit::write_returning_id(
                    tx,
                    who,
                    &now,
                    &Entry {
                        action,
                        item_ids: std::slice::from_ref(&item_id),
                        outcome: Outcome::Ok,
                    },
                )
                .map_err(store_failed)?;
                Ok((record, item, keys))
            })
            .map_err(write_error)
            .map_err(not_recorded)
    }
}
