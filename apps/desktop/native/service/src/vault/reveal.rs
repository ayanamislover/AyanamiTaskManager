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
use super::items::{current, not_found};
use super::keys::require_keys;
use super::{crypto_failed, store_failed};
use crate::project::write_error;
use crate::write::Service;

fn unavailable(code: ErrorCode, message: &'static str) -> DomainError {
    allowed::error(code, message, None, Vec::new())
}

/// 使用记录的事务没成：库的问题都归到「记录写不进去」（§6.12）；条目不存在、密钥库不可用原样。
fn not_recorded(e: DomainError) -> DomainError {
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

impl Service {
    /// `POST /items/:id/reveal`：`{value | valueBase64, revealSeconds}`。文本给 `value`，不是 UTF-8 的给
    /// `valueBase64`（base64url，不带补位）。
    pub fn vault_reveal_item(&self, principal: &Principal, id: &str) -> Result<Value, DomainError> {
        let value = self.vault_use_item(principal, id, Action::ItemReveal)?;
        let bytes = value.expose_secret();
        Ok(match std::str::from_utf8(bytes) {
            Ok(text) => json!({ "value": text, "revealSeconds": REVEAL_SECONDS }),
            Err(_) => {
                json!({ "valueBase64": to_base64url(bytes), "revealSeconds": REVEAL_SECONDS })
            }
        })
    }

    /// `POST /items/:id/copy`：放进 `clipboard`，回 `{clearAfterSeconds}`。只限文本。
    pub fn vault_copy_item(
        &self,
        principal: &Principal,
        id: &str,
        clipboard: &dyn SecretClipboard,
    ) -> Result<Value, DomainError> {
        let value = self.vault_use_item(principal, id, Action::ItemCopy)?;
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
    }

    fn vault_use_item(
        &self,
        principal: &Principal,
        id: &str,
        action: Action,
    ) -> Result<SecretBytes, DomainError> {
        capability::require(principal, Capability::VaultReveal)?;
        let result = (|| {
            let vault = self.vault()?.clone();
            let v = vault.clone();
            let keys = vault.snapshot()?;
            let who = audit::principal_kind(principal);
            let now = self.vault_now();
            let item_id = id.to_owned();
            let (item, keys) = self
                .store()
                .write(move |tx| {
                    require_keys(tx, &v, &keys)?;
                    let item = current(tx, &item_id)?.ok_or_else(not_found)?;
                    tx.execute(
                        "UPDATE vault_items SET last_used_at = ?2 WHERE id = ?1",
                        params![item_id, now],
                    )
                    .map_err(store_failed)?;
                    audit::write(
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
                    Ok((item, keys))
                })
                .map_err(write_error)
                .map_err(not_recorded)?;
            open_item(
                keys.get(item.lk_ver)?,
                id,
                item.lk_ver,
                item.kind,
                &item.sealed,
            )
            .map(|plain| plain.value)
            .map_err(|_| crypto_failed())
        })();
        self.vault_refusal_audit(principal, action, Some(id), result)
    }
}
