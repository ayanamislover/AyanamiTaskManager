//! Agent 取用密钥（用户决定 ATM-D-805：按项目授权一次；规格 docs/secrets-vault.md §13）。
//!
//! - 用户在设置页授权一个项目（[`Service::vault_set_project_access`]），直到撤销。授权后这个项目的 Agent 可以取用密钥库
//!   里全部文本条目，不再逐次询问；以后新加的条目也在内。
//! - Agent 侧只有命令行 `atm secret run` 用：它要来值，只放进那条命令的环境变量，并遮掉输出里的值。值不经 MCP。
//! - 存密钥（ATM-D-807）：Agent 用 `atm secret set` 自己存。新建不用授权（只写得进、读不出来）；覆盖已有的条目要这个项目
//!   已获准取用，旧值进历史。
//! - 每次取用先记使用记录（`ITEM_USE`：时间、Agent、条目 ID）再解密；记录写不进去就不给。
//! - 授权按项目挡误用，不是沙箱：拿着 Agent 凭证的本机程序可以声称自己在某个已授权的项目里，被授权的 Agent 也能让
//!   它跑的命令把值写到别处（ADR-020「不防 2」）。

use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::Principal;
use atm_vault::clipboard::copyable;
use atm_vault::limits::BINDINGS_MAX;
use atm_vault::local::Kind;
use atm_vault::secret::{SecretBytes, SecretText};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Map, Value, json};

use super::allowed::{self, Allowed};
use super::audit::{self, Action, Extra, Outcome};
use super::items::{Current, ItemPatch, NewItem, Origin, current, valid_name};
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

/// 覆盖时先找到那一条：`(id, version)`。
fn find(tx: &Transaction<'_>, name: &str) -> Result<Option<(String, i64)>, DomainError> {
    tx.query_row(
        "SELECT id, version FROM vault_items WHERE name = ?1",
        [name],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(store_failed)
}

/// 同名条目已经在：给 Agent 的出路是 `replace`，不是去问用户。
fn already_there(name: &str) -> DomainError {
    let mut details = vec![("field", Allowed::word("replace"))];
    details.extend(Allowed::item_name(name).map(|n| ("item", n)));
    allowed::error(
        ErrorCode::INVALID_ARGUMENT,
        "密钥库里已经有这个名字：要换掉旧值就加 --replace（这个项目要已获准取用密钥库），否则换个名字",
        Some("SECRET_EXISTS"),
        details,
    )
}

/// 能取用的名字：与取用本身同一套判断（库里在用的钥匙都在、项目没进垃圾箱、已授权）。
fn usable(
    tx: &Transaction<'_>,
    vault: &super::Vault,
    selector: &ProjectSelector,
) -> Result<(Place, Vec<String>), DomainError> {
    require_keys(tx, vault, &vault.snapshot()?)?;
    let place = place(tx, selector)?;
    let names = names(tx)?;
    Ok((place, names))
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
        let vault = self.vault()?.clone();
        self.store()
            .read(move |tx| {
                let (place, names) = usable(tx, &vault, &selector)?;
                Ok(json!({ "project": place.code, "names": names }))
            })
            .map_err(dom_read_error)
    }

    /// 开工回执用：这个项目已授权、密钥库可用时是文本条目的名字（可以是空的：还能存），否则 `None`（回执逐字节不变）。
    pub fn vault_names_for_begin(&self, project_code: &str) -> Option<Vec<String>> {
        let vault = self.vault().ok()?.clone();
        let selector = ProjectSelector {
            code: Some(project_code.to_owned()),
            ..ProjectSelector::default()
        };
        self.store()
            .read(move |tx| usable(tx, &vault, &selector).map(|(_, names)| names))
            .ok()
    }

    /// `POST /api/v1/secrets`：Agent 存一个文本条目 `{name, replaced}`（ATM-D-807）。回执与错误里都没有值。
    pub fn vault_store_item(
        &self,
        principal: &Principal,
        selector: ProjectSelector,
        name: String,
        value: String,
        replace: bool,
        agent_id: Option<String>,
    ) -> Result<Value, DomainError> {
        let value = SecretBytes::new(value.into_bytes());
        capability::require(principal, Capability::VaultStore)?;
        if value.is_empty() {
            return Err(allowed::error(
                ErrorCode::INVALID_ARGUMENT,
                "值是空的，没有存",
                Some("SECRET_EMPTY"),
                vec![("field", Allowed::word("value"))],
            ));
        }
        if !valid_name(&name) {
            return Err(allowed::error(
                ErrorCode::INVALID_ARGUMENT,
                "名字只能用英文字母、数字、下划线、点和连字符，至多 128 个字符",
                Some("NAME_FORMAT"),
                vec![("field", Allowed::word("name"))],
            ));
        }
        let agent_id = agent_id.filter(|a| audit::is_plain_id(a));
        let wanted = name.clone();
        let existing = self
            .store()
            .read(move |tx| find(tx, &wanted))
            .map_err(dom_read_error)?;
        let replaced = match existing {
            Some((id, version)) if replace => {
                let patch = ItemPatch {
                    version,
                    value: Some(value),
                    ..ItemPatch::default()
                };
                self.update_item(
                    principal,
                    &id,
                    patch,
                    Box::new(move |tx| {
                        Ok(Origin {
                            project_id: Some(place(tx, &selector)?.id),
                            agent_id,
                        })
                    }),
                )?;
                true
            }
            _ => {
                let item = NewItem {
                    name: name.clone(),
                    kind: Kind::Env,
                    value,
                    note: SecretText::default(),
                    sync: false,
                };
                // 项目只用来记是从哪里存的：认不出来也照存。
                self.create_item(
                    principal,
                    item,
                    Box::new(move |tx| {
                        Ok(Origin {
                            project_id: locate(tx, &selector).ok().flatten().map(|p| p.id),
                            agent_id,
                        })
                    }),
                )
                .map_err(|e| match e.code {
                    ErrorCode::VAULT_NAME_TAKEN => already_there(&name),
                    _ => e,
                })?;
                false
            }
        };
        Ok(json!({ "name": name, "replaced": replaced }))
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
