//! 条目的本机写入与列表（规格 §5.1 的 `LOCAL` 行、§6.1、§8.3 的条目路由）。
//!
//! 每次修改是一个写事务，顺序固定（§6.1）：
//! 1. 上限检查与用户路由的前置条件（`version` 相同）；写入防线检查名字与备注属于 WI-04，在这里接入；
//! 2. （E1）阶段 A 不分配 `vrev`；
//! 3. 旧值（若有）进 `vault_item_history`（原样复制那一行的密文：同一条目 ID、同一 `kind`、同一 `lk_ver`）；
//! 4. 写 `vault_items`（新值用 `K_local(lk_active)` 加密）；`version` = `vault_local.version_seq` 加一后的值；
//! 5. （E1）阶段 A 是空实现；
//! 6. 使用记录。

use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};

use super::allowed::{self, Allowed};
use atm_domain::principal::Principal;
use atm_domain::time::Timestamp;
use atm_vault::limits::{
    ENV_MAX, FILE_MAX, GROUP_MAX, HISTORY_KEEP_DAYS, ITEMS_LOCAL_MAX, NAME_MAX, NOTE_MAX,
};
use atm_vault::local::{Kind, Sealed, open_item, seal_item};
use atm_vault::secret::{SecretBytes, SecretText};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::audit::{self, Action, Extra, Outcome};
use super::hooks::{WriteChange, WriteKind};
use super::keys::{active_or_init, prepare_init, require_keys};
use super::{check_invariants, crypto_failed, random_failed, store_failed};
use crate::project::{dom_read_error, write_error};
use crate::write::Service;

/// `POST /items` 的输入。值只在这里与密文里。
#[derive(Debug)]
pub struct NewItem {
    pub name: String,
    pub kind: Kind,
    pub value: SecretBytes,
    /// 备注也只在密文里（ADR-020 §2.2）：和值一样清零。
    pub note: SecretText,
    /// `sync = true` 经 E1，阶段 A 拒绝（`INVALID_ARGUMENT`）。
    pub sync: bool,
    /// 分组名；空的是未分组。
    pub group: String,
}

/// `PATCH /items/:id` 的输入：没给的字段不变。
#[derive(Debug, Default)]
pub struct ItemPatch {
    pub version: i64,
    pub name: Option<String>,
    pub value: Option<SecretBytes>,
    pub note: Option<SecretText>,
    pub group: Option<String>,
}

/// 写入的结果（`{id, version}`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub id: String,
    pub version: i64,
}

fn invalid(field: &'static str, reason: &'static str) -> DomainError {
    allowed::error(
        ErrorCode::INVALID_ARGUMENT,
        "密钥库请求的参数不合格",
        Some(reason),
        vec![("field", Allowed::word(field))],
    )
}

fn too_large(field: &'static str) -> DomainError {
    allowed::error(
        ErrorCode::VAULT_ITEM_TOO_LARGE,
        "值或备注超过上限，或者格式不对",
        None,
        vec![("field", Allowed::word(field))],
    )
}

/// 条目名：1～`NAME_MAX` 个字符，`[A-Za-z0-9_.-]`（§1）。
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= NAME_MAX
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// 值与备注的上限（§1、§7.2）；返回 `binary`（`file` 值不是合法 UTF-8）。
pub(super) fn check_value(kind: Kind, value: &[u8]) -> Result<bool, DomainError> {
    match kind {
        Kind::Env => {
            if value.len() > ENV_MAX || value.contains(&0) || std::str::from_utf8(value).is_err() {
                return Err(too_large("value"));
            }
            Ok(false)
        }
        Kind::File => {
            if value.len() > FILE_MAX {
                return Err(too_large("value"));
            }
            Ok(std::str::from_utf8(value).is_err())
        }
    }
}

/// 分组名：去掉首尾空白，至多 `GROUP_MAX` 个字符，没有控制字符；空的是「未分组」。
pub fn group_name(raw: &str) -> Option<String> {
    let group = raw.trim();
    (group.chars().count() <= GROUP_MAX && !group.chars().any(char::is_control))
        .then(|| group.to_owned())
}

pub(super) fn check_group(raw: &str) -> Result<String, DomainError> {
    group_name(raw).ok_or_else(|| invalid("group", "GROUP_FORMAT"))
}

pub(super) fn check_note(note: &SecretText) -> Result<(), DomainError> {
    if note.len() > NOTE_MAX {
        return Err(too_large("note"));
    }
    Ok(())
}

pub(super) fn not_found() -> DomainError {
    allowed::error(ErrorCode::NOT_FOUND, "没有这个密钥条目", None, Vec::new())
}

pub(super) fn version_conflict() -> DomainError {
    allowed::error(
        ErrorCode::VERSION_CONFLICT,
        "这个条目已经在别处改过，请刷新后再试",
        None,
        Vec::new(),
    )
}

/// `version_seq + 1`，返回新值（§6.1「版本号」）。
pub(super) fn next_version(tx: &Transaction<'_>, now: &str) -> Result<i64, DomainError> {
    tx.query_row(
        "UPDATE vault_local SET version_seq = version_seq + 1, updated_at = ?1 WHERE singleton = 1
         RETURNING version_seq",
        [now],
        |r| r.get(0),
    )
    .map_err(store_failed)
}

pub(super) fn name_taken(
    tx: &Transaction<'_>,
    name: &str,
    except: Option<&str>,
) -> Result<bool, DomainError> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM vault_items WHERE name = ?1 AND id IS NOT ?2)",
        params![name, except],
        |r| r.get(0),
    )
    .map_err(store_failed)
}

fn expires(now: &str) -> String {
    let at = Timestamp::parse(now).map_or(0, |t| t.0);
    Timestamp(at + i64::from(HISTORY_KEEP_DAYS) * 86_400_000).to_string()
}

/// 当前行（第 3 步要复制进历史的那一份）。
pub(super) struct Current {
    pub(super) name: String,
    pub(super) kind: Kind,
    pub(super) lk_ver: u32,
    pub(super) version: i64,
    pub(super) sealed: Sealed,
}

pub(super) fn current(tx: &Transaction<'_>, id: &str) -> Result<Option<Current>, DomainError> {
    let row = tx
        .query_row(
            "SELECT name, kind, lk_ver, version, nonce, cipher FROM vault_items WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u32>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                    r.get::<_, Vec<u8>>(5)?,
                ))
            },
        )
        .optional()
        .map_err(store_failed)?;
    row.map(|(name, kind, lk_ver, version, nonce, cipher)| {
        Ok(Current {
            name,
            kind: Kind::parse(&kind).ok_or_else(crypto_failed)?,
            lk_ver,
            version,
            sealed: Sealed { nonce, cipher },
        })
    })
    .transpose()
}

/// 第 3 步：旧值原样进历史（阶段 A：`vrev`、`source_site` 为 NULL，原因只有 OVERWRITTEN / DELETED，E7）。
pub(super) fn to_history(
    tx: &Transaction<'_>,
    id: &str,
    old: &Current,
    reason: &'static str,
    now: &str,
) -> Result<(), DomainError> {
    let hid = atm_store::events::ulid(tx).map_err(store_failed)?;
    tx.execute(
        "INSERT INTO vault_item_history (id, item_id, name, kind, vrev, reason, source_site, lk_ver, nonce, cipher,
                                         bytes, pinned, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, NULL, ?6, ?7, ?8, ?9, 0, ?10, ?11)",
        params![
            hid,
            id,
            old.name,
            old.kind.as_str(),
            reason,
            old.lk_ver,
            old.sealed.nonce,
            old.sealed.cipher,
            old.sealed.cipher.len() as i64,
            now,
            expires(now)
        ],
    )
    .map_err(store_failed)?;
    Ok(())
}

/// 事务外能判定的输入问题（§6.1 第 1 步，在任何副作用之前）。
fn admit_new(item: &NewItem) -> Result<bool, DomainError> {
    if item.sync {
        // 同步属于第 II 部分（E1）：阶段 A 拒绝。
        return Err(invalid("sync", "SYNC_UNAVAILABLE"));
    }
    if !valid_name(&item.name) {
        return Err(invalid("name", "NAME_FORMAT"));
    }
    check_note(&item.note)?;
    check_value(item.kind, item.value.expose_secret())
}

/// 写入是谁、在哪个项目里发起的。用户在界面里写入时是空的。
#[derive(Default)]
pub(super) struct Origin {
    pub(super) project_id: Option<String>,
    pub(super) agent_id: Option<String>,
}

/// 写事务里核对发起方（[`Origin`]）：不准写就返回错误，事务回滚。
type Admit = Box<dyn FnOnce(&Transaction<'_>) -> Result<Origin, DomainError> + Send>;

/// 移动分组时给出条目：事务里核对发起方，返回它与条目 ID。
pub(super) type Pick =
    Box<dyn FnOnce(&Transaction<'_>) -> Result<(Origin, Vec<String>), DomainError> + Send>;

/// 用户在界面里写入：没有项目与 Agent。
fn by_user() -> Admit {
    Box::new(|_| Ok(Origin::default()))
}

/// 事务收尾：E1、使用记录、I6 / E7。
pub(super) fn finish(
    tx: &Transaction<'_>,
    hooks: &dyn super::hooks::SyncHooks,
    change: WriteChange,
    action: Action,
    who: &'static str,
    now: &str,
) -> Result<(), DomainError> {
    finish_by(tx, hooks, change, action, who, now, &Origin::default())
}

fn finish_by(
    tx: &Transaction<'_>,
    hooks: &dyn super::hooks::SyncHooks,
    change: WriteChange,
    action: Action,
    who: &'static str,
    now: &str,
    origin: &Origin,
) -> Result<(), DomainError> {
    // 第 2、5 步（E1）：阶段 A 是空实现。
    hooks.sync_on_write(tx, &change)?;
    audit::write_with(
        tx,
        who,
        now,
        action,
        &Extra {
            item_ids: std::slice::from_ref(&change.item_id),
            project_id: origin.project_id.as_deref(),
            agent_id: origin.agent_id.as_deref(),
            ..Extra::default()
        },
        Outcome::Ok,
    )
    .map_err(store_failed)?;
    check_invariants(tx, hooks.phase_b())
}

impl Service {
    /// `POST /api/v1/vault/items`：新建一个本机条目（§5.1「无 → LOCAL」）。
    pub fn vault_create_item(
        &self,
        principal: &Principal,
        item: NewItem,
    ) -> Result<Written, DomainError> {
        capability::require(principal, Capability::VaultWrite)?;
        self.create_item(principal, item, by_user())
    }

    /// 新建的实现；能不能写由调用方先核对（能力）与 `admit`（事务里）。
    pub(super) fn create_item(
        &self,
        principal: &Principal,
        item: NewItem,
        admit: Admit,
    ) -> Result<Written, DomainError> {
        let result = (move || {
            let binary = admit_new(&item)?;
            let group = check_group(&item.group)?;
            let vault = self.vault()?.clone();
            let _serial = vault.serialize();
            let v = vault.clone();
            let init = prepare_init(self, &vault)?;
            let keys = vault.snapshot()?;
            let hooks = vault.hooks();
            let who = audit::principal_kind(principal);
            let now = self.vault_now();
            self.store()
            .write(move |tx| {
                require_keys(tx, &v, &keys)?;
                let origin = admit(tx)?;
                let lk_ver = active_or_init(tx, init, &now)?;
                let lk = keys.get(lk_ver)?;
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
                if name_taken(tx, &item.name, None)? {
                    return Err(taken(&item.name));
                }
                let id = atm_store::events::ulid(tx).map_err(store_failed)?;
                let sealed = seal_item(lk, &id, lk_ver, item.kind, item.value.expose_secret(), item.note.expose_secret())
                    .map_err(|_| random_failed())?;
                let version = next_version(tx, &now)?;
                tx.execute(
                    "INSERT INTO vault_items (id, name, kind, size, binary, mode, vrev, lk_ver, nonce, cipher, version,
                                              created_at, updated_at, grp)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'LOCAL', NULL, ?6, ?7, ?8, ?9, ?10, ?10, ?11)",
                    params![
                        id,
                        item.name,
                        item.kind.as_str(),
                        item.value.len() as i64,
                        i64::from(binary),
                        lk_ver,
                        sealed.nonce,
                        sealed.cipher,
                        version,
                        now,
                        group
                    ],
                )
                .map_err(store_failed)?;
                // Agent 存的：它的项目限定了范围时，这一条也放进去（值本来就是它给的）。
                if let Some(project) = &origin.project_id {
                    super::access::select_for(tx, project, &id)?;
                }
                let change = WriteChange { item_id: id.clone(), kind: WriteKind::Create };
                finish_by(tx, hooks.as_ref(), change, Action::ItemCreate, who, &now, &origin)?;
                Ok(Written { id, version })
            })
            .map_err(write_error)
        })();
        self.vault_refusal_audit(principal, Action::ItemCreate, None, result)
    }

    /// `PATCH /api/v1/vault/items/:id`：改值、改名、改备注（§5.1「LOCAL → LOCAL」，旧值进历史 OVERWRITTEN）。
    pub fn vault_update_item(
        &self,
        principal: &Principal,
        id: &str,
        patch: ItemPatch,
    ) -> Result<Written, DomainError> {
        capability::require(principal, Capability::VaultWrite)?;
        // 只换分组不是改内容：不产生新版本与历史（评审 r2 R2-1）。
        if let ItemPatch {
            version,
            name: None,
            value: None,
            note: None,
            group: Some(group),
        } = &patch
        {
            self.vault_group_items(principal, vec![id.to_owned()], group)?;
            return Ok(Written {
                id: id.to_owned(),
                version: *version,
            });
        }
        self.update_item(principal, id, patch, by_user())
    }

    /// 修改的实现；能不能写由调用方先核对（能力）与 `admit`（事务里）。
    pub(super) fn update_item(
        &self,
        principal: &Principal,
        id: &str,
        patch: ItemPatch,
        admit: Admit,
    ) -> Result<Written, DomainError> {
        let result = (move || {
            if let Some(name) = &patch.name
                && !valid_name(name)
            {
                return Err(invalid("name", "NAME_FORMAT"));
            }
            if let Some(note) = &patch.note {
                check_note(note)?;
            }
            let group = patch.group.as_deref().map(check_group).transpose()?;
            let vault = self.vault()?.clone();
            let _serial = vault.serialize();
            let v = vault.clone();
            let keys = vault.snapshot()?;
            let hooks = vault.hooks();
            let who = audit::principal_kind(principal);
            let now = self.vault_now();
            let id = id.to_owned();
            self.store()
            .write(move |tx| {
                require_keys(tx, &v, &keys)?;
                let origin = admit(tx)?;
                let old = current(tx, &id)?.ok_or_else(not_found)?;
                if old.version != patch.version {
                    return Err(version_conflict());
                }
                let lk_ver = super::lk_active(tx)?.ok_or_else(crypto_failed)?;
                let lk = keys.get(lk_ver)?;
                let plain = open_item(keys.get(old.lk_ver)?, &id, old.lk_ver, old.kind, &old.sealed)
                    .map_err(|_| crypto_failed())?;
                let value = patch.value.as_ref().unwrap_or(&plain.value);
                let binary = check_value(old.kind, value.expose_secret())?;
                let note = patch.note.as_ref().unwrap_or(&plain.note).expose_secret();
                let name = patch.name.as_deref().unwrap_or(&old.name);
                if name != old.name && name_taken(tx, name, Some(&id))? {
                    return Err(taken(name));
                }
                to_history(tx, &id, &old, "OVERWRITTEN", &now)?;
                let sealed = seal_item(lk, &id, lk_ver, old.kind, value.expose_secret(), note)
                    .map_err(|_| random_failed())?;
                let version = next_version(tx, &now)?;
                tx.execute(
                    "UPDATE vault_items SET name = ?1, size = ?2, binary = ?3, lk_ver = ?4, nonce = ?5, cipher = ?6,
                                            version = ?7, updated_at = ?8, grp = coalesce(?10, grp)
                     WHERE id = ?9",
                    params![
                        name,
                        value.len() as i64,
                        i64::from(binary),
                        lk_ver,
                        sealed.nonce,
                        sealed.cipher,
                        version,
                        now,
                        id,
                        group
                    ],
                )
                .map_err(store_failed)?;
                // Agent 换了分组：它自己的项目照旧能用。
                if let Some(project) = &origin.project_id {
                    super::access::select_for(tx, project, &id)?;
                }
                let change = WriteChange { item_id: id.clone(), kind: WriteKind::Update };
                finish_by(tx, hooks.as_ref(), change, Action::ItemUpdate, who, &now, &origin)?;
                Ok(Written { id, version })
            })
            .map_err(write_error)
        })();
        self.vault_refusal_audit(principal, Action::ItemUpdate, Some(id), result)
    }

    /// `DELETE /api/v1/vault/items/:id?version`：删除（§5.1「LOCAL → 无」，值进历史 DELETED）。
    pub fn vault_delete_item(
        &self,
        principal: &Principal,
        id: &str,
        version: i64,
    ) -> Result<(), DomainError> {
        capability::require(principal, Capability::VaultWrite)?;
        let result = (move || {
            let vault = self.vault()?.clone();
            let _serial = vault.serialize();
            let v = vault.clone();
            let keys = vault.snapshot()?;
            let hooks = vault.hooks();
            let who = audit::principal_kind(principal);
            let now = self.vault_now();
            let id = id.to_owned();
            self.store()
                .write(move |tx| {
                    require_keys(tx, &v, &keys)?;
                    let old = current(tx, &id)?.ok_or_else(not_found)?;
                    if old.version != version {
                        return Err(version_conflict());
                    }
                    to_history(tx, &id, &old, "DELETED", &now)?;
                    tx.execute("DELETE FROM vault_items WHERE id = ?1", [&id])
                        .map_err(store_failed)?;
                    // 删除放出了名字与容量：推进 version_seq，先放着的同步版本（同名占用、条目数已满）据此重试
                    // （上云，ATM-D-797）。
                    next_version(tx, &now)?;
                    let change = WriteChange {
                        item_id: id,
                        kind: WriteKind::Delete,
                    };
                    finish(tx, hooks.as_ref(), change, Action::ItemDelete, who, &now)
                })
                .map_err(write_error)
        })();
        self.vault_refusal_audit(principal, Action::ItemDelete, Some(id), result)
    }

    /// `PUT /api/v1/vault/groups`：把条目移到一个分组（空的是移出分组）。整组改名、解散是 [`Service::vault_rename_group`]。
    pub fn vault_group_items(
        &self,
        principal: &Principal,
        ids: Vec<String>,
        group: &str,
    ) -> Result<usize, DomainError> {
        capability::require(principal, Capability::VaultWrite)?;
        self.group_items(
            principal,
            group,
            Box::new(move |_| Ok((Origin::default(), ids))),
        )
    }

    /// 移动分组的实现；`pick` 在写事务里核对发起方并给出条目。只改本机这一列：不动值、版本号与历史，也不同步——条目按整条取较新，为分组生成新版本会让没改过的旧值盖过另一台电脑的新值（评审 r1 R1-1）。
    /// 授权了分组的项目随之能用或不能用；Agent 移动的，它自己的项目照旧能用。返回真正换了组的条数。
    pub(super) fn group_items(
        &self,
        principal: &Principal,
        group: &str,
        pick: Pick,
    ) -> Result<usize, DomainError> {
        let group = check_group(group)?;
        let vault = self.vault()?.clone();
        let _serial = vault.serialize();
        let v = vault.clone();
        let keys = vault.snapshot()?;
        let who = audit::principal_kind(principal);
        let now = self.vault_now();
        self.store()
            .write(move |tx| {
                require_keys(tx, &v, &keys)?;
                let (origin, ids) = pick(tx)?;
                let mut moved = Vec::new();
                for id in ids {
                    let old: String = tx
                        .query_row("SELECT grp FROM vault_items WHERE id = ?1", [&id], |r| {
                            r.get(0)
                        })
                        .optional()
                        .map_err(store_failed)?
                        .ok_or_else(not_found)?;
                    if old == group {
                        continue;
                    }
                    tx.execute(
                        "UPDATE vault_items SET grp = ?2 WHERE id = ?1",
                        params![id, group],
                    )
                    .map_err(store_failed)?;
                    if let Some(project) = &origin.project_id {
                        super::access::select_for(tx, project, &id)?;
                    }
                    moved.push(id);
                }
                if !moved.is_empty() {
                    audit::write_with(
                        tx,
                        who,
                        &now,
                        Action::ItemUpdate,
                        &Extra {
                            item_ids: &moved,
                            project_id: origin.project_id.as_deref(),
                            agent_id: origin.agent_id.as_deref(),
                            ..Extra::default()
                        },
                        Outcome::Ok,
                    )
                    .map_err(store_failed)?;
                }
                Ok(moved.len())
            })
            .map_err(write_error)
    }

    /// `GET /api/v1/vault/items`：条目列表（不解密）。`state` 是 `LOCAL` 或 `SYNCED`（上云，ATM-D-797）；
    /// `syncedFrom` 是这一版来自的另一台电脑的名字（本机写的为 `null`）；`pending` 是这一版还没传上去（评审 R1-5）。
    pub fn vault_list_items(&self, principal: &Principal) -> Result<Vec<Value>, DomainError> {
        capability::require(principal, Capability::VaultRead)?;
        let vault = self.vault()?.clone();
        let keys = vault.snapshot()?;
        self.store()
            .read(move |tx| {
                require_keys(tx, &vault, &keys)?;
                let mut st = tx
                    .prepare(
                        "SELECT i.id, i.name, i.kind, i.size, i.binary, i.mode, i.version, i.updated_at,
                                i.last_used_at, s.origin, s.pending, nullif(i.grp, '')
                         FROM vault_items i LEFT JOIN vault_sync s ON s.item_id = i.id AND i.mode = 'SYNCED'
                         ORDER BY i.name, i.id",
                    )
                    .map_err(store_failed)?;
                st.query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "kind": r.get::<_, String>(2)?,
                        "size": r.get::<_, i64>(3)?,
                        "binary": r.get::<_, i64>(4)? != 0,
                        "state": r.get::<_, String>(5)?,
                        "version": r.get::<_, i64>(6)?,
                        "updatedAt": r.get::<_, String>(7)?,
                        "lastUsedAt": r.get::<_, Option<String>>(8)?,
                        "syncedFrom": r.get::<_, Option<String>>(9)?,
                        "pending": r.get::<_, Option<i64>>(10)?.unwrap_or(0) != 0,
                        "group": r.get::<_, Option<String>>(11)?,
                    }))
                })
                .map_err(store_failed)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(store_failed)
            })
            .map_err(dom_read_error)
    }

    /// `GET /api/v1/vault/items/:id/history`：`[{historyId, reason, vrev, sourceSite, createdAt}]`
    /// （`vrev`、`sourceSite` 阶段 A 恒为 `null`，E7、E9）。
    pub fn vault_item_history(
        &self,
        principal: &Principal,
        id: &str,
    ) -> Result<Vec<Value>, DomainError> {
        capability::require(principal, Capability::VaultRead)?;
        let vault = self.vault()?.clone();
        let keys = vault.snapshot()?;
        let id = id.to_owned();
        self.store()
            .read(move |tx| {
                require_keys(tx, &vault, &keys)?;
                // 同一毫秒里的两次按写入次序分先后：id 里同一毫秒的部分是随机的。
                let mut st = tx
                    .prepare(
                        "SELECT id, reason, vrev, source_site, created_at FROM vault_item_history
                         WHERE item_id = ?1 ORDER BY created_at DESC, rowid DESC",
                    )
                    .map_err(store_failed)?;
                st.query_map([&id], |r| {
                    Ok(json!({
                        "historyId": r.get::<_, String>(0)?,
                        "reason": r.get::<_, String>(1)?,
                        "vrev": r.get::<_, Option<String>>(2)?,
                        "sourceSite": r.get::<_, Option<i64>>(3)?,
                        "createdAt": r.get::<_, String>(4)?,
                    }))
                })
                .map_err(store_failed)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(store_failed)
            })
            .map_err(dom_read_error)
    }
}

pub(super) fn taken(name: &str) -> DomainError {
    // 走到这里的名字都校验过（`valid_name`）；校验不过的不进 details。
    let details = Allowed::item_name(name)
        .map(|n| vec![("item", n)])
        .unwrap_or_default();
    allowed::error(
        ErrorCode::VAULT_NAME_TAKEN,
        "已经有同名的条目",
        None,
        details,
    )
}
