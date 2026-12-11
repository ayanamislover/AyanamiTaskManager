//! 历史恢复（规格 §8.3 `POST /items/:id/history/:hid/restore` 与「历史恢复的结果」表）。
//!
//! 恢复是一次新的本机写入（§6.1）：前置条件是 `{version}`（当前有行，版本相同）或 `{absent: true}`（当前没有行，
//! 事务里仍然没有）；不满足 → `VERSION_CONFLICT`。结果由 E10 决定，阶段 A 只有两行：
//! - 当前有行：照 §5.1「改」，同一 ID 换值（值与备注取那条历史；名字不变），旧值进历史 `OVERWRITTEN`；
//! - 当前没有行（E10 为 `None`）：同一 ID 新建 `LOCAL`（名字、类型、值与备注取那条历史）。
//!
//! E10 给出 `NewLocalId`（第 II 部分：墓碑在、同步没开）时改用新 ID 新建，原 ID 不动。

use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::Principal;
use atm_vault::limits::ITEMS_LOCAL_MAX;
use atm_vault::local::{Kind, Sealed, open_item, seal_item};
use rusqlite::{OptionalExtension, Transaction, params};

use super::allowed::{self, Allowed};
use super::audit::Action;
use super::hooks::{RestoreTarget, WriteChange, WriteKind};
use super::items::{
    Written, current, finish, name_taken, next_version, not_found, taken, to_history,
    version_conflict,
};
use super::keys::require_keys;
use super::{crypto_failed, lk_active, random_failed, store_failed};
use crate::project::write_error;
use crate::write::Service;

/// 历史恢复的前置条件（§8.3）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreWhen {
    /// 当前有行，`version` 必须相同。
    Version(i64),
    /// 当前没有行。
    Absent,
}

struct HistoryRow {
    name: String,
    kind: Kind,
    lk_ver: u32,
    sealed: Sealed,
}

fn history_row(
    tx: &Transaction<'_>,
    item_id: &str,
    history_id: &str,
) -> Result<Option<HistoryRow>, DomainError> {
    let row = tx
        .query_row(
            "SELECT name, kind, lk_ver, nonce, cipher FROM vault_item_history WHERE id = ?1 AND item_id = ?2",
            params![history_id, item_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u32>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                ))
            },
        )
        .optional()
        .map_err(store_failed)?;
    row.map(|(name, kind, lk_ver, nonce, cipher)| {
        Ok(HistoryRow {
            name,
            kind: Kind::parse(&kind).ok_or_else(crypto_failed)?,
            lk_ver,
            sealed: Sealed { nonce, cipher },
        })
    })
    .transpose()
}

impl Service {
    /// `POST /api/v1/vault/items/:id/history/:hid/restore`。返回写入后的 `{id, version}`（阶段 A 的 `id` 就是 `:id`）。
    pub fn vault_restore_history(
        &self,
        principal: &Principal,
        item_id: &str,
        history_id: &str,
        when: RestoreWhen,
    ) -> Result<Written, DomainError> {
        capability::require(principal, Capability::VaultWrite)?;
        let result = (move || {
            let vault = self.vault()?.clone();
            let _serial = vault.serialize();
            let v = vault.clone();
            let keys = vault.snapshot()?;
            let hooks = vault.hooks();
            let who = super::audit::principal_kind(principal);
            let now = self.vault_now();
            let item_id = item_id.to_owned();
            let history_id = history_id.to_owned();
            self.store()
            .write(move |tx| {
                require_keys(tx, &v, &keys)?;
                let h = history_row(tx, &item_id, &history_id)?.ok_or_else(not_found)?;
                let lk_ver = lk_active(tx)?.ok_or_else(crypto_failed)?;
                let lk = keys.get(lk_ver)?;
                let plain = open_item(keys.get(h.lk_ver)?, &item_id, h.lk_ver, h.kind, &h.sealed)
                    .map_err(|_| crypto_failed())?;
                let value = plain.value.expose_secret();
                let binary = h.kind == Kind::File && std::str::from_utf8(value).is_err();
                let now_cur = current(tx, &item_id)?;
                let version = match (when, now_cur) {
                    (RestoreWhen::Version(expected), Some(cur)) if cur.version == expected => {
                        to_history(tx, &item_id, &cur, "OVERWRITTEN", &now)?;
                        let sealed = seal_item(lk, &item_id, lk_ver, cur.kind, value, plain.note.expose_secret())
                            .map_err(|_| random_failed())?;
                        let version = next_version(tx, &now)?;
                        tx.execute(
                            "UPDATE vault_items SET size = ?1, binary = ?2, lk_ver = ?3, nonce = ?4, cipher = ?5,
                                                    version = ?6, updated_at = ?7
                             WHERE id = ?8",
                            params![
                                value.len() as i64,
                                i64::from(binary),
                                lk_ver,
                                sealed.nonce,
                                sealed.cipher,
                                version,
                                now,
                                item_id
                            ],
                        )
                        .map_err(store_failed)?;
                        let change = WriteChange { item_id: item_id.clone(), kind: WriteKind::Update };
                        finish(tx, hooks.as_ref(), change, Action::ItemUpdate, who, &now)?;
                        Written { id: item_id, version }
                    }
                    (RestoreWhen::Absent, None) => {
                        let id = match hooks.sync_restore_target(tx, &item_id)? {
                            None => item_id,
                            Some(RestoreTarget::NewLocalId) => {
                                atm_store::events::ulid(tx).map_err(store_failed)?
                            }
                        };
                        let count: i64 = tx
                            .query_row("SELECT count(*) FROM vault_items", [], |r| r.get(0))
                            .map_err(store_failed)?;
                        if count as usize >= ITEMS_LOCAL_MAX {
                            return Err(allowed::error(
                                ErrorCode::VAULT_ITEMS_FULL,
                                "密钥库的条目数已到上限",
                                None,
                                vec![("limit", Allowed::count(ITEMS_LOCAL_MAX as i64))],
                            ));
                        }
                        if name_taken(tx, &h.name, None)? {
                            return Err(taken(&h.name));
                        }
                        let sealed = seal_item(lk, &id, lk_ver, h.kind, value, plain.note.expose_secret())
                            .map_err(|_| random_failed())?;
                        let version = next_version(tx, &now)?;
                        tx.execute(
                            "INSERT INTO vault_items (id, name, kind, size, binary, mode, vrev, lk_ver, nonce, cipher, version,
                                                      created_at, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, 'LOCAL', NULL, ?6, ?7, ?8, ?9, ?10, ?10)",
                            params![
                                id,
                                h.name,
                                h.kind.as_str(),
                                value.len() as i64,
                                i64::from(binary),
                                lk_ver,
                                sealed.nonce,
                                sealed.cipher,
                                version,
                                now
                            ],
                        )
                        .map_err(store_failed)?;
                        let change = WriteChange { item_id: id.clone(), kind: WriteKind::Create };
                        finish(tx, hooks.as_ref(), change, Action::ItemCreate, who, &now)?;
                        Written { id, version }
                    }
                    _ => return Err(version_conflict()),
                };
                Ok(version)
            })
            .map_err(write_error)
        })();
        self.vault_refusal_audit(
            principal,
            match when {
                RestoreWhen::Version(_) => Action::ItemUpdate,
                RestoreWhen::Absent => Action::ItemCreate,
            },
            Some(item_id),
            result,
        )
    }
}
