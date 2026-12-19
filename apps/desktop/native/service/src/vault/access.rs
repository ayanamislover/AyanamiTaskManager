//! Agent 取用密钥（用户决定 ATM-D-805：按项目授权一次；规格 docs/secrets-vault.md §13）。
//!
//! - 用户在设置页授权一个项目（[`Service::vault_set_project_access`]），直到撤销。授权后这个项目的 Agent 可以取用密钥库
//!   里全部文本条目，不再逐次询问；以后新加的条目也在内。
//! - Agent 侧只有命令行 `atm secret run` 用：它要来值，只放进那条命令的环境变量，并遮掉输出里的值。值不经 MCP。
//! - 每次取用先记使用记录（`ITEM_USE`：时间、Agent、条目 ID）再解密；记录写不进去就不给。
//! - 授权按项目挡误用，不是沙箱：拿着 Agent 凭证的本机程序可以声称自己在某个已授权的项目里，被授权的 Agent 也能让
//!   它跑的命令把值写到别处（ADR-020「不防 2」）。

use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::Principal;
use atm_vault::clipboard::copyable;
use atm_vault::limits::BINDINGS_MAX;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Map, Value, json};

use super::allowed::{self, Allowed};
use super::audit::{self, Action, Extra, Outcome};
use super::items::{Current, current};
use super::keys::require_keys;
use super::store_failed;
use crate::project::{dom_read_error, write_error};
use crate::session::{ProjectSelector, locate};
use crate::write::Service;

const ENTRY: &str = "ATM 窗口 → 设置 → 密钥库";

/// 取用密钥的项目。
struct Place {
    id: String,
    code: String,
}

fn granted(tx: &Transaction<'_>, project_id: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM vault_project_access WHERE project_id = ?1)",
        [project_id],
        |r| r.get(0),
    )
}

/// 找到项目并核对授权。没授权、在垃圾箱里：`USER_AUTHORIZATION_REQUIRED`，写明去哪里授权。
fn place(tx: &Transaction<'_>, selector: &ProjectSelector) -> Result<Place, DomainError> {
    let Some(project) = locate(tx, selector)? else {
        return Err(allowed::error(
            ErrorCode::PROJECT_NOT_FOUND,
            "这个目录不属于任何 ATM 项目：在项目目录里运行，或者用 --project 写明项目",
            None,
            vec![],
        ));
    };
    if project.lifecycle == "TRASHED" || !granted(tx, &project.id).map_err(store_failed)? {
        let mut details = vec![
            ("where", Allowed::word(ENTRY)),
            ("next_step", Allowed::word(capability::USER_NEXT_STEP)),
        ];
        details.extend(Allowed::project_code(&project.code).map(|c| ("project", c)));
        return Err(allowed::error(
            ErrorCode::USER_AUTHORIZATION_REQUIRED,
            "这个项目还没有获准取用密钥库：请用户在 ATM 窗口 → 设置 → 密钥库 里授权一次（按项目，直到撤销）",
            None,
            details,
        ));
    }
    Ok(Place {
        id: project.id,
        code: project.code,
    })
}

/// 文本条目的名字（能放进环境变量的）。
fn names(tx: &Transaction<'_>) -> Result<Vec<String>, DomainError> {
    tx.prepare("SELECT name FROM vault_items WHERE binary = 0 ORDER BY name")
        .and_then(|mut st| {
            st.query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .map_err(store_failed)
}

fn no_such_item(missing: &str, have: Vec<String>) -> DomainError {
    let mut details = vec![("field", Allowed::word("names"))];
    details.extend(Allowed::item_name(missing).map(|n| ("item", n)));
    details.push((
        "available",
        Allowed::list(have.iter().filter_map(|n| Allowed::item_name(n)).collect()),
    ));
    allowed::error(
        ErrorCode::INVALID_ARGUMENT,
        "密钥库里没有这个名字的文本条目",
        Some("NO_SUCH_SECRET"),
        details,
    )
}

impl Service {
    /// `GET /api/v1/vault/access`：已授权的项目 `[{projectId, code, name, grantedAt}]`（在垃圾箱里的不列）。
    pub fn vault_project_access(&self, principal: &Principal) -> Result<Value, DomainError> {
        capability::require(principal, Capability::VaultRead)?;
        self.store()
            .read(|tx| {
                tx.prepare(
                    "SELECT p.id, p.code, p.name, a.granted_at
                     FROM vault_project_access a JOIN projects p ON p.id = a.project_id
                     WHERE p.lifecycle <> 'TRASHED' ORDER BY p.code",
                )
                .and_then(|mut st| {
                    st.query_map([], |r| {
                        Ok(json!({
                            "projectId": r.get::<_, String>(0)?,
                            "code": r.get::<_, String>(1)?,
                            "name": r.get::<_, String>(2)?,
                            "grantedAt": r.get::<_, String>(3)?,
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
                })
                .map(Value::Array)
                .map_err(store_failed)
            })
            .map_err(dom_read_error)
    }

    /// `PUT /api/v1/vault/access/:code`：授权或撤销一个项目。已经是这个状态时什么都不做。
    pub fn vault_set_project_access(
        &self,
        principal: &Principal,
        code: &str,
        allow: bool,
    ) -> Result<(), DomainError> {
        capability::require(principal, Capability::VaultGrant)?;
        self.vault()?.snapshot()?;
        let selector = ProjectSelector {
            code: Some(code.to_owned()),
            ..ProjectSelector::default()
        };
        let who = audit::principal_kind(principal);
        let now = self.vault_now();
        self.store()
            .write(move |tx| {
                let project = locate(tx, &selector)?
                    .filter(|p| p.lifecycle != "TRASHED")
                    .ok_or_else(|| {
                        allowed::error(
                            ErrorCode::PROJECT_NOT_FOUND,
                            "项目不存在或在垃圾箱里",
                            None,
                            vec![],
                        )
                    })?;
                let (changed, action) = if allow {
                    let n = tx.execute(
                        "INSERT INTO vault_project_access (project_id, granted_at) VALUES (?1, ?2)
                         ON CONFLICT(project_id) DO NOTHING",
                        params![project.id, now],
                    );
                    (n, Action::ProjectAllow)
                } else {
                    let n = tx.execute(
                        "DELETE FROM vault_project_access WHERE project_id = ?1",
                        [&project.id],
                    );
                    (n, Action::ProjectRevoke)
                };
                if changed.map_err(store_failed)? > 0 {
                    audit::write_with(
                        tx,
                        who,
                        &now,
                        action,
                        &Extra {
                            project_id: Some(&project.id),
                            ..Extra::default()
                        },
                        Outcome::Ok,
                    )
                    .map_err(store_failed)?;
                }
                Ok(())
            })
            .map_err(write_error)
    }

    /// `GET /api/v1/secrets`：这个项目能取用的名字 `{project, names}`。
    pub fn vault_usable_names(
        &self,
        principal: &Principal,
        selector: ProjectSelector,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::VaultUse)?;
        self.vault()?.snapshot()?;
        self.store()
            .read(move |tx| {
                let place = place(tx, &selector)?;
                Ok(json!({ "project": place.code, "names": names(tx)? }))
            })
            .map_err(dom_read_error)
    }

    /// 开工回执用：这个项目已授权、密钥库可用且有文本条目时是它们的名字，否则 `None`（回执逐字节不变）。
    pub fn vault_names_for_begin(&self, project_code: &str) -> Option<Vec<String>> {
        self.vault().ok()?.snapshot().ok()?;
        let code = project_code.to_owned();
        self.store()
            .read(move |tx| {
                let id: Option<String> = tx
                    .query_row(
                        "SELECT a.project_id FROM vault_project_access a
                         JOIN projects p ON p.id = a.project_id WHERE p.code = ?1",
                        [&code],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(store_failed)?;
                match id {
                    Some(_) => names(tx),
                    None => Ok(Vec::new()),
                }
            })
            .ok()
            .filter(|n: &Vec<String>| !n.is_empty())
    }

    /// `POST /api/v1/secrets/use`：取用 `wanted` 这些条目的值 `{project, values: {名字: 值}}`。先记录后使用：一个写事务核对
    /// 授权、插使用记录、更新 `last_used_at`、读出密文，提交之后才解密（同 §6.12）。
    pub fn vault_use_items(
        &self,
        principal: &Principal,
        selector: ProjectSelector,
        wanted: Vec<String>,
        agent_id: Option<String>,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::VaultUse)?;
        let mut wanted = wanted;
        wanted.sort();
        wanted.dedup();
        if wanted.is_empty() || wanted.len() > BINDINGS_MAX {
            return Err(allowed::error(
                ErrorCode::INVALID_ARGUMENT,
                "一次要写明 1～32 个密钥的名字",
                Some("SECRET_COUNT"),
                vec![("field", Allowed::word("names"))],
            ));
        }
        let vault = self.vault()?.clone();
        let keys = vault.snapshot()?;
        let who = audit::principal_kind(principal);
        let now = self.vault_now();
        let agent_id = agent_id.filter(|a| audit::is_plain_id(a));
        let (place, record, items, keys) = self
            .store()
            .write(move |tx| {
                require_keys(tx, &vault, &keys)?;
                let place = place(tx, &selector)?;
                let mut items: Vec<(String, Current)> = Vec::with_capacity(wanted.len());
                for name in &wanted {
                    let id: Option<String> = tx
                        .query_row(
                            "SELECT id FROM vault_items WHERE name = ?1 AND binary = 0",
                            [name],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(store_failed)?;
                    let Some(id) = id else {
                        return Err(no_such_item(name, names(tx)?));
                    };
                    tx.execute(
                        "UPDATE vault_items SET last_used_at = ?2 WHERE id = ?1",
                        params![id, now],
                    )
                    .map_err(store_failed)?;
                    let item = current(tx, &id)?.ok_or_else(super::items::not_found)?;
                    items.push((id, item));
                }
                let ids: Vec<String> = items.iter().map(|(id, _)| id.clone()).collect();
                let record = audit::write_with_returning_id(
                    tx,
                    who,
                    &now,
                    Action::ItemUse,
                    &Extra {
                        item_ids: &ids,
                        project_id: Some(&place.id),
                        agent_id: agent_id.as_deref(),
                        ..Extra::default()
                    },
                    Outcome::Ok,
                )
                .map_err(store_failed)?;
                Ok((place, record, items, keys))
            })
            .map_err(write_error)
            .map_err(super::reveal::not_recorded)?;
        let mut values = Map::new();
        let opened = items.iter().try_for_each(|(id, item)| {
            let value = super::reveal::open_value(&keys, id, item)?;
            let text = super::reveal::text_of(&value).filter(|_| copyable(&value));
            let Some(text) = text else {
                return Err(no_such_item(&item.name, Vec::new()));
            };
            values.insert(item.name.clone(), Value::String(text));
            Ok(())
        });
        if let Err(e) = opened {
            atm_vault::plain::scrub_json(&mut Value::Object(values));
            self.vault_settle_use(record, e.code);
            return Err(e);
        }
        Ok(json!({ "project": place.code, "values": values }))
    }
}
