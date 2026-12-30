//! 每一轮同步开头的「补齐」：哪些项目在同步、云端有没有它们的清单（多台电脑同步评审 min-r1 R1-3、R1-4，
//! min-r2 的重新评估，ATM-D-796 的最小做法）。
//!
//! 参与同步的项目只有三种：开启同步那台电脑上的项目；加入的电脑从云端拉下来、本机原本没有的项目；加入之后在
//! 本机新建的项目。加入的电脑上原有的项目在加入的那个事务里一律记为只留在本机（DETACHED，[`detach_existing`]），
//! 不论有没有内容、云端此刻有没有同 ID 的清单：清单可能还没写上去（评审 min-r2 R2-1），「云端没有」证明不了
//! 「可以由我发布」。
//!
//! ```text
//! 出站整体暂停（ATM-D-794）→ 一个请求都不发，什么都不改，恢复后由下一轮补齐
//! 列云端的项目清单（一次 list，只读没见过或变了的清单）
//! 一个写事务：
//!   云端有、本机没有记账的项目  本机没有同 ID 的项目 → 按同 ID、同代码建出并订阅
//!                               本机有同 ID 的项目 → 以前同步过（退出后再来）的接着同步，两边各发各的、取较新；
//!                                                    没同步过的跳过（SAME_ID_LOCAL），两边数据都不动
//!                               本机有同代码、不同 ID 的项目 → 跳过（SAME_CODE_OTHER_ID，合并改号推迟）；每轮再看，
//!                                                    本机那个删掉或改了代码，就接上
//!   云端有、本机已记 DETACHED 的同 ID 项目 → 不动；加入时那一轮报 SAME_ID_LOCAL
//!   本机 ACTIVE、没有记账的项目（只可能是开启那台的、加入之后新建的，或退出之前同步过的）
//!                               云端有同代码、不同 ID 的清单 → 跳过（SAME_CODE_OTHER_ID）
//!                               否则订阅、把现有条目作为初始事务写进发件表
//!   跳过的项目在 sync_projects 里记 DETACHED，本机内容原样保留，永远不会被自动发布
//!   本机永久删除过的项目（墓碑 internal.purged-project.<id>）不从云端建回来
//! 本机在同步、云端没有清单的项目：补写代码占位与清单（CAS 0，409 当作已经在了，幂等）
//! ```
//!
//! 开启中途失败（清单没写成、中继断了）由下一轮自愈；开启之后新建的项目在下一轮自动发布，另一台在它的下一轮
//! 拿到。知识库不在这里：开启、加入时就定了（加入时本机知识库非空就不订阅）。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;

use atm_service::write::Service;
use atm_store::sync::lifecycle;
use atm_sync_protocol::desk::DeskKeys;
use atm_sync_protocol::desk::docs::{CodeDoc, ProjectManifest};
use atm_sync_protocol::desk::envelope::{self, Kind};
use atm_sync_protocol::desk::keys::{
    DeskKeyKind, Scope, classify, code_key, project_manifest_key, space_prefix,
};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::Value;

use crate::desk::read_doc;
use crate::errors::Failure;
use crate::outbound::{self, DeskPut};
use crate::relay::RelayClient;

/// 跳过一个项目的原因：本机加入之前就有同 ID 的项目，两边都不动。
pub const SAME_ID_LOCAL: &str = "SAME_ID_LOCAL";
pub const SAME_CODE_OTHER_ID: &str = "SAME_CODE_OTHER_ID";
/// 加入时本机知识库已有条目：知识库不订阅。
pub const KB_NOT_EMPTY: &str = "KB_NOT_EMPTY";

/// 读过的清单：键 → `(修订号, 明文)`。清单几乎不变，没变就不再读（局域网里空闲的一轮因此只有一个请求）。
pub type Manifests = Mutex<HashMap<String, (f64, Vec<u8>)>>;

/// 本机该同步、还没有记账的项目（`projects` 上的条件）：下一轮补齐才订阅它们、把内容写进发件表。
pub(crate) const UNTRACKED: &str =
    "lifecycle = 'ACTIVE' AND id NOT IN (SELECT project_id FROM sync_projects)";

/// 一次补齐的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reconciled {
    /// 本轮新订阅的项目代码（云端来的与本机发布的都在）。
    pub subscribed: Vec<String>,
    /// 本轮跳过的 `(代码, 原因)`。
    pub skipped: Vec<(String, &'static str)>,
    /// 本轮补写了清单的项目代码。
    pub published: Vec<String>,
    pub paused: bool,
}

fn local<E: std::fmt::Debug>(e: E) -> Failure {
    Failure::Other(format!("本机库读写失败：{e:?}"))
}

fn invalid(what: &str) -> Failure {
    Failure::command("DESK_MANIFEST_INVALID", format!("云端的{what}读不懂"))
}

/// 加入时：本机已有的项目（不论生命周期、有没有内容）一律记为只留在本机。与加入空间在同一个事务里，
/// 之后的任何一轮都看不到「本机 ACTIVE、没有记账」的旧项目，也就不会发布它（评审 min-r2 重新评估）。
pub(crate) fn detach_existing(tx: &Transaction<'_>, keys: &DeskKeys) -> rusqlite::Result<usize> {
    // 以前同步过的（有原机器号）除外：它们跟着这个人的几台电脑走，由补齐重新接上（ADR-021）。
    let ids: Vec<String> = tx
        .prepare(
            "SELECT id FROM projects WHERE home_site IS NULL
                AND id NOT IN (SELECT project_id FROM sync_projects)",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in &ids {
        detach(tx, id, &keys.project_hash(id))?;
    }
    Ok(ids.len())
}

/// 记下跳过（之后各轮不再碰）。
pub(crate) fn detach(tx: &Transaction<'_>, project: &str, p_hash: &str) -> rusqlite::Result<()> {
    // 还没同步就交了出去的（那台关着的时候建的）：交不到了，还给这台。
    tx.execute(
        "UPDATE work_items SET assigned_site = NULL WHERE project_id = ?1 AND assigned_site IS NOT NULL",
        [project],
    )?;
    tx.execute(
        "INSERT INTO sync_projects (project_id, p_hash, state) VALUES (?1, ?2, 'DETACHED')
         ON CONFLICT (project_id) DO NOTHING",
        [project, p_hash],
    )?;
    Ok(())
}

/// 一轮的补齐。只在本机是空间的 ACTIVE 成员时由连接器调用。
pub fn reconcile(
    service: &Service,
    client: &RelayClient,
    keys: &DeskKeys,
    space_id: &str,
    read: &Manifests,
) -> Result<Reconciled, Failure> {
    reconcile_with(service, client, keys, space_id, read, false)
}

/// 加入时的那一轮补齐：另外把云端有、本机加入前就有的同 ID 项目报成 `SAME_ID_LOCAL`。
pub fn reconcile_joined(
    service: &Service,
    client: &RelayClient,
    keys: &DeskKeys,
    space_id: &str,
) -> Result<Reconciled, Failure> {
    reconcile_with(service, client, keys, space_id, &Manifests::default(), true)
}

fn reconcile_with(
    service: &Service,
    client: &RelayClient,
    keys: &DeskKeys,
    space_id: &str,
    read: &Manifests,
    joining: bool,
) -> Result<Reconciled, Failure> {
    if outbound::desk_paused(service)? {
        return Ok(Reconciled {
            paused: true,
            ..Reconciled::default()
        });
    }
    let cloud = manifests(client, keys, space_id, read)?;
    let hashes: BTreeMap<String, String> = service
        .store()
        .read(|tx| {
            tx.prepare("SELECT id FROM projects")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(local)?
        .into_iter()
        .map(|id| {
            let p = keys.project_hash(&id);
            (id, p)
        })
        .collect();
    let listed: Vec<(ProjectManifest, String)> = cloud.clone();
    let mut out = service
        .store()
        .submit_with(std::time::Duration::from_secs(120), move |tx| {
            settle(tx, &listed, &hashes, joining)
        })
        .map_err(local)?
        .wait()
        .map_err(local)?;
    // 本机在同步、云端没有清单的：补写。
    let seen: BTreeSet<&str> = cloud.iter().map(|(_, p)| p.as_str()).collect();
    let mine: Vec<(String, String, Option<i64>)> = service
        .store()
        .read(|tx| {
            tx.prepare(
                "SELECT p.id, p.code, p.home_site FROM sync_projects s JOIN projects p ON p.id = s.project_id
                  WHERE s.state = 'ACTIVE' AND s.project_id <> '' ORDER BY p.code",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(local)?;
    for (id, code, home) in mine {
        let p = keys.project_hash(&id);
        if seen.contains(p.as_str()) {
            continue;
        }
        let home = home
            .and_then(|h| u16::try_from(h).ok())
            .ok_or_else(|| local("项目没有原机器号"))?;
        if !publish_manifest(service, client, keys, space_id, &id, &code, &p, home)? {
            out.paused = true;
            return Ok(out);
        }
        out.published.push(code);
    }
    Ok(out)
}

/// 写事务里的决定（见模块文档）。
fn settle(
    tx: &Transaction<'_>,
    cloud: &[(ProjectManifest, String)],
    hashes: &BTreeMap<String, String>,
    joining: bool,
) -> rusqlite::Result<Reconciled> {
    let mut out = Reconciled::default();
    let site: Option<i64> = tx
        .query_row(
            "SELECT site FROM sync_space WHERE singleton = 1 AND state = 'ACTIVE'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(site) = site.and_then(|s| u16::try_from(s).ok()) else {
        return Ok(out);
    };
    let known = |tx: &Transaction<'_>, id: &str| -> rusqlite::Result<Option<String>> {
        tx.query_row(
            "SELECT state FROM sync_projects WHERE project_id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()
    };
    let local_by_code = |tx: &Transaction<'_>, code: &str| -> rusqlite::Result<Option<String>> {
        tx.query_row("SELECT id FROM projects WHERE code = ?1", [code], |r| {
            r.get(0)
        })
        .optional()
    };
    let mut missing = BTreeSet::new();
    // 云端来的。
    for (m, p) in cloud.iter().filter(|(m, _)| !m.deleted) {
        let here: Option<Option<i64>> = tx
            .query_row(
                "SELECT home_site FROM projects WHERE id = ?1",
                [&m.id],
                |r| r.get(0),
            )
            .optional()?;
        let by_id = here.is_some();
        if let Some(state) = known(tx, &m.id)?
            && (by_id || state != "DETACHED")
        {
            if joining && by_id && state == "DETACHED" {
                out.skipped.push((m.code.clone(), SAME_ID_LOCAL));
            }
            continue;
        }
        // 本机永久删除过的项目：不从云端建回来（评审 min-r2 R2-2）。
        let purged: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM settings WHERE key = 'internal.purged-project.' || ?1)",
            [&m.id],
            |r| r.get(0),
        )?;
        if purged {
            continue;
        }
        // 退出过、以前同步过的项目：接着同步，本机这份也整个再发一遍，两边照常取较新的（ADR-021）。
        if here.flatten().is_some() {
            lifecycle::subscribe(tx, &m.id, p, Some(m.home))?;
            lifecycle::publish_existing(tx, &m.id)?;
            out.subscribed.push(m.code.clone());
            continue;
        }
        let why = if by_id {
            Some(SAME_ID_LOCAL)
        } else {
            local_by_code(tx, &m.code)?.map(|_| SAME_CODE_OTHER_ID)
        };
        if let Some(why) = why {
            detach(tx, &m.id, p)?;
            if why == SAME_CODE_OTHER_ID {
                missing.insert(m.code.clone());
            }
            out.skipped.push((m.code.clone(), why));
            continue;
        }
        lifecycle::create_project(tx, &m.id, &m.code)?;
        lifecycle::subscribe(tx, &m.id, p, Some(m.home))?;
        out.subscribed.push(m.code.clone());
    }
    // 设置页照着说：那个项目在这台上看不到，两台都不会报错。
    atm_service::sites::store_skipped(tx, &missing)?;
    // 本机的：加入时原有的都已记 DETACHED，这里只剩开启那台的项目和加入之后新建的。
    let codes_in_cloud: BTreeMap<&str, &str> = cloud
        .iter()
        .map(|(m, _)| (m.code.as_str(), m.id.as_str()))
        .collect();
    let locals: Vec<(String, String)> = tx
        .prepare(&format!(
            "SELECT id, code FROM projects WHERE {UNTRACKED} ORDER BY code"
        ))?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, code) in locals {
        let Some(p) = hashes.get(&id) else {
            // 读完项目列表之后才建的：下一轮再说。
            continue;
        };
        if codes_in_cloud
            .get(code.as_str())
            .is_some_and(|other| *other != id)
        {
            detach(tx, &id, p)?;
            out.skipped.push((code, SAME_CODE_OTHER_ID));
            continue;
        }
        lifecycle::subscribe(tx, &id, p, Some(site))?;
        lifecycle::publish_existing(tx, &id)?;
        out.subscribed.push(code);
    }
    Ok(out)
}

/// 云端的全部项目清单（含已删除的），连同它的 `P`。`P` 与清单里的 ID 对不上的不算。
fn manifests(
    client: &RelayClient,
    keys: &DeskKeys,
    space_id: &str,
    read: &Manifests,
) -> Result<Vec<(ProjectManifest, String)>, Failure> {
    let mut read = read.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for meta in client.list_documents(&format!("{}p/", space_prefix(space_id)?))? {
        let Some(c) = classify(space_id, &meta.key) else {
            continue;
        };
        let DeskKeyKind::ProjectManifest(Scope::Project(p)) = c.kind else {
            continue;
        };
        if c.shard.is_some() {
            continue;
        }
        if read
            .get(&c.logical_key)
            .is_none_or(|r| r.0 != meta.revision)
        {
            let Some((plain, revision)) = read_doc(client, keys, space_id, &c.logical_key)? else {
                continue;
            };
            read.insert(c.logical_key.clone(), (revision, plain));
        }
        let value: Value =
            serde_json::from_slice(&read[&c.logical_key].1).map_err(|_| invalid("项目清单"))?;
        let m = ProjectManifest::parse(&value)?;
        if keys.project_hash(&m.id) == p {
            out.push((m, p));
        }
    }
    Ok(out)
}

/// 写代码占位与项目清单（CAS 0，经出站出口；409 当作已经在了）。返回 `false` 表示暂停中、没写。
#[allow(clippy::too_many_arguments)]
fn publish_manifest(
    service: &Service,
    client: &RelayClient,
    keys: &DeskKeys,
    space_id: &str,
    id: &str,
    code: &str,
    p_hash: &str,
    home: u16,
) -> Result<bool, Failure> {
    let code_doc = CodeDoc {
        project: id.to_owned(),
        code: code.to_owned(),
    };
    let manifest = ProjectManifest {
        id: id.to_owned(),
        code: code.to_owned(),
        home,
        deleted: false,
        extra: Default::default(),
    };
    // 先代码占位、后清单：另一台电脑看到清单时，代码占位一定已经在了。
    let docs = [
        (
            code_key(space_id, &keys.code_hash(code))?,
            serde_json::to_vec(&code_doc.to_json()).unwrap_or_default(),
        ),
        (
            project_manifest_key(space_id, &Scope::project(p_hash)?)?,
            manifest.to_plaintext()?,
        ),
    ];
    for (key, plain) in docs {
        let sealed = envelope::seal(keys, &key, &plain, Kind::Mutable)?;
        if outbound::desk_object(service, client, &sealed)? == DeskPut::Paused {
            return Ok(false);
        }
    }
    Ok(true)
}
