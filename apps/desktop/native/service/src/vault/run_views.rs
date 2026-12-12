//! 运行的状态与输出、取消、等待确认超时，以及宿主启动时的回收与目录重试（规格 §5.4、§6.7「输出缓冲」与「宿主
//! 启动时的回收」、§6.13 `vault_runs` 一行；WI-03）。起运行的顺序在 [`super::runs`]。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use atm_domain::capability::{self, Capability};
use atm_domain::error::DomainError;
use atm_domain::principal::{Principal, PrincipalKind};
use rusqlite::params;

use super::allowed;
use super::audit::{self, Action, Outcome};
use super::runs::{
    RUN_COLUMNS, RunRow, RunView, confirm_expired, invalid, run_by_id, run_not_found, run_row,
};
use super::{Vault, lock, store_failed};
use crate::project::dom_read_error;
use crate::write::Service;

/// 宿主启动时回收的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoverReport {
    pub interrupted: usize,
    pub dirs_removed: usize,
    pub dirs_failed: usize,
}

const OPEN: &str = "('WAITING_USER','STARTING','RUNNING')";

impl Service {
    /// 调用方看得见的运行（§8.3）：Agent 只看自己这个会话发起的（会话已关闭也可以）；User 看项目里的全部。
    fn visible_run(
        &self,
        principal: &Principal,
        project_id: &str,
        run_id: &str,
        session: Option<&str>,
    ) -> Result<RunRow, DomainError> {
        if !allowed::is_ulid(run_id) {
            return Err(run_not_found());
        }
        let id = run_id.to_owned();
        let row = self
            .store()
            .read(move |tx| run_by_id(tx, &id))
            .map_err(dom_read_error)?
            .ok_or_else(run_not_found)?;
        let mine = row.project_id == project_id
            && match principal.kind() {
                PrincipalKind::Agent => session.is_some() && row.session_id.as_deref() == session,
                _ => true,
            };
        if !mine {
            return Err(run_not_found());
        }
        Ok(row)
    }

    /// 等待确认的运行结束成 `DENIED`（用户拒绝之外的两条路：超过 `CONFIRM_WAIT`、Agent 取消）。
    fn deny_waiting(&self, row: &RunRow, who: &'static str) {
        let row = row.clone();
        let now = self.vault_now();
        let run_id = row.id.clone();
        let _ = self.store().write(move |tx| {
            let n = tx.execute(
                "UPDATE vault_runs SET state = 'DENIED', ended_at = ?2 WHERE id = ?1 AND state = 'WAITING_USER'",
                params![row.id, now],
            )?;
            if n == 1 {
                audit::write_with(tx, who, &now, Action::RunDenied, &row.extra(), Outcome::Ok)?;
            }
            Ok::<_, rusqlite::Error>(())
        });
        if let Some(v) = &self.vault {
            lock(&v.runs.confirm_args).remove(&run_id);
            v.runs.notify();
        }
    }

    /// `GET /secret-runs/:id?session&since&wait`、MCP `status`：状态与输出（§6.7「输出缓冲」的表）。`limit`：MCP 传
    /// `OUTPUT_CHUNK`，CLI 传 `None`。至多等 `wait`（调用方按 `WAIT_MAX` 截断）：有新输出或状态离开等待就返回。
    #[allow(clippy::too_many_arguments)]
    pub fn vault_run_output(
        &self,
        principal: &Principal,
        project_id: &str,
        run_id: &str,
        session: Option<&str>,
        since: u64,
        wait: Duration,
        limit: Option<usize>,
    ) -> Result<RunView, DomainError> {
        capability::require(principal, Capability::VaultRun)?;
        let row = self.visible_run(principal, project_id, run_id, session)?;
        let vault = self.vault.clone();
        let until = Instant::now() + wait;
        if let Some(v) = &vault {
            match v.runs.live(run_id) {
                Some(l) => v.runs.wait_until(until, || {
                    let out = lock(&l.out);
                    out.ring.end() > since || out.ended.is_some()
                }),
                None if row.state == "WAITING_USER" => v.runs.wait_until(until, || {
                    confirm_expired(&row.created_at, self.clock())
                        || self.run_state(run_id).is_none_or(|s| s != "WAITING_USER")
                }),
                None => {}
            }
        }
        let mut row = self.visible_run(principal, project_id, run_id, session)?;
        if row.state == "WAITING_USER" && confirm_expired(&row.created_at, self.clock()) {
            self.deny_waiting(&row, "SYSTEM");
            row = self.visible_run(principal, project_id, run_id, session)?;
        }
        let mut view = RunView::of(&row.id, &row.state, row.fail_reason.as_deref());
        view.exit_code = row.exit_code;
        match vault.as_ref().and_then(|v| v.runs.live(run_id)) {
            Some(l) => {
                let chunk = lock(&l.out)
                    .ring
                    .read(since, limit)
                    .map_err(|_| invalid("SINCE_AHEAD"))?;
                view.from = chunk.next - chunk.text.len() as u64;
                view.output = chunk.text;
                view.next = chunk.next;
                view.dropped = chunk.dropped;
                view.truncated = chunk.truncated;
            }
            None => {
                // 缓冲已释放（结束满 OUTPUT_KEEP、宿主重启过）或还没有输出（等待确认、起进程中）。
                let end = row.out_bytes.max(0) as u64;
                if since > end {
                    return Err(invalid("SINCE_AHEAD"));
                }
                view.from = end;
                view.next = end;
                view.dropped = end - since;
                view.released =
                    !matches!(row.state.as_str(), "WAITING_USER" | "STARTING" | "RUNNING");
            }
        }
        Ok(view)
    }

    fn run_state(&self, run_id: &str) -> Option<String> {
        let id = run_id.to_owned();
        self.store()
            .read(move |tx| run_by_id(tx, &id))
            .ok()
            .flatten()
            .map(|r| r.state)
    }

    /// `POST /secret-runs/:id/cancel`、MCP `cancel`：运行中的结束整个 Job（`CANCELLED`）；等待确认的直接 `DENIED`
    /// （§5.4 的状态机里等待确认只能去 `DENIED` 或 `STARTING`）。至多等 `wait` 让终态落库，返回当时的状态（不带输出）。
    pub fn vault_run_cancel(
        &self,
        principal: &Principal,
        project_id: &str,
        run_id: &str,
        session: Option<&str>,
        wait: Duration,
    ) -> Result<RunView, DomainError> {
        capability::require(principal, Capability::VaultRun)?;
        let row = self.visible_run(principal, project_id, run_id, session)?;
        if row.state == "WAITING_USER" {
            self.deny_waiting(&row, audit::principal_kind(principal));
        } else if let Some(v) = &self.vault
            && let Some(live) = v.runs.live(run_id)
        {
            live.cancel.set();
            v.runs
                .wait_until(Instant::now() + wait, || lock(&live.out).ended.is_some());
        }
        let row = self.visible_run(principal, project_id, run_id, session)?;
        let mut view = RunView::of(&row.id, &row.state, row.fail_reason.as_deref());
        view.exit_code = row.exit_code;
        Ok(view)
    }

    /// 宿主启动时（单实例；`vault.cleanup` 的身份）：上一个宿主留下的 `WAITING_USER / STARTING / RUNNING` →
    /// `INTERRUPTED`（其中的进程已随上一个宿主的 Job 句柄关闭而结束），`PLANNED / PRESENT / REMOVE_FAILED` 的目录
    /// 删掉（§6.7 回收表）。项目已永久删除的运行行同样处理。密钥库钥匙不可用时也做：这里不解密，只删明文文件。
    /// **只在宿主启动、还没有任何运行时调用。**
    pub fn vault_recover_runs(&self, principal: &Principal) -> Result<RecoverReport, DomainError> {
        capability::require(principal, Capability::VaultCleanup)?;
        let Some(vault) = self.vault.clone() else {
            return Ok(RecoverReport::default());
        };
        let now = self.vault_now();
        let interrupted = self
            .store()
            .write(move |tx| {
                let open: Vec<RunRow> = tx
                    .prepare(&format!(
                        "SELECT {RUN_COLUMNS} FROM vault_runs WHERE state IN {OPEN}"
                    ))?
                    .query_map([], run_row)?
                    .collect::<rusqlite::Result<_>>()?;
                for r in &open {
                    tx.execute(
                        "UPDATE vault_runs SET state = 'INTERRUPTED', ended_at = ?2 WHERE id = ?1",
                        params![r.id, now],
                    )?;
                    audit::write_with(
                        tx,
                        "SYSTEM",
                        &now,
                        Action::RunEnd,
                        &r.extra(),
                        Outcome::Failed("INTERRUPTED"),
                    )?;
                }
                Ok::<_, rusqlite::Error>(open.len())
            })
            .map_err(|_| store_failed("recover"))?;
        if let Some(v) = &self.vault {
            lock(&v.runs.confirm_args).clear();
        }
        let (dirs_removed, dirs_failed) =
            self.retry_run_dirs(&vault, &["PLANNED", "PRESENT", "REMOVE_FAILED"])?;
        Ok(RecoverReport {
            interrupted,
            dirs_removed,
            dirs_failed,
        })
    }

    /// `vault.cleanup` 每小时：重试删除终态运行里 `REMOVE_FAILED` 的目录（不需要钥匙，放在「不可用就跳过」之前）。
    pub(crate) fn vault_retry_run_dirs(&self) -> (usize, usize) {
        match self.vault.clone() {
            Some(v) => self
                .retry_run_dirs(&v, &["REMOVE_FAILED"])
                .unwrap_or((0, 0)),
            None => (0, 0),
        }
    }

    /// 删 `dir_state ∈ states` 且已到终态的运行目录。只删 `<RUN_DIR>/<运行 ID>` 本身：库里的路径对不上就不动它，
    /// 仍记 `REMOVE_FAILED`（界面显示路径，让用户自己看）。
    fn retry_run_dirs(
        &self,
        vault: &Arc<Vault>,
        states: &'static [&'static str],
    ) -> Result<(usize, usize), DomainError> {
        let list = states
            .iter()
            .map(|s| format!("'{s}'"))
            .collect::<Vec<_>>()
            .join(",");
        let rows: Vec<(String, Option<String>)> = self
            .store()
            .read(move |tx| {
                tx.prepare(&format!(
                    "SELECT id, dir_path FROM vault_runs WHERE dir_state IN ({list}) AND state NOT IN {OPEN}"
                ))
                .and_then(|mut st| {
                    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<rusqlite::Result<_>>()
                })
                .map_err(store_failed)
            })
            .map_err(dom_read_error)?;
        let root = vault.run_root();
        let (mut removed, mut failed) = (0, 0);
        for (id, path) in rows {
            let expected: PathBuf = root.join(&id);
            let ok = allowed::is_ulid(&id)
                && path.as_deref() == Some(expected.to_string_lossy().as_ref())
                && atm_vault::runner::remove_private_dir(&expected).is_ok();
            let state = if ok { "REMOVED" } else { "REMOVE_FAILED" };
            if ok {
                removed += 1;
            } else {
                failed += 1;
            }
            self.store()
                .write(move |tx| {
                    tx.execute(
                        "UPDATE vault_runs SET dir_state = ?2 WHERE id = ?1",
                        params![id, state],
                    )
                })
                .map_err(|_| store_failed("run dir"))?;
        }
        Ok((removed, failed))
    }
}
