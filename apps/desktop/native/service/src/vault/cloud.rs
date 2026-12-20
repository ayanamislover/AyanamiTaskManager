//! 密钥库经电脑同步通道上云的服务层（用户决定 ATM-D-797 的最小实现；规格 `docs/secrets-vault.md` §12）。
//!
//! 本机在机器空间里（`sync_space.state = 'ACTIVE'`）时，密钥库整体在同步：
//!
//! ```text
//! 本机写入（E1）  同一事务：分配 vrev（机器空间的 HLC 公共入口 + site）→ vault_sync 记「待传」→ 条目标 SYNCED
//!                 本机不在空间里：这一条回到 LOCAL、去掉它的同步行（从未开过同步的库里两句都不改任何行）
//! 补齐            开启、加入之前就有的条目，第一轮分配 vrev、标待传
//! 上传            LK 解开 → VK 加密（`atm_vault::sync`），只把 VK 密文交给连接器；写成后清「待传」
//! 接收            VK 解开 → 校验 → LK 加密落库（条目 SYNCED、vrev 取对方的）。取较新：对方的 vrev 不比本机新就不动；
//!                 本机还没传上去的那一版被盖掉时进历史 RECONCILE（冲突记录，LK 密文），否则 OVERWRITTEN / DELETED
//! ```
//!
//! `vault_sync` 只有条目 ID、版本号、是否删除、是否待传、来自哪台电脑——没有值，也没有密文。VK 由连接器从空间密钥
//! 派生后逐次传进来，这里不保存。不写事件、不进全局流（与本机写入相同，§3.3）。错误只经 [`super::allowed`]，不带值。
//!
//! 不变量 S1（每个写事务末尾，[`super::check_invariants`]）：条目 `SYNCED` ⇔ 有一行未删除、vrev 相同的 `vault_sync`；
//! 标了删除的同步行没有条目；未删除的同步行一定有条目。

use atm_domain::error::DomainError;
use atm_sync_protocol::desk::ids::Hlc;
use atm_vault::limits::ITEMS_LOCAL_MAX;
use atm_vault::local::{open_item, seal_item};
use atm_vault::secret::Key32;
use atm_vault::sync::{SyncSlot, open_sync, seal_sync};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

pub use atm_vault::local::{Kind, Sealed};

use super::hooks::{SyncHooks, WriteChange, WriteKind};
use super::items::{
    check_note, check_value, current, group_name, name_taken, next_version, to_history, valid_name,
};
use super::keys::{active_or_init, prepare_init, require_keys};
use super::lk_active;
use super::{check_invariants, crypto_failed, random_failed, store_failed};
use crate::project::{dom_read_error, write_error};
use crate::write::Service;

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";

/// 状态接口里的「密钥库在同步」（E11）。
pub const SYNC_ON: &str = "VAULT_SYNC_ON";

/// vrev：16 位小写 hex 的 HLC + `-` + 4 位十进制 site。定长，字符串比较就是先比 HLC、再比 site。
pub fn is_vrev(s: &str) -> bool {
    atm_sync_protocol::desk::keys::is_vault_vrev(s)
}

/// 正式的接触点实现：E1、E11 接上电脑同步通道，其余同阶段 A。
#[derive(Clone, Copy, Debug, Default)]
pub struct DeskLink;

impl SyncHooks for DeskLink {
    fn sync_on_write(&self, tx: &Transaction<'_>, change: &WriteChange) -> Result<(), DomainError> {
        on_write(tx, change)
    }

    fn sync_status(&self, tx: &Transaction<'_>) -> Result<Vec<&'static str>, DomainError> {
        Ok(if desk_site(tx)?.is_some() {
            vec![SYNC_ON]
        } else {
            Vec::new()
        })
    }
}

/// 本机在空间里、状态 ACTIVE 时的 site。
fn desk_site(tx: &Transaction<'_>) -> Result<Option<u16>, DomainError> {
    tx.query_row(
        "SELECT site FROM sync_space WHERE singleton = 1 AND state = 'ACTIVE'",
        [],
        |r| r.get::<_, u16>(0),
    )
    .optional()
    .map_err(store_failed)
}

fn new_vrev(tx: &Transaction<'_>, site: u16) -> Result<String, DomainError> {
    let hlc = atm_store::sync::clock::tx_hlc(tx)
        .map_err(store_failed)?
        .ok_or_else(|| store_failed("no sync_space row"))?;
    Ok(format!("{hlc}-{site:04}"))
}

fn upsert(
    tx: &Transaction<'_>,
    id: &str,
    vrev: &str,
    deleted: bool,
    pending: bool,
    origin: Option<&str>,
) -> Result<(), DomainError> {
    tx.execute(
        &format!(
            "INSERT INTO vault_sync (item_id, vrev, deleted, pending, origin, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, {NOW})
             ON CONFLICT (item_id) DO UPDATE SET vrev = excluded.vrev, deleted = excluded.deleted,
                 pending = excluded.pending, origin = excluded.origin, updated_at = excluded.updated_at"
        ),
        params![id, vrev, deleted, pending, origin],
    )
    .map_err(store_failed)?;
    Ok(())
}

/// E1。
fn on_write(tx: &Transaction<'_>, change: &WriteChange) -> Result<(), DomainError> {
    let id = change.item_id.as_str();
    let Some(site) = desk_site(tx)? else {
        // 不在空间里（从未开过、或退出之后）：这一条回到只在本机。从未开过同步的库里两句都不改任何行。
        tx.execute(
            "UPDATE vault_items SET mode = 'LOCAL', vrev = NULL WHERE id = ?1 AND mode <> 'LOCAL'",
            [id],
        )
        .map_err(store_failed)?;
        tx.execute("DELETE FROM vault_sync WHERE item_id = ?1", [id])
            .map_err(store_failed)?;
        return Ok(());
    };
    mark(tx, id, site, change.kind == WriteKind::Delete)
}

/// 本机的一个新版本：分配 vrev、标待传；没删除的条目标 SYNCED。
fn mark(tx: &Transaction<'_>, id: &str, site: u16, deleted: bool) -> Result<(), DomainError> {
    let vrev = new_vrev(tx, site)?;
    upsert(tx, id, &vrev, deleted, true, None)?;
    if !deleted {
        tx.execute(
            "UPDATE vault_items SET mode = 'SYNCED', vrev = ?2 WHERE id = ?1",
            params![id, vrev],
        )
        .map_err(store_failed)?;
    }
    Ok(())
}

/// 不变量 S1。
pub(super) fn consistent(tx: &Transaction<'_>) -> Result<bool, DomainError> {
    let bad: i64 = tx
        .query_row(
            "SELECT (SELECT count(*) FROM vault_items i
                      WHERE (i.mode = 'SYNCED') <> EXISTS (SELECT 1 FROM vault_sync s
                             WHERE s.item_id = i.id AND s.deleted = 0 AND s.vrev = i.vrev))
                  + (SELECT count(*) FROM vault_sync s
                      WHERE (s.deleted = 1) = EXISTS (SELECT 1 FROM vault_items i WHERE i.id = s.item_id))",
            [],
            |r| r.get(0),
        )
        .map_err(store_failed)?;
    Ok(bad == 0)
}

/// 一个版本的内容：名字、类型与 VK 密文。
#[derive(Debug, Clone)]
pub struct Body {
    pub name: String,
    pub kind: Kind,
    /// 分组（空的是未分组）。3.6 的电脑不写这一项：`None`，本机的分组不动。
    pub group: Option<String>,
    pub sealed: Sealed,
}

/// 上传时交给连接器的一个版本：`None` 是删除。
pub type Outgoing = Option<Body>;

/// 从云端读到的一个版本（连接器已经核对过它属于这个空间、`id` 与对象键相符）。
#[derive(Debug, Clone)]
pub struct Incoming {
    pub item_id: String,
    pub vrev: String,
    /// 对方写进对象的本机名（显示「来自哪台电脑」）。
    pub origin: String,
    /// `None` 是删除。
    pub body: Option<Body>,
}

/// 接收一个版本的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Applied,
    /// 本机已有同样新或更新的版本（或本机已不在空间里）。
    Stale,
    /// 这次落不了库（同名占用、条目数已满），本机的密钥库再有改动时重试。
    Held,
    /// 解不开或内容不合格：不改本机。
    Rejected,
}

/// 本机同步记账的快照（连接器比较版本用）。
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// `(条目 ID, vrev)`。
    pub versions: Vec<(String, String)>,
    /// `vault_local.version_seq`：本机密钥库的任何改动都会推进它。
    pub seq: i64,
}

impl Service {
    /// 密钥库接上了、可用。连接器据此决定这一轮做不做密钥库的部分（不可用时一个请求都不发）。
    pub fn vault_cloud_ready(&self) -> bool {
        self.vault().is_ok()
    }

    /// 补齐：本机在空间里时，还没有同步行的条目（开启、加入之前就有的）分配 vrev、标待传。返回补上的条数。
    pub fn vault_cloud_adopt(&self) -> Result<usize, DomainError> {
        let vault = self.vault()?.clone();
        let _serial = vault.serialize();
        let phase_b = vault.hooks().phase_b();
        self.store()
            .write(move |tx| {
                let Some(site) = desk_site(tx)? else {
                    return Ok(0);
                };
                let ids: Vec<String> = tx
                    .prepare(
                        "SELECT id FROM vault_items WHERE id NOT IN (SELECT item_id FROM vault_sync) ORDER BY id",
                    )
                    .and_then(|mut st| st.query_map([], |r| r.get(0))?.collect())
                    .map_err(store_failed)?;
                for id in &ids {
                    mark(tx, id, site, false)?;
                }
                if !ids.is_empty() {
                    check_invariants(tx, phase_b)?;
                }
                Ok(ids.len())
            })
            .map_err(write_error)
    }

    /// 待传的 `(条目 ID, vrev)`，先改的先传。
    pub fn vault_cloud_pending(&self) -> Result<Vec<(String, String)>, DomainError> {
        self.vault()?;
        self.store()
            .read(|tx| {
                tx.prepare(
                    "SELECT item_id, vrev FROM vault_sync WHERE pending = 1 ORDER BY updated_at, item_id",
                )
                .and_then(|mut st| {
                    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .map_err(store_failed)
            })
            .map_err(dom_read_error)
    }

    /// 一个待传版本的 VK 密文（`Some(None)` 是删除）。这一版已经不是待传（又改过、已传）时为 `None`。
    pub fn vault_cloud_seal(
        &self,
        vk: &[u8; 32],
        space_id: &str,
        item_id: &str,
        vrev: &str,
    ) -> Result<Option<Outgoing>, DomainError> {
        let vault = self.vault()?.clone();
        let keys = vault.snapshot()?;
        let vk = Key32::from_bytes(*vk);
        self.store()
            .read(|tx| {
                require_keys(tx, &vault, &keys)?;
                let deleted: Option<bool> = tx
                    .query_row(
                        "SELECT deleted FROM vault_sync WHERE item_id = ?1 AND vrev = ?2 AND pending = 1",
                        params![item_id, vrev],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(store_failed)?;
                match deleted {
                    None => Ok(None),
                    Some(true) => Ok(Some(None)),
                    Some(false) => {
                        let old = current(tx, item_id)?.ok_or_else(crypto_failed)?;
                        let plain = open_item(keys.get(old.lk_ver)?, item_id, old.lk_ver, old.kind, &old.sealed)
                            .map_err(|_| crypto_failed())?;
                        let slot = SyncSlot {
                            space_id,
                            item_id,
                            vrev,
                            kind: old.kind,
                        };
                        let sealed = seal_sync(&vk, slot, &plain).map_err(|_| random_failed())?;
                        Ok(Some(Some(Body {
                            name: old.name,
                            kind: old.kind,
                            group: Some(old.group),
                            sealed,
                        })))
                    }
                }
            })
            .map_err(dom_read_error)
    }

    /// 一个版本传上去了：清「待传」（这期间又改过的不动）。
    pub fn vault_cloud_uploaded(&self, item_id: &str, vrev: &str) -> Result<(), DomainError> {
        let (id, vrev) = (item_id.to_owned(), vrev.to_owned());
        self.store()
            .write(move |tx| {
                tx.execute(
                    "UPDATE vault_sync SET pending = 0 WHERE item_id = ?1 AND vrev = ?2 AND pending = 1",
                    params![id, vrev],
                )
                .map(|_| ())
                .map_err(store_failed)
            })
            .map_err(write_error)
    }

    /// 本机每个同步条目的当前版本，与 `version_seq`。
    pub fn vault_cloud_known(&self) -> Result<Known, DomainError> {
        self.vault()?;
        self.store()
            .read(|tx| {
                let versions = tx
                    .prepare("SELECT item_id, vrev FROM vault_sync ORDER BY item_id")
                    .and_then(|mut st| {
                        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                            .collect::<rusqlite::Result<Vec<_>>>()
                    })
                    .map_err(store_failed)?;
                let seq = tx
                    .query_row(
                        "SELECT version_seq FROM vault_local WHERE singleton = 1",
                        [],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(store_failed)?
                    .unwrap_or(0);
                Ok(Known { versions, seq })
            })
            .map_err(dom_read_error)
    }

    /// 接收一个版本（一个写事务；解密与重新加密在事务外做好，见 [`prepare`]）。取较新；本机还没传上去的那一版被盖掉时进历史 RECONCILE。
    pub fn vault_cloud_apply(
        &self,
        vk: &[u8; 32],
        space_id: &str,
        incoming: Incoming,
    ) -> Result<Applied, DomainError> {
        if !is_vrev(&incoming.vrev) || incoming.item_id.is_empty() {
            return Ok(Applied::Rejected);
        }
        let Ok(hlc) = Hlc::parse(&incoming.vrev[..16]) else {
            return Ok(Applied::Rejected);
        };
        let vault = self.vault()?.clone();
        let _serial = vault.serialize();
        // 要落值时先确保有在用的 LK（这台电脑可能还没写过条目，§3.2 第 1 步）。
        let init = match incoming.body {
            Some(_) => prepare_init(self, &vault)?,
            None => None,
        };
        let keys = vault.snapshot()?;
        let v = vault.clone();
        let vk = Key32::from_bytes(*vk);
        let space_id = space_id.to_owned();
        let now = self.vault_now();
        // 解密、校验与用本机 LK 重新加密都放在写事务外面：一个 2 MiB 的条目在调试构建里要几百毫秒，放在里面会
        // 撞上存储层的写事务预算被回滚（OverBudget），这一轮就无声地收不到它。事务里只用结果；加密时用的 LK
        // 版本到了事务里若已不是在用的那把（期间换过 LK），就在事务里按新版本重新加密。
        let prepared: Option<Result<Prepared, ()>> = match &incoming.body {
            None => None,
            Some(body) => Some(prepare(
                &vk,
                SyncSlot {
                    space_id: &space_id,
                    item_id: &incoming.item_id,
                    vrev: &incoming.vrev,
                    kind: body.kind,
                },
                &body.sealed,
                &keys,
                self.store()
                    .read(lk_active)
                    .map_err(dom_read_error)?
                    .or(init),
            )),
        };
        self.store()
            .write(move |tx| {
                require_keys(tx, &v, &keys)?;
                if desk_site(tx)?.is_none() {
                    return Ok(Applied::Stale);
                }
                let id = incoming.item_id.as_str();
                let local: Option<(String, bool)> = tx
                    .query_row(
                        "SELECT vrev, pending FROM vault_sync WHERE item_id = ?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(store_failed)?;
                if local.as_ref().is_some_and(|(vrev, _)| *vrev >= incoming.vrev) {
                    return Ok(Applied::Stale);
                }
                // 本机这一版还没传上去就被盖掉：冲突，旧值进历史 RECONCILE。
                let conflict = local.as_ref().is_some_and(|(_, pending)| *pending);
                let old = current(tx, id)?;
                let phase_b = v.hooks().phase_b();
                let Some(body) = &incoming.body else {
                    atm_store::sync::clock::absorb_hlc(tx, hlc).map_err(store_failed)?;
                    if let Some(old) = &old {
                        to_history(tx, id, old, if conflict { "RECONCILE" } else { "DELETED" }, &now)?;
                        tx.execute("DELETE FROM vault_items WHERE id = ?1", [id])
                            .map_err(store_failed)?;
                        // 放出了名字与容量：先放着的版本下一轮重试（与本机删除一样）。
                        next_version(tx, &now)?;
                    }
                    upsert(tx, id, &incoming.vrev, true, false, Some(&incoming.origin))?;
                    check_invariants(tx, phase_b)?;
                    return Ok(Applied::Applied);
                };
                if old.as_ref().is_some_and(|o| o.kind != body.kind) || !valid_name(&body.name) {
                    return Ok(Applied::Rejected);
                }
                if name_taken(tx, &body.name, Some(id))? {
                    return Ok(Applied::Held);
                }
                if old.is_none() {
                    let count: i64 = tx
                        .query_row("SELECT count(*) FROM vault_items", [], |r| r.get(0))
                        .map_err(store_failed)?;
                    if count as usize >= ITEMS_LOCAL_MAX {
                        return Ok(Applied::Held);
                    }
                }
                let Some(Ok(Prepared {
                    plain,
                    binary,
                    sealed: presealed,
                })) = prepared
                else {
                    return Ok(Applied::Rejected);
                };
                atm_store::sync::clock::absorb_hlc(tx, hlc).map_err(store_failed)?;
                let lk_ver = active_or_init(tx, init, &now)?;
                let sealed = match presealed {
                    Some((ver, sealed)) if ver == lk_ver => sealed,
                    _ => seal_item(
                        keys.get(lk_ver)?,
                        id,
                        lk_ver,
                        body.kind,
                        plain.value.expose_secret(),
                        plain.note.expose_secret(),
                    )
                    .map_err(|_| random_failed())?,
                };
                let version = next_version(tx, &now)?;
                let size = plain.value.len() as i64;
                let group = body.group.as_deref().and_then(group_name);
                match &old {
                    Some(old) => {
                        to_history(tx, id, old, if conflict { "RECONCILE" } else { "OVERWRITTEN" }, &now)?;
                        tx.execute(
                            "UPDATE vault_items SET name = ?1, size = ?2, binary = ?3, mode = 'SYNCED', vrev = ?4,
                                                    lk_ver = ?5, nonce = ?6, cipher = ?7, version = ?8, updated_at = ?9,
                                                    grp = coalesce(?11, grp)
                             WHERE id = ?10",
                            params![
                                body.name,
                                size,
                                binary,
                                incoming.vrev,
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
                    }
                    None => {
                        tx.execute(
                            "INSERT INTO vault_items (id, name, kind, size, binary, mode, vrev, lk_ver, nonce, cipher,
                                                      version, created_at, updated_at, grp)
                             VALUES (?1, ?2, ?3, ?4, ?5, 'SYNCED', ?6, ?7, ?8, ?9, ?10, ?11, ?11, coalesce(?12, ''))",
                            params![
                                id,
                                body.name,
                                body.kind.as_str(),
                                size,
                                binary,
                                incoming.vrev,
                                lk_ver,
                                sealed.nonce,
                                sealed.cipher,
                                version,
                                now,
                                group
                            ],
                        )
                        .map_err(store_failed)?;
                    }
                }
                upsert(tx, id, &incoming.vrev, false, false, Some(&incoming.origin))?;
                check_invariants(tx, phase_b)?;
                Ok(Applied::Applied)
            })
            .map_err(write_error)
    }

    /// 设置页「多台电脑」：已同步的条目数与待传数；密钥库没接上、不可用时 `None`。
    pub fn vault_cloud_summary(&self) -> Result<Option<Value>, DomainError> {
        if self.vault().is_err() {
            return Ok(None);
        }
        self.store()
            .read(|tx| {
                let count = |sql: &str| {
                    tx.query_row(sql, [], |r| r.get::<_, i64>(0))
                        .map_err(store_failed)
                };
                Ok(Some(json!({
                    "items": count("SELECT count(*) FROM vault_items WHERE mode = 'SYNCED'")?,
                    "pending": count("SELECT count(*) FROM vault_sync WHERE pending = 1")?,
                })))
            })
            .map_err(dom_read_error)
    }
}

/// 事务外准备好的一个版本：解开的明文、`binary` 标记，与用预计在用的 LK 加密好的密文（`(LK 版本, 密文)`）。
struct Prepared {
    plain: atm_vault::local::ItemPlain,
    binary: bool,
    sealed: Option<(u32, Sealed)>,
}

/// 解密、校验，并用 `lk_ver` 那把 LK 预先加密。解不开、内容不合规的是 `Err`（事务里按读不懂处理）。
fn prepare(
    vk: &Key32,
    slot: SyncSlot<'_>,
    incoming: &Sealed,
    keys: &super::Keys,
    lk_ver: Option<u32>,
) -> Result<Prepared, ()> {
    let plain = open_sync(vk, slot, incoming).map_err(|_| ())?;
    let binary = check_value(slot.kind, plain.value.expose_secret()).map_err(|_| ())?;
    check_note(&plain.note).map_err(|_| ())?;
    let sealed = lk_ver.and_then(|ver| {
        let lk = keys.get(ver).ok()?;
        seal_item(
            lk,
            slot.item_id,
            ver,
            slot.kind,
            plain.value.expose_secret(),
            plain.note.expose_secret(),
        )
        .ok()
        .map(|s| (ver, s))
    });
    Ok(Prepared {
        plain,
        binary,
        sealed,
    })
}
