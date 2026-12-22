//! 密钥库的只读视图（规格 §8.3：`GET /status`、`GET /history?deleted=1`、`GET /audit`；§7.3 状态）。
//! 都不解密；返回值只含 §6.14 的允许字段（ID、条目名、枚举值、计数、时间）。

use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::Principal;
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

use super::allowed::{self, is_ulid};
use super::keys::require_keys;
use super::store_failed;
use crate::project::dom_read_error;
use crate::write::Service;

/// `GET /audit` 一页的条数。
pub const AUDIT_PAGE: usize = 100;

fn count(tx: &Transaction<'_>, sql: &str) -> Result<i64, DomainError> {
    tx.query_row(sql, [], |r| r.get(0)).map_err(store_failed)
}

impl Service {
    /// `GET /api/v1/vault/status`：§7.3 的状态数组与计数。阶段 A 的状态：`VAULT_OK`，或 `VAULT_UNAVAILABLE` 与
    /// `VAULT_GUARD_OFF`；有删不掉的运行临时目录时另加 `VAULT_RUN_DIRS_LEFT`（`runDirsLeft` 列出路径）。写入防线由
    /// WI-04 接入后才有 `VAULT_GUARD_PARTIAL`。同步部分经 E11（阶段 A 没有）。
    pub fn vault_status(&self, principal: &Principal) -> Result<Value, DomainError> {
        capability::require(principal, Capability::VaultRead)?;
        let vault = self.vault().cloned();
        self.store()
            .read(move |tx| {
                let items = count(tx, "SELECT count(*) FROM vault_items")?;
                let history = count(tx, "SELECT count(*) FROM vault_item_history")?;
                let problem = match &vault {
                    Err(e) => Some(e.clone()),
                    Ok(v) => {
                        let checked = v.snapshot().and_then(|keys| require_keys(tx, v, &keys));
                        checked.err()
                    }
                };
                let (mut states, reason) = match problem {
                    Some(e) if e.code == ErrorCode::VAULT_UNAVAILABLE => {
                        (vec!["VAULT_UNAVAILABLE", "VAULT_GUARD_OFF"], e.reason)
                    }
                    Some(e) => return Err(e),
                    None => (vec!["VAULT_OK"], None),
                };
                // 删不掉的运行临时目录（§7.3 `VAULT_RUN_DIRS_LEFT`，列出路径）：不需要钥匙，不可用时也报。
                let dirs_left: Vec<String> = tx
                    .prepare("SELECT dir_path FROM vault_runs WHERE dir_state = 'REMOVE_FAILED' AND dir_path IS NOT NULL ORDER BY created_at")
                    .and_then(|mut st| st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>())
                    .map_err(store_failed)?;
                if !dirs_left.is_empty() {
                    states.push("VAULT_RUN_DIRS_LEFT");
                }
                if let Ok(v) = &vault {
                    states.extend(v.hooks().sync_status(tx)?);
                }
                let lk_ver = super::lk_active(tx)?;
                Ok(json!({
                    "states": states,
                    "reason": reason,
                    "items": items,
                    "historyRows": history,
                    "lkVer": lk_ver,
                    "runDirsLeft": dirs_left,
                }))
            })
            .map_err(dom_read_error)
    }

    /// `GET /api/v1/vault/history?deleted=1`：有历史、但当前没有 `vault_items` 行的条目，每个条目取最新一条历史：
    /// `[{itemId, name, kind, lastReason, lastAt, tomb}]`（`tomb` 经 E9，阶段 A 恒为 `false`）。
    pub fn vault_deleted_items(&self, principal: &Principal) -> Result<Vec<Value>, DomainError> {
        capability::require(principal, Capability::VaultRead)?;
        let vault = self.vault()?.clone();
        let keys = vault.snapshot()?;
        self.store()
            .read(move |tx| {
                require_keys(tx, &vault, &keys)?;
                let mut st = tx
                    .prepare(
                        "SELECT item_id, name, kind, reason, created_at FROM (
                           SELECT h.*, row_number() OVER (PARTITION BY item_id ORDER BY created_at DESC, rowid DESC) AS rn
                           FROM vault_item_history h
                           WHERE NOT EXISTS (SELECT 1 FROM vault_items i WHERE i.id = h.item_id))
                         WHERE rn = 1 ORDER BY created_at DESC, item_id",
                    )
                    .map_err(store_failed)?;
                let rows = st
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                        ))
                    })
                    .map_err(store_failed)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(store_failed)?;
                let hooks = vault.hooks();
                rows.into_iter()
                    .map(|(item_id, name, kind, reason, at)| {
                        let tomb = hooks.sync_history_tomb(tx, &item_id)?;
                        Ok(json!({
                            "itemId": item_id,
                            "name": name,
                            "kind": kind,
                            "lastReason": reason,
                            "lastAt": at,
                            "tomb": tomb,
                        }))
                    })
                    .collect()
            })
            .map_err(dom_read_error)
    }

    /// `GET /api/v1/vault/audit?cursor`：使用记录，新的在前（按写入顺序：同一毫秒里的 ULID 不保证递增），每页
    /// [`AUDIT_PAGE`] 条；`cursor` 是上一页的 `next`（最后一条的 ID）。使用记录本身
    /// 不含值，但和其他业务入口一样要求密钥库可用；游标那一条已被清理时是 `INVALID_CURSOR`（`CURSOR_EXPIRED`），
    /// 从第一页重读。
    pub fn vault_audit(
        &self,
        principal: &Principal,
        cursor: Option<&str>,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::VaultRead)?;
        // 与其他业务入口一样：密钥库不可用时整体不可用（评审 r1 P1-01；状态接口是唯一用来报告不可用的入口）。
        let vault = self.vault()?.clone();
        let keys = vault.snapshot()?;
        if let Some(c) = cursor
            && !is_ulid(c)
        {
            return Err(allowed::error(
                ErrorCode::INVALID_CURSOR,
                "游标不合格：请从第一页重新读",
                Some("CURSOR_FORMAT"),
                Vec::new(),
            ));
        }
        let cursor = cursor.map(str::to_owned);
        self.store()
            .read(move |tx| {
                require_keys(tx, &vault, &keys)?;
                // 游标那一条已经不在（被清理）：说清楚，不当作读完了（评审 r1 P2-02）。
                if let Some(c) = &cursor {
                    let present: bool = tx
                        .query_row("SELECT EXISTS(SELECT 1 FROM vault_audit WHERE id = ?1)", [c], |r| r.get(0))
                        .map_err(store_failed)?;
                    if !present {
                        return Err(allowed::error(
                            ErrorCode::INVALID_CURSOR,
                            "这一页的位置已经被清理：请从第一页重新读",
                            Some("CURSOR_EXPIRED"),
                            Vec::new(),
                        ));
                    }
                }
                let mut st = tx
                    .prepare(
                        "SELECT id, at, principal, agent_id, session_id, action, item_ids_json, grant_id,
                                grant_digest, run_id, extra_args, result
                         FROM vault_audit
                         WHERE ?1 IS NULL OR rowid < (SELECT rowid FROM vault_audit WHERE id = ?1)
                         ORDER BY rowid DESC LIMIT ?2",
                    )
                    .map_err(store_failed)?;
                let mut entries = st
                    .query_map(params![cursor, AUDIT_PAGE as i64 + 1], |r| {
                        let items: String = r.get(6)?;
                        Ok(json!({
                            "id": r.get::<_, String>(0)?,
                            "at": r.get::<_, String>(1)?,
                            "principal": r.get::<_, String>(2)?,
                            "agentId": r.get::<_, Option<String>>(3)?,
                            "sessionId": r.get::<_, Option<String>>(4)?,
                            "action": r.get::<_, String>(5)?,
                            "itemIds": serde_json::from_str::<Value>(&items).unwrap_or(Value::Array(Vec::new())),
                            "grantId": r.get::<_, Option<String>>(7)?,
                            "grantDigest": r.get::<_, Option<String>>(8)?,
                            "runId": r.get::<_, Option<String>>(9)?,
                            "extraArgs": r.get::<_, Option<i64>>(10)?,
                            "result": r.get::<_, String>(11)?,
                        }))
                    })
                    .map_err(store_failed)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(store_failed)?;
                let next = if entries.len() > AUDIT_PAGE {
                    entries.truncate(AUDIT_PAGE);
                    entries.last().map(|e| e["id"].clone())
                } else {
                    None
                };
                Ok(json!({ "entries": entries, "next": next }))
            })
            .map_err(dom_read_error)
    }
}
