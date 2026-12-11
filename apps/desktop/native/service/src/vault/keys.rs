//! LK 的初始化与轮换（规格 §3.2「与库的一致性」、§4.4「轮换 LK」）。
//!
//! 两步：新钥匙先落盘进 keyring（[`super::Vault::add_lk`]），再由一个库事务激活。第 2 步失败或崩溃时库仍引用旧
//! 钥匙，keyring 里多出一把没被引用的；同一个操作重试时生成新钥匙（版本号再加一），不沿用那一把。

use atm_domain::capability::{self, Capability};
use atm_domain::error::DomainError;
use atm_domain::principal::Principal;
use atm_vault::local::{Kind, Sealed, open_item, seal_item};
use rusqlite::{Transaction, params};

use super::audit::{self, Action, Entry, Outcome};
use super::{Keys, Vault, check_invariants, crypto_failed, lk_active, store_failed};
use crate::project::write_error;
use crate::write::Service;

/// 写事务要用的在用 LK：库里还没有 `vault_local`（这台电脑第一次写条目）时，激活 `init` 这一版。
pub(crate) fn active_or_init(
    tx: &Transaction<'_>,
    init: Option<u32>,
    now: &str,
) -> Result<u32, DomainError> {
    if let Some(v) = lk_active(tx)? {
        return Ok(v);
    }
    let v = init.ok_or_else(|| super::Unavailable::MissingLk.error())?;
    tx.execute(
        "INSERT INTO vault_local (singleton, lk_active, version_seq, updated_at) VALUES (1, ?1, 0, ?2)",
        params![v, now],
    )
    .map_err(store_failed)?;
    Ok(v)
}

/// 写事务之前（事务外）：库里还没有在用的 LK 时，先落盘一把新的（§3.2 第 1 步），返回它的版本号。
pub(crate) fn prepare_init(svc: &Service, vault: &Vault) -> Result<Option<u32>, DomainError> {
    let active = svc
        .store()
        .read(lk_active)
        .map_err(crate::project::dom_read_error)?;
    match active {
        Some(_) => Ok(None),
        None => vault.add_lk().map(Some),
    }
}

/// 读路径与写路径共用：库里引用的 LK 必须在 keyring 里（§3.2 启动检查的 `OFF` 一行），E3 的钥匙也是。
pub(crate) fn require_keys(
    tx: &Transaction<'_>,
    vault: &Vault,
    keys: &Keys,
) -> Result<(), DomainError> {
    if let Some(v) = lk_active(tx)? {
        keys.get(v)?;
    }
    vault.check_sync_keys(tx)
}

struct Row {
    table: &'static str,
    id: String,
    item_id: String,
    kind: Kind,
    lk_ver: u32,
    sealed: Sealed,
}

fn rows(
    tx: &Transaction<'_>,
    table: &'static str,
    item_col: &str,
) -> Result<Vec<Row>, DomainError> {
    let mut st = tx
        .prepare(&format!(
            "SELECT id, {item_col}, kind, lk_ver, nonce, cipher FROM {table} ORDER BY id"
        ))
        .map_err(store_failed)?;
    let out = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, u32>(3)?,
                r.get::<_, Vec<u8>>(4)?,
                r.get::<_, Vec<u8>>(5)?,
            ))
        })
        .map_err(store_failed)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(store_failed)?;
    out.into_iter()
        .map(|(id, item_id, kind, lk_ver, nonce, cipher)| {
            Ok(Row {
                table,
                id,
                item_id,
                kind: Kind::parse(&kind).ok_or_else(crypto_failed)?,
                lk_ver,
                sealed: Sealed { nonce, cipher },
            })
        })
        .collect()
}

impl Service {
    /// `POST /api/v1/vault/lk/rotate`（§8.3）：换一把新 LK，全部条目与历史用它重新加密，一个写事务完成（§4.4）。
    /// 返回新的 `lk_ver`。任何一步失败整体回滚，库仍全部是旧版本；keyring 里留下的新钥匙不被引用。
    pub fn vault_rotate_lk(&self, principal: &Principal) -> Result<u32, DomainError> {
        capability::require(principal, Capability::VaultWrite)?;
        let result = (move || {
            let vault = self.vault()?.clone();
            let _serial = vault.serialize();
            // 第 0 步（评审 r1 P1-01）：先按库核对当前在用的 LK 在不在 keyring 里。缺了就是整体不可用，什么都不写——
            // 尤其不能先落盘一把新钥匙（keyring 丢了时它会拿到库里已经在用的版本号）。
            let current = vault.snapshot()?;
            let checking = vault.clone();
            self.store()
                .read(move |tx| require_keys(tx, &checking, &current))
                .map_err(crate::project::dom_read_error)?;
            // 第 1 步：落盘。
            let new_ver = vault.add_lk()?;
            let keys = vault.snapshot()?;
            let hooks = vault.hooks();
            let who = audit::principal_kind(principal);
            let now = self.vault_now();
            let v = vault.clone();
            // 第 2 步：一个库事务激活，同时把用旧钥匙的密文全部换掉。
            self.store()
            .write(move |tx| {
                require_keys(tx, &v, &keys)?;
                let new_key = keys.get(new_ver)?;
                let old_ver = lk_active(tx)?;
                let mut changed: Vec<String> = Vec::new();
                for row in rows(tx, "vault_items", "id")?
                    .into_iter()
                    .chain(rows(tx, "vault_item_history", "item_id")?)
                {
                    // I6：每一行都是旧的在用版本。
                    let old_key = keys.get(row.lk_ver)?;
                    let plain = open_item(old_key, &row.item_id, row.lk_ver, row.kind, &row.sealed)
                        .map_err(|_| crypto_failed())?;
                    let sealed = seal_item(
                        new_key,
                        &row.item_id,
                        new_ver,
                        row.kind,
                        plain.value.expose_secret(),
                        plain.note.expose_secret(),
                    )
                    .map_err(|_| super::random_failed())?;
                    tx.execute(
                        &format!("UPDATE {} SET lk_ver = ?1, nonce = ?2, cipher = ?3 WHERE id = ?4", row.table),
                        params![new_ver, sealed.nonce, sealed.cipher, row.id],
                    )
                    .map_err(store_failed)?;
                    if row.table == "vault_items" {
                        changed.push(row.item_id);
                    }
                }
                match old_ver {
                    Some(_) => tx.execute(
                        "UPDATE vault_local SET lk_active = ?1, updated_at = ?2 WHERE singleton = 1",
                        params![new_ver, now],
                    ),
                    None => tx.execute(
                        "INSERT INTO vault_local (singleton, lk_active, version_seq, updated_at) VALUES (1, ?1, 0, ?2)",
                        params![new_ver, now],
                    ),
                }
                .map_err(store_failed)?;
                // E2：第 II 部分在这里重新加密 `vault_rekey_items`、重做 LK 的恢复封装（WI-11）。
                hooks.sync_on_lk_rotate(tx, old_ver.unwrap_or(0), new_ver)?;
                audit::write(
                    tx,
                    who,
                    &now,
                    &Entry {
                        action: Action::LkRotate,
                        item_ids: &changed,
                        outcome: Outcome::Ok,
                    },
                )
                .map_err(store_failed)?;
                check_invariants(tx, hooks.phase_b())?;
                Ok(new_ver)
            })
            .map_err(write_error)
        })();
        self.vault_refusal_audit(principal, Action::LkRotate, None, result)
    }
}
