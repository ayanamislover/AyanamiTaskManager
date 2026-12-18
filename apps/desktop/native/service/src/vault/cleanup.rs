//! 系统任务 `vault.cleanup`（规格 §6.13；评审 r1 P1-04）：宿主启动时与每小时各跑一次（`atm_jobs::vault`），
//! 每次一个写事务。第 I 部分的几行：
//!
//! | 对象 | 规则 |
//! | ---- | ---- |
//! | `vault_item_history` | 删 `pinned = 0` 且早于 `HISTORY_KEEP` 的；之后 `pinned = 0` 的 `bytes` 之和仍超过 `HISTORY_BYTES_MAX` 时按 `created_at` 从旧到新删到不超过；同一事务调用 E5。`pinned = 1` 的不删，总量超限时报告（设置页提示） |
//! | `vault_requests` | `PENDING` 满 `REQUEST_TTL`（`expires_at`）→ `EXPIRED`；终态满 30 天删除 |
//! | `vault_runs` | 终态且 `dir_state ∈ {NONE, REMOVED}` 满 30 天删除；项目已永久删除的，`dir_state` 是 `REMOVED`（或 `NONE`）就立即删除 |
//! | `vault_audit` | 早于 `AUDIT_KEEP` 或超过 `AUDIT_KEEP_ROWS` 条的最旧部分删除 |
//!
//! `vault_runs` 的 `REMOVE_FAILED` 目录每轮重试删除（运行器，WI-03，[`super::run_views`]）：只删明文文件、不需要
//! 钥匙，所以放在「不可用就跳过」之前。不在这里的：匹配器旧值（写入防线，WI-04）、墓碑与云端旧正文（第 II 部分）。
//!
//! 除上面的目录重试，密钥库不可用时整轮跳过（不在钥匙状态异常时删任何东西）；没有接上密钥库的宿主同样跳过。

use atm_domain::capability::{self, Capability};
use atm_domain::error::DomainError;
use atm_domain::principal::Principal;
use atm_domain::time::Timestamp;
use atm_vault::limits::{
    AUDIT_KEEP_DAYS, AUDIT_KEEP_ROWS, HISTORY_BYTES_MAX, HISTORY_KEEP_DAYS, REQUEST_TTL_DAYS,
};
use rusqlite::{Transaction, params};

use super::keys::require_keys;
use super::{check_invariants, store_failed};
use crate::project::write_error;
use crate::write::Service;

const DAY_MS: i64 = 86_400_000;
/// 申请与运行的终态行保留多久（§6.13「满 30 天删除」）。
pub const SETTLED_KEEP_DAYS: i64 = 30;

/// 一轮清理做了什么。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanupReport {
    /// 密钥库没接上或不可用，整轮没做。
    pub skipped: bool,
    pub history_deleted: usize,
    pub requests_expired: usize,
    pub requests_deleted: usize,
    pub runs_deleted: usize,
    pub audit_deleted: usize,
    /// `pinned = 1` 的历史总量超过 `HISTORY_BYTES_MAX`（不删，设置页提示）。
    pub pinned_over: bool,
    /// 这一轮重试删掉的、仍删不掉的运行目录（`REMOVE_FAILED`）。
    pub run_dirs_removed: usize,
    pub run_dirs_failed: usize,
}

fn before(at: Timestamp, days: i64) -> String {
    Timestamp(at.0 - days * DAY_MS).to_string()
}

/// 要删的历史行：先按时间，再按总量。
fn history_to_delete(tx: &Transaction<'_>, at: Timestamp) -> Result<Vec<String>, DomainError> {
    let cutoff = before(at, i64::from(HISTORY_KEEP_DAYS));
    let rows: Vec<(String, String, i64)> = tx
        .prepare(
            "SELECT id, created_at, bytes FROM vault_item_history WHERE pinned = 0
             ORDER BY created_at, id",
        )
        .map_err(store_failed)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(store_failed)?
        .collect::<rusqlite::Result<_>>()
        .map_err(store_failed)?;
    let mut total: i64 = rows.iter().map(|r| r.2).sum();
    let mut out = Vec::new();
    for (id, created_at, bytes) in rows {
        let expired = created_at < cutoff;
        let over = total > HISTORY_BYTES_MAX as i64;
        if !expired && !over {
            // 从旧到新：这一行既没过期、总量也已经不超，后面的更新，不必再看。
            break;
        }
        total -= bytes;
        out.push(id);
    }
    Ok(out)
}

impl Service {
    /// 跑一轮 `vault.cleanup`（以 System job `vault.cleanup` 的身份）。
    pub fn vault_cleanup(
        &self,
        principal: &Principal,
        at: Timestamp,
    ) -> Result<CleanupReport, DomainError> {
        capability::require(principal, Capability::VaultCleanup)?;
        let (run_dirs_removed, run_dirs_failed) = self.vault_retry_run_dirs();
        let dirs = CleanupReport {
            run_dirs_removed,
            run_dirs_failed,
            ..CleanupReport::default()
        };
        let Ok(vault) = self.vault().cloned() else {
            return Ok(CleanupReport {
                skipped: true,
                ..dirs
            });
        };
        let _serial = vault.serialize();
        let Ok(keys) = vault.snapshot() else {
            return Ok(CleanupReport {
                skipped: true,
                ..dirs
            });
        };
        let hooks = vault.hooks();
        let v = vault.clone();
        let now = at.to_string();
        self.store()
            .write(move |tx| {
                if require_keys(tx, &v, &keys).is_err() {
                    return Ok(CleanupReport {
                        skipped: true,
                        ..dirs
                    });
                }
                let mut report = dirs;
                // 历史：先过期，再总量；同一事务调用 E5。
                let gone = history_to_delete(tx, at)?;
                for id in &gone {
                    tx.execute("DELETE FROM vault_item_history WHERE id = ?1", [id])
                        .map_err(store_failed)?;
                }
                if !gone.is_empty() {
                    hooks.sync_on_history_delete(tx, &gone)?;
                }
                report.history_deleted = gone.len();
                let pinned: i64 = tx
                    .query_row(
                        "SELECT coalesce(sum(bytes), 0) FROM vault_item_history WHERE pinned = 1",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(store_failed)?;
                report.pinned_over = pinned > HISTORY_BYTES_MAX as i64;
                // 申请：过期，然后删满 30 天的终态。
                report.requests_expired = tx
                    .execute(
                        "UPDATE vault_requests SET state = 'EXPIRED', decided_at = ?1
                         WHERE state = 'PENDING' AND (expires_at <= ?1 OR created_at < ?2)",
                        params![now, before(at, i64::from(REQUEST_TTL_DAYS))],
                    )
                    .map_err(store_failed)?;
                report.requests_deleted = tx
                    .execute(
                        "DELETE FROM vault_requests WHERE state <> 'PENDING' AND coalesce(decided_at, created_at) < ?1",
                        [before(at, SETTLED_KEEP_DAYS)],
                    )
                    .map_err(store_failed)?;
                // 运行：终态、目录已清（或从没有）满 30 天；项目已永久删除的立即删。
                report.runs_deleted = tx
                    .execute(
                        "DELETE FROM vault_runs
                         WHERE state NOT IN ('WAITING_USER','STARTING','RUNNING')
                           AND dir_state IN ('NONE','REMOVED')
                           AND (coalesce(ended_at, created_at) < ?1
                                OR NOT EXISTS (SELECT 1 FROM projects p WHERE p.id = vault_runs.project_id))",
                        [before(at, SETTLED_KEEP_DAYS)],
                    )
                    .map_err(store_failed)?;
                // 使用记录：先按时间，再按条数（写入顺序最旧的先删）。
                let mut audit = tx
                    .execute(
                        "DELETE FROM vault_audit WHERE at < ?1",
                        [before(at, i64::from(AUDIT_KEEP_DAYS))],
                    )
                    .map_err(store_failed)?;
                audit += tx
                    .execute(
                        "DELETE FROM vault_audit WHERE rowid IN (
                           SELECT rowid FROM vault_audit ORDER BY rowid DESC LIMIT -1 OFFSET ?1)",
                        [AUDIT_KEEP_ROWS as i64],
                    )
                    .map_err(store_failed)?;
                report.audit_deleted = audit;
                check_invariants(tx, hooks.phase_b())?;
                Ok(report)
            })
            .map_err(write_error)
    }
}
