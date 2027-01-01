//! 适配层的定位读（W4c / W4d；R11 A3）：省略 project 时按最终生效的 session 推出项目，
//! 写入的 [`crate::work::Target`] 要项目内部 id 而对外参数是项目代码。

use super::{db, locate};
use crate::keyring;
use crate::write::Service;
use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::keys::{KeyClass, RecordLetter};
use atm_domain::principal::Principal;
use rusqlite::OptionalExtension;

/// 一个 session 所在的项目与它的身份字段。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionScope {
    pub session: String,
    /// 项目代码。
    pub project: String,
    pub project_id: String,
    pub agent_id: String,
    pub role: String,
    /// `connection_state` 是 ONLINE。
    pub online: bool,
}

impl Service {
    /// 按 session id 找它所在的项目。TRASHED 项目里的 session 与项目本身一样不可读。
    pub fn session_scope(
        &self,
        principal: &Principal,
        session: &str,
    ) -> Result<SessionScope, DomainError> {
        capability::require(principal, Capability::SessionRead)?;
        let session = session.trim().to_owned();
        let rows = self
            .store()
            .read(|tx| {
                let mut stmt = tx
                    .prepare(
                        "SELECT p.code, s.project_id, s.agent_id, s.role, s.connection_state
                           FROM agent_sessions s JOIN projects p ON p.id = s.project_id
                          WHERE s.id = ?1",
                    )
                    .map_err(db)?;
                let rows = stmt
                    .query_map([&session], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                        ))
                    })
                    .map_err(db)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(db)?;
                if let [(code, ..)] = rows.as_slice() {
                    // 与项目读同一套可读性判定（TRASHED 报 PROJECT_DB_UNAVAILABLE）。
                    locate(tx, code)?;
                }
                Ok(rows)
            })
            .map_err(super::read_error)?;
        match rows.as_slice() {
            [] => Err(DomainError::new(
                ErrorCode::SESSION_NOT_FOUND,
                format!("没有 session {session}"),
            )
            .detail("session_id", session.as_str())),
            [(project, project_id, agent_id, role, state)] => Ok(SessionScope {
                session,
                project: project.clone(),
                project_id: project_id.clone(),
                agent_id: agent_id.clone(),
                role: role.clone(),
                online: state == "ONLINE",
            }),
            // session id 是 ULID，正常不会跨项目重复；导入的数据万一撞上，要求调用方显式给 project。
            many => Err(DomainError::new(
                ErrorCode::PROJECT_REQUIRED,
                format!("session {session} 同时出现在多个项目里，请显式传 project"),
            )
            .detail("session_id", session.as_str())
            .detail(
                "candidates",
                many.iter().map(|r| r.0.clone()).collect::<Vec<_>>(),
            )),
        }
    }

    /// 同一个客户端进程（`X-ATM-Client` 里 `@` 之前的部分）上还在线的 PRIMARY 会话，最近活动的在前，最多 `limit` 个。
    ///
    /// 给承载多个对话的连接（Claude 桌面版共用一条 MCP 连接）报 SESSION_REQUIRED 时用：ATM 认不出是
    /// 哪个对话，只列出来让 Agent 凭项目、目录、持有的任务认出自己，不替它挑（ATM-T-1210）。调用里写了项目时
    /// 只列那个项目的：别的都不可能是它，还会把它自己挤出前几条（ATM-T-1346）。
    pub fn connection_sessions(
        &self,
        principal: &Principal,
        group: &str,
        project: Option<&str>,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>, DomainError> {
        capability::require(principal, Capability::SessionRead)?;
        let process = crate::session::client_process(group).to_owned();
        let project = project.map(atm_domain::keys::normalize);
        self.store()
            .read(move |tx| {
                let mut stmt = tx
                    .prepare(
                        "SELECT s.id, p.code, s.cwd, w.local_no, w.title, COALESCE(s.heartbeat_at, s.started_at)
                           FROM agent_sessions s
                           JOIN projects p ON p.id = s.project_id
                           LEFT JOIN work_items w ON w.project_id = s.project_id AND w.id = s.current_work_item_id
                          WHERE (s.client_identity = ?1 OR substr(s.client_identity, 1, length(?1) + 1) = ?1 || '@')
                            AND s.connection_state = 'ONLINE' AND s.role = 'PRIMARY'
                            AND p.lifecycle <> 'TRASHED' AND (?3 IS NULL OR p.code = ?3)
                          ORDER BY COALESCE(s.heartbeat_at, s.started_at) DESC, s.id DESC LIMIT ?2",
                    )
                    .map_err(db)?;
                let rows = stmt
                    .query_map(rusqlite::params![process, limit as i64, project], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, Option<i64>>(3)?,
                            r.get::<_, Option<String>>(4)?,
                            r.get::<_, String>(5)?,
                        ))
                    })
                    .map_err(db)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(db)?;
                let mut keys = crate::keyring::KeysCache::default();
                rows.into_iter()
                    .map(|(session, code, cwd, no, title, seen)| {
                        let task = match no {
                            Some(n) => Some(keys.get(tx, &code)?.task(n)),
                            None => None,
                        };
                        Ok(serde_json::json!({
                            "session": session,
                            "project": code,
                            "cwd": cwd,
                            "task": task,
                            "task_title": title,
                            "last_seen_at": seen,
                        }))
                    })
                    .collect::<Result<Vec<_>, DomainError>>()
            })
            .map_err(super::read_error)
    }

    /// owner 的读也续租（R11 P3；02 C-08：没有客户端身份的直连客户端，读也算心跳）：刷新这个 session 的
    /// 心跳，并给它持有的未终态领取续租，与新写入成功之后做的一样（[`crate::rebind`]）。
    /// 只对 Agent 生效；session 不存在或已关闭时什么都不做。这是读路径上唯一的写，失败不影响读的结果，
    /// 由调用方决定是否忽略。
    pub fn touch_session(&self, principal: &Principal, session: &str) -> Result<(), DomainError> {
        if principal.kind() != atm_domain::principal::PrincipalKind::Agent {
            return Ok(());
        }
        capability::require(principal, Capability::SessionRead)?;
        let session = session.trim().to_owned();
        let now = self.clock();
        self.store()
            .write(move |tx| {
                let projects: Vec<String> = {
                    let mut stmt = tx
                        .prepare("SELECT project_id FROM agent_sessions WHERE id = ?1")
                        .map_err(db)?;
                    stmt.query_map([&session], |r| r.get(0))
                        .map_err(db)?
                        .collect::<Result<_, _>>()
                        .map_err(db)?
                };
                // 跨项目重名（只可能来自导入）时不猜。
                if let [project] = projects.as_slice() {
                    crate::rebind::heartbeat(tx, project, &session, now)?;
                }
                Ok(())
            })
            .map_err(|e| match e {
                atm_store::WriteError::Rejected(e) => e,
                other => DomainError::new(ErrorCode::STORE_BUSY, format!("{other:?}")),
            })
    }

    /// 一个任务的检查项 `(id, title)`，按 complete 解析序号时的同一顺序（创建时间、id）。
    /// 给 v6 的 `checklist` 操作把序号与标题换成 id（R11 P1-1 第 4 条的写法在单独的 checklist 操作上同样可用）。
    pub fn checklist_index(
        &self,
        principal: &Principal,
        project: &str,
        task_key: &str,
    ) -> Result<Vec<(String, String)>, DomainError> {
        let task_key = task_key.trim().to_owned();
        self.read_project(principal, Capability::WorkRead, project, |c| {
            let not_found = || {
                DomainError::new(
                    ErrorCode::WORK_ITEM_NOT_FOUND,
                    format!("项目 {} 里没有任务 {task_key}", c.p.code),
                )
                .detail("entity", "WORK_ITEM")
                .detail("reference", task_key.as_str())
            };
            let no = c
                .resolve(atm_domain::keys::KeyClass::Task, &task_key)?
                .ok_or_else(not_found)?;
            let id: String = c
                .tx
                .query_row(
                    "SELECT id FROM work_items WHERE project_id = ?1 AND local_no = ?2",
                    rusqlite::params![c.p.id, no],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db)?
                .ok_or_else(not_found)?;
            let mut stmt = c
                .tx
                .prepare(
                    "SELECT id, title FROM checklist_items WHERE project_id = ?1 AND work_item_id = ?2
                      ORDER BY created_at, id",
                )
                .map_err(db)?;
            stmt.query_map(rusqlite::params![c.p.id, id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(db)
        })
    }

    /// 这个 session 所在的 lineage 是否还持有未终态任务的领取（R11 P2-3：`atm_end` 省略 outcome 时，
    /// 持有就是 `paused`，否则 `completed`）。
    pub fn holds_open_claims(
        &self,
        principal: &Principal,
        project: &str,
        session: &str,
    ) -> Result<bool, DomainError> {
        let session = session.trim().to_owned();
        self.read_project(principal, Capability::WorkRead, project, |c| {
            let members = crate::lineage::lineage(c.tx, &c.p.id, &session).map_err(db)?;
            let mut stmt = c
                .tx
                .prepare(
                    "SELECT EXISTS (SELECT 1 FROM work_items WHERE project_id = ?1 AND claimed_by_session_id = ?2
                                       AND status NOT IN ('DONE', 'CANCELLED'))",
                )
                .map_err(db)?;
            for m in std::iter::once(&session).chain(members.iter()) {
                let held: bool = stmt
                    .query_row(rusqlite::params![c.p.id, m], |r| r.get(0))
                    .map_err(db)?;
                if held {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    /// 任务编号里写着的那个本机项目（`WAPP-T-0009` → `WAPP`）。不是编号，或者本机没有这个代码的项目时为
    /// `None`；两个项目都认得它（代码带机器段）报 `KEY_AMBIGUOUS`。只认项目，不看任务在不在、项目读不读得了：
    /// 那些由随后的读自己报。
    pub fn task_key_project(
        &self,
        principal: &Principal,
        task_key: &str,
    ) -> Result<Option<String>, DomainError> {
        self.key_project(principal, &[KeyClass::Task], task_key)
    }

    /// 同 [`Service::task_key_project`]，任务与记录的编号都认（搜索框里输入的编号）。
    pub fn entity_key_project(
        &self,
        principal: &Principal,
        key: &str,
    ) -> Result<Option<String>, DomainError> {
        let classes = [KeyClass::Task, KeyClass::Record(RecordLetter::Other)];
        self.key_project(principal, &classes, key)
    }

    fn key_project(
        &self,
        principal: &Principal,
        classes: &[KeyClass],
        key: &str,
    ) -> Result<Option<String>, DomainError> {
        capability::require(principal, Capability::WorkRead)?;
        self.store()
            .read(|tx| {
                let code = match keyring::lookup(
                    tx,
                    keyring::Scope::Cross,
                    classes,
                    key,
                    keyring::Intent::Read,
                )? {
                    keyring::Lookup::Hit(f) => f.code,
                    // 没命中也可能是本机没有这个项目：查一下再说。
                    keyring::Lookup::Miss { code, .. } => code,
                    keyring::Lookup::NotAKey => return Ok(None),
                };
                tx.query_row("SELECT code FROM projects WHERE code = ?1", [&code], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(db)
            })
            .map_err(super::read_error)
    }

    /// 调用方没给 op_id 时签发的 `auto:<ULID>`（R11 A3：桥签发并在重试时复用；不经桥的直连调用每次一个新的，
    /// 也就不幂等，与 2.x 省略 op_id 的语义相同）。
    pub fn auto_op_id(&self) -> Result<String, DomainError> {
        self.store()
            .read(|tx| atm_store::events::ulid(tx).map_err(db))
            .map(|id| format!("auto:{id}"))
            .map_err(super::read_error)
    }

    /// 项目代码（不区分大小写）→ 内部 id。不存在报 `PROJECT_NOT_FOUND`，TRASHED 报 `PROJECT_DB_UNAVAILABLE`。
    pub fn project_id(&self, principal: &Principal, project: &str) -> Result<String, DomainError> {
        capability::require(principal, Capability::ProjectRead)?;
        self.store()
            .read(|tx| locate(tx, project).map(|p| p.id))
            .map_err(super::read_error)
    }
}
