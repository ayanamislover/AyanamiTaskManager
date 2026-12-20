//! Agent 取用密钥（用户决定 ATM-D-805：按项目授权一次；规格 docs/secrets-vault.md §13）。
//!
//! - 用户在项目页或密钥库页授权一个项目（[`Service::vault_set_project_access`]），直到关掉。授权后这个项目的 Agent 不再
//!   逐次询问。范围（ATM-D-810、ATM-D-811）是密钥库里的全部文本条目（以后新加的也在内），或者只有选中的分组（之后进组的也在内）
//!   与条目；没选中的对它等于不存在。关掉时记着范围，再打开还是它。
//! - Agent 侧只有命令行 `atm secret run` 用：它要来值，只放进那条命令的环境变量，并遮掉输出里的值。值不经 MCP。
//! - 存密钥（ATM-D-807）：Agent 用 `atm secret set` 自己存。新建不用授权（只写得进、读不出来）；它的项目限定了范围时，
//!   新存的这一条也放进范围（值本来就是它给的）。覆盖已有的条目要这个项目能取用那一条，旧值进历史。
//! - 每次取用先记使用记录（`ITEM_USE`：时间、Agent、条目 ID）再解密；记录写不进去就不给。
//! - 授权按项目挡误用，不是沙箱：拿着 Agent 凭证的本机程序可以声称自己在某个已授权的项目里，被授权的 Agent 也能让
//!   它跑的命令把值写到别处（ADR-020「不防 2」）。

use std::collections::BTreeMap;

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
use super::items::{Current, ItemPatch, NewItem, Origin, check_group, current, valid_name};
use super::keys::require_keys;
use super::store_failed;
use crate::project::{dom_read_error, write_error};
use crate::session::{ProjectSelector, locate};
use crate::write::Service;

const ENTRY: &str = "ATM 窗口 → 项目页 → 密钥库";

/// 项目 `?1` 能取用的条目（`i` 是 `vault_items`）：范围是全部，或者选中了它或它的分组。项目有没有授权由 [`place`] 先判。
const IN_SCOPE: &str = "EXISTS(SELECT 1 FROM vault_project_access a
                               WHERE a.project_id = ?1 AND a.enabled = 1
                                 AND (a.scope = 'ALL'
                                      OR EXISTS(SELECT 1 FROM vault_project_items s
                                                WHERE s.project_id = a.project_id AND s.item_id = i.id)
                                      OR EXISTS(SELECT 1 FROM vault_project_groups g
                                                WHERE g.project_id = a.project_id AND g.grp = i.grp)))";

/// 授权的范围。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// 上次的范围；第一次授权是全部。
    Keep,
    All,
    /// 只有这些分组（之后进组的也在内）与条目，合起来至少一个。
    Selected {
        items: Vec<String>,
        groups: Vec<String>,
    },
}

/// Agent 要存的一条。
pub struct AgentSecret {
    pub name: String,
    pub value: String,
    /// 换掉同名的旧值。
    pub replace: bool,
    /// 不给时新建的是未分组，覆盖的不动。
    pub group: Option<String>,
}

/// 取用密钥的项目。
struct Place {
    id: String,
    code: String,
}

fn granted(tx: &Transaction<'_>, project_id: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM vault_project_access WHERE project_id = ?1 AND enabled = 1)",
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
            "这个项目还没有获准取用密钥库：请用户在 ATM 窗口打开这个项目，把页面顶部的「密钥库」开关打开（一次就行，直到关掉）",
            None,
            details,
        ));
    }
    Ok(Place {
        id: project.id,
        code: project.code,
    })
}

/// Agent 在这个项目里存的、移动的条目：项目限定了范围、又没有授权它所在的分组时，单独选上它。
pub(super) fn select_for(
    tx: &Transaction<'_>,
    project_id: &str,
    item_id: &str,
) -> Result<(), DomainError> {
    tx.execute(
        "INSERT OR IGNORE INTO vault_project_items (project_id, item_id)
         SELECT a.project_id, i.id FROM vault_project_access a, vault_items i
         WHERE a.project_id = ?1 AND i.id = ?2 AND a.enabled = 1 AND a.scope = 'SELECTED'
           AND NOT EXISTS(SELECT 1 FROM vault_project_groups g
                          WHERE g.project_id = a.project_id AND g.grp = i.grp)",
        params![project_id, item_id],
    )
    .map(drop)
    .map_err(store_failed)
}

/// 整组改名或解散（`to` 是空的）之前：授权过 `from` 的项目照旧能用里面的条目。`to` 还没有条目时授权跟着改名；解散、
/// 并进已有的分组时换成逐条选中，不把 `to` 里原来的条目也开放出去。
fn carry_access(tx: &Transaction<'_>, from: &str, to: &str) -> rusqlite::Result<()> {
    let renamed = !to.is_empty()
        && !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM vault_items WHERE grp = ?1)",
            [to],
            |r| r.get::<_, bool>(0),
        )?;
    if renamed {
        tx.execute(
            "INSERT OR IGNORE INTO vault_project_groups (project_id, grp)
             SELECT project_id, ?2 FROM vault_project_groups WHERE grp = ?1",
            [from, to],
        )?;
    } else {
        tx.execute(
            "INSERT OR IGNORE INTO vault_project_items (project_id, item_id)
             SELECT g.project_id, i.id FROM vault_project_groups g JOIN vault_items i ON i.grp = g.grp
             WHERE g.grp = ?1 AND i.binary = 0
               AND NOT EXISTS(SELECT 1 FROM vault_project_groups t
                              WHERE t.project_id = g.project_id AND t.grp = ?2)",
            [from, to],
        )?;
    }
    tx.execute("DELETE FROM vault_project_groups WHERE grp = ?1", [from])
        .map(drop)
}

/// 一列字符串。
fn column(
    tx: &Transaction<'_>,
    sql: &str,
    p: impl rusqlite::Params,
) -> Result<Vec<String>, DomainError> {
    tx.prepare(sql)
        .and_then(|mut st| {
            st.query_map(p, |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .map_err(store_failed)
}

/// 这个项目能取用的那一条文本条目的 ID。
fn usable_id(
    tx: &Transaction<'_>,
    project_id: &str,
    name: &str,
) -> Result<Option<String>, DomainError> {
    tx.query_row(
        &format!(
            "SELECT i.id FROM vault_items i WHERE i.name = ?2 AND i.binary = 0 AND {IN_SCOPE}"
        ),
        params![project_id, name],
        |r| r.get(0),
    )
    .optional()
    .map_err(store_failed)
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
        "密钥库里已经有这个名字：要换掉旧值就加 --replace（这个项目要能取用它），否则换个名字",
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
    let names = names(tx, &place.id)?;
    Ok((place, names))
}

/// 这个项目能取用的文本条目（能放进环境变量的）：`(名字, 分组)`。
fn grouped_names(
    tx: &Transaction<'_>,
    project_id: &str,
) -> Result<Vec<(String, String)>, DomainError> {
    tx.prepare(&format!(
        "SELECT i.name, i.grp FROM vault_items i WHERE i.binary = 0 AND {IN_SCOPE} ORDER BY i.name"
    ))
    .and_then(|mut st| {
        st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()
    })
    .map_err(store_failed)
}

fn names(tx: &Transaction<'_>, project_id: &str) -> Result<Vec<String>, DomainError> {
    Ok(grouped_names(tx, project_id)?
        .into_iter()
        .map(|(name, _)| name)
        .collect())
}

/// 同名的条目没有开放给这个项目：不能换掉它。
fn not_open(name: &str, project: &str) -> DomainError {
    let mut details = vec![
        ("where", Allowed::word(ENTRY)),
        ("next_step", Allowed::word(capability::USER_NEXT_STEP)),
    ];
    details.extend(Allowed::item_name(name).map(|n| ("item", n)));
    details.extend(Allowed::project_code(project).map(|c| ("project", c)));
    allowed::error(
        ErrorCode::USER_AUTHORIZATION_REQUIRED,
        "用户没有把这一条开放给这个项目，不能换掉它：换个名字存，或者请用户在项目页的「密钥库」里选上它",
        None,
        details,
    )
}

/// 打开授权、换上范围。返回有没有变，与限定范围时选中的条目。
fn allow_project(
    tx: &Transaction<'_>,
    project_id: &str,
    scope: Scope,
    now: &str,
) -> Result<(bool, Vec<String>), DomainError> {
    let before: Option<(bool, String)> = tx
        .query_row(
            "SELECT enabled, scope FROM vault_project_access WHERE project_id = ?1",
            [project_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(store_failed)?;
    let had = column(
        tx,
        "SELECT item_id FROM vault_project_items WHERE project_id = ?1 ORDER BY item_id",
        [project_id],
    )?;
    let had_groups = column(
        tx,
        "SELECT grp FROM vault_project_groups WHERE project_id = ?1 ORDER BY grp",
        [project_id],
    )?;
    let (kind, want, want_groups) = match scope {
        Scope::Keep => match &before {
            Some((_, kind)) if kind == "SELECTED" => ("SELECTED", had.clone(), had_groups.clone()),
            _ => ("ALL", Vec::new(), Vec::new()),
        },
        Scope::All => ("ALL", Vec::new(), Vec::new()),
        Scope::Selected {
            mut items,
            mut groups,
        } => {
            for list in [&mut items, &mut groups] {
                list.sort();
                list.dedup();
            }
            ("SELECTED", items, groups)
        }
    };
    if before.is_some_and(|(enabled, scope)| enabled && scope == kind)
        && had == want
        && had_groups == want_groups
    {
        return Ok((false, Vec::new()));
    }
    tx.execute(
        "INSERT INTO vault_project_access (project_id, granted_at, enabled, scope) VALUES (?1, ?2, 1, ?3)
         ON CONFLICT(project_id) DO UPDATE SET granted_at = excluded.granted_at, enabled = 1, scope = excluded.scope",
        params![project_id, now, kind],
    )
    .map_err(store_failed)?;
    if had != want {
        tx.execute(
            "DELETE FROM vault_project_items WHERE project_id = ?1",
            [project_id],
        )
        .map_err(store_failed)?;
        for id in &want {
            let added = tx
                .execute(
                    "INSERT INTO vault_project_items (project_id, item_id)
                     SELECT ?1, id FROM vault_items WHERE id = ?2",
                    params![project_id, id],
                )
                .map_err(store_failed)?;
            if added == 0 {
                return Err(super::items::not_found());
            }
        }
    }
    if had_groups != want_groups {
        tx.execute(
            "DELETE FROM vault_project_groups WHERE project_id = ?1",
            [project_id],
        )
        .map_err(store_failed)?;
        for group in &want_groups {
            // 原来就授权了的，空着也留；新加的要真有这个分组。
            let added = tx
                .execute(
                    "INSERT INTO vault_project_groups (project_id, grp)
                     SELECT ?1, ?2 WHERE ?2 <> '' AND (?3 OR EXISTS(SELECT 1 FROM vault_items WHERE grp = ?2))",
                    params![project_id, group, had_groups.contains(group)],
                )
                .map_err(store_failed)?;
            if added == 0 {
                return Err(super::items::not_found());
            }
        }
    }
    Ok((true, want))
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
        "没有这个名字的文本条目，或者用户没有把它开放给这个项目",
        Some("NO_SUCH_SECRET"),
        details,
    )
}

impl Service {
    /// `GET /api/v1/vault/access`：授权过的项目 `[{projectId, code, name, grantedAt, enabled, scope, itemIds, groups}]`（在
    /// 垃圾箱里的不列）。关掉的也在（`enabled: false`），界面据此记得上次的范围。
    pub fn vault_project_access(&self, principal: &Principal) -> Result<Value, DomainError> {
        capability::require(principal, Capability::VaultRead)?;
        self.store()
            .read(|tx| {
                tx.prepare(
                    "SELECT p.id, p.code, p.name, a.granted_at, a.enabled, a.scope,
                            (SELECT json_group_array(s.item_id) FROM vault_project_items s
                              WHERE s.project_id = a.project_id),
                            (SELECT json_group_array(g.grp) FROM vault_project_groups g
                              WHERE g.project_id = a.project_id)
                     FROM vault_project_access a JOIN projects p ON p.id = a.project_id
                     WHERE p.lifecycle <> 'TRASHED' ORDER BY p.code",
                )
                .and_then(|mut st| {
                    st.query_map([], |r| {
                        let list = |n| -> rusqlite::Result<Value> {
                            Ok(serde_json::from_str(&r.get::<_, String>(n)?)
                                .unwrap_or_else(|_| json!([])))
                        };
                        Ok(json!({
                            "projectId": r.get::<_, String>(0)?,
                            "code": r.get::<_, String>(1)?,
                            "name": r.get::<_, String>(2)?,
                            "grantedAt": r.get::<_, String>(3)?,
                            "enabled": r.get::<_, bool>(4)?,
                            "scope": r.get::<_, String>(5)?,
                            "itemIds": list(6)?,
                            "groups": list(7)?,
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
                })
                .map(Value::Array)
                .map_err(store_failed)
            })
            .map_err(dom_read_error)
    }

    /// `PUT /api/v1/vault/access/:code`：授权一个项目（写明范围）或关掉（`None`，范围留着）。已经是这个状态时什么都不做。
    pub fn vault_set_project_access(
        &self,
        principal: &Principal,
        code: &str,
        allow: Option<Scope>,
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
                let (changed, action, items) = match allow {
                    Some(scope) => {
                        let (changed, items) = allow_project(tx, &project.id, scope, &now)?;
                        (changed, Action::ProjectAllow, items)
                    }
                    None => {
                        let n = tx
                            .execute(
                                "UPDATE vault_project_access SET enabled = 0
                                 WHERE project_id = ?1 AND enabled = 1",
                                [&project.id],
                            )
                            .map_err(store_failed)?;
                        (n > 0, Action::ProjectRevoke, Vec::new())
                    }
                };
                if changed {
                    audit::write_with(
                        tx,
                        who,
                        &now,
                        action,
                        &Extra {
                            item_ids: &items,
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

    /// `GET /api/v1/secrets`：这个项目能取用的名字与其中的分组 `{project, names, groups: {分组: [名字]}}`。
    pub fn vault_usable_names(
        &self,
        principal: &Principal,
        selector: ProjectSelector,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::VaultUse)?;
        let vault = self.vault()?.clone();
        self.store()
            .read(move |tx| {
                require_keys(tx, &vault, &vault.snapshot()?)?;
                let place = place(tx, &selector)?;
                let (mut names, mut groups) = (Vec::new(), BTreeMap::<String, Vec<String>>::new());
                for (name, group) in grouped_names(tx, &place.id)? {
                    if !group.is_empty() {
                        groups.entry(group).or_default().push(name.clone());
                    }
                    names.push(name);
                }
                Ok(json!({ "project": place.code, "names": names, "groups": groups }))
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

    /// `PUT /api/v1/vault/groups` 的整组写法 `{from, group}`：改名；`to` 是空的就解散，是已有的分组就并进去。授权过这个分组的
    /// 项目照旧能用里面的条目（[`carry_access`]）。返回移动的条数。
    pub fn vault_rename_group(
        &self,
        principal: &Principal,
        from: &str,
        to: &str,
    ) -> Result<usize, DomainError> {
        capability::require(principal, Capability::VaultWrite)?;
        let (from, target) = (check_group(from)?, check_group(to)?);
        self.group_items(
            principal,
            to,
            Box::new(move |tx| {
                let ids = column(
                    tx,
                    "SELECT id FROM vault_items WHERE grp = ?1 AND grp <> ''",
                    [&from],
                )?;
                if ids.is_empty() {
                    return Err(super::items::not_found());
                }
                if from != target {
                    carry_access(tx, &from, &target).map_err(store_failed)?;
                }
                Ok((Origin::default(), ids))
            }),
        )
    }

    /// `PUT /api/v1/secrets/group`：Agent 把它能取用的条目移到一个分组 `{group, moved}`（空的是移出分组）。
    pub fn vault_group_names(
        &self,
        principal: &Principal,
        selector: ProjectSelector,
        wanted: Vec<String>,
        group: String,
        agent_id: Option<String>,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::VaultUse)?;
        if wanted.is_empty() {
            return Err(allowed::error(
                ErrorCode::INVALID_ARGUMENT,
                "要写明移动哪些密钥",
                Some("SECRET_COUNT"),
                vec![("field", Allowed::word("names"))],
            ));
        }
        let agent_id = agent_id.filter(|a| audit::is_plain_id(a));
        let moved = self.group_items(
            principal,
            &group,
            Box::new(move |tx| {
                let place = place(tx, &selector)?;
                let mut ids = Vec::with_capacity(wanted.len());
                for name in &wanted {
                    match usable_id(tx, &place.id, name)? {
                        Some(id) => ids.push(id),
                        None => return Err(no_such_item(name, names(tx, &place.id)?)),
                    }
                }
                let origin = Origin {
                    project_id: Some(place.id),
                    agent_id,
                };
                Ok((origin, ids))
            }),
        )?;
        Ok(json!({ "group": group.trim(), "moved": moved }))
    }

    /// `POST /api/v1/secrets`：Agent 存一个文本条目 `{name, replaced}`（ATM-D-807）。回执与错误里都没有值。
    pub fn vault_store_item(
        &self,
        principal: &Principal,
        selector: ProjectSelector,
        secret: AgentSecret,
        agent_id: Option<String>,
    ) -> Result<Value, DomainError> {
        let AgentSecret {
            name,
            value,
            replace,
            group,
        } = secret;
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
                    group,
                    ..ItemPatch::default()
                };
                let wanted = name.clone();
                self.update_item(
                    principal,
                    &id,
                    patch,
                    Box::new(move |tx| {
                        let place = place(tx, &selector)?;
                        if usable_id(tx, &place.id, &wanted)?.is_none() {
                            return Err(not_open(&wanted, &place.code));
                        }
                        Ok(Origin {
                            project_id: Some(place.id),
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
                    group: group.unwrap_or_default(),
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
                    let Some(id) = usable_id(tx, &place.id, name)? else {
                        return Err(no_such_item(name, names(tx, &place.id)?));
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
