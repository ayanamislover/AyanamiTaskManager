//! 加入与退出机器空间的本机记账（ADR-019 §9、规格 §6.14；WI-09 的最小实现，用户决定 ATM-D-796）。
//!
//! 只有「同一个人的第二台电脑接着干活」要的几步，网络部分在 `atm_sync::desk_admin`：
//!
//! ```text
//! join_space      sync_space 一行（本机在空间里的身份）
//! create_project  订阅的项目本机没有：用同 ID、同代码建出项目行（名称等由随后到达的 prj 单元带来）
//! subscribe       sync_projects ACTIVE、项目的 home_site、sync_scope（项目开 base / records / sessions，知识库开 kb）
//! publish_existing  把项目（或知识库）现有的全部条目标脏，本事务提交前的 flush 把它们作为初始事务写进发件表
//! leave           删 sync_scope（之后的本机写入不再捕获）、项目 LEFT、空间 PAUSED；本机数据原样保留
//! ```
//!
//! 推迟、留接口不实现（ATM-D-796）：同代码不同 ID 的合并改号（§6.14.1，现在调用方跳过这种项目）、退出后重新加入
//! 的切面对账（§6.14.4，现在拒绝重新加入）、每次启动的化身与待发记录重编（§6.14.2）、克隆识别（§6.14.3）、换钥
//! （§6.15）、按单元分批的小事务（初始发布现在一个项目一个事务）、给迁移前的评审请求补摘要。

use atm_sync_protocol::desk::units::unit_key;
use atm_sync_protocol::encoding::to_hex;
use atm_sync_protocol::jcs;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::internal;
use crate::sync_schema::{Merge, UNITS};

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";

/// 建项目时与服务层相同的计数器（`atm_service::project` 的 `COUNTERS`）。
const COUNTERS: [&str; 7] = [
    "work_item",
    "blocker",
    "objective",
    "milestone",
    "record",
    "review_request",
    "review_submission",
];

/// 本机在空间里的身份。
#[derive(Clone, Debug)]
pub struct Membership {
    pub space_id: String,
    /// `pc-` + 12 hex。
    pub device_id: String,
    pub site: u16,
    /// 16 hex 的化身。
    pub inc: String,
}

/// 本机是否已经在某个空间里（含退出后留下的那一行）。
pub fn membership(tx: &Transaction<'_>) -> rusqlite::Result<Option<(String, u16, String)>> {
    tx.query_row(
        "SELECT space_id, site, state FROM sync_space WHERE singleton = 1",
        [],
        |r| Ok((r.get(0)?, r.get::<_, i64>(1)?, r.get(2)?)),
    )
    .optional()
    .map(|o| o.map(|(s, site, state)| (s, u16::try_from(site).unwrap_or(u16::MAX), state)))
}

pub fn join_space(tx: &Transaction<'_>, m: &Membership) -> rusqlite::Result<()> {
    tx.execute(
        &format!(
            "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
             VALUES (1, ?1, ?2, ?3, ?4, 1, '0000000000000000', 'ACTIVE', {NOW})"
        ),
        params![m.space_id, m.device_id, m.site, m.inc],
    )?;
    Ok(())
}

/// 用同 ID、同代码建一个空的 ACTIVE 项目（L-001 的最小写法：项目行、世代、计数器）。名称先用代码，随后到达的
/// `prj` 单元带来真实的名称与描述。要在 [`subscribe`] 之前调用：范围打开以后插入项目行会被当成本机修改捕获。
pub fn create_project(tx: &Transaction<'_>, id: &str, code: &str) -> rusqlite::Result<()> {
    let (generation, epoch) = crate::restore::allocate_generation(tx)
        .map_err(|e| internal("SYNC_SUBSCRIBE", e.to_string()))?;
    tx.execute(
        &format!(
            "INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at)
             VALUES (?1, 'PROJECT', ?2, 'CREATED', ?3, {NOW})"
        ),
        params![generation, id, epoch],
    )?;
    tx.execute(
        &format!(
            "INSERT INTO projects (id, code, name, description, lifecycle, health, creation_reason,
                                   version, meta_version, project_seq, scope_gen, epoch, created_at, updated_at)
             VALUES (?1, ?2, ?2, '', 'ACTIVE', 'UNKNOWN', 'SYNC_SUBSCRIBE', 0, 0, 0, ?3, ?4, {NOW}, {NOW})"
        ),
        params![id, code, generation, epoch],
    )?;
    for name in COUNTERS {
        tx.execute(
            "INSERT INTO counters (project_id, name, next_value) VALUES (?1, ?2, 1)",
            params![id, name],
        )?;
    }
    Ok(())
}

/// 订阅（或发布方开启）一个项目；`project_id = ""` 是知识库。`home` 是项目的原机器（发布方就是本机）。
pub fn subscribe(
    tx: &Transaction<'_>,
    project_id: &str,
    p_hash: &str,
    home: Option<u16>,
) -> rusqlite::Result<()> {
    if !project_id.is_empty() {
        // 先改 home_site、后开范围：范围打开以后改项目行会留下外部修改的证据。
        tx.execute(
            "UPDATE projects SET home_site = ?2 WHERE id = ?1 AND home_site IS NULL",
            params![project_id, home],
        )?;
    }
    tx.execute(
        "INSERT INTO sync_projects (project_id, p_hash, state) VALUES (?1, ?2, 'ACTIVE')
         ON CONFLICT (project_id) DO UPDATE SET p_hash = excluded.p_hash, state = 'ACTIVE'",
        params![project_id, p_hash],
    )?;
    let scopes: &[&str] = if project_id.is_empty() {
        &["kb"]
    } else {
        &["base", "records", "sessions"]
    };
    for s in scopes {
        tx.execute(
            "INSERT OR IGNORE INTO sync_scope (project_id, scope) VALUES (?1, ?2)",
            params![project_id, s],
        )?;
    }
    Ok(())
}

/// 把项目（`""` 是知识库）现有的全部条目标脏（事件 `$ev` 除外：历史事件留在本机）。范围没打开的单元不标。
/// 本事务提交前的 flush（`run_write` 的 settle）把它们作为初始事务写进发件表。返回标脏的行数。
pub fn publish_existing(tx: &Transaction<'_>, project_id: &str) -> rusqlite::Result<usize> {
    let mut n = 0;
    for u in UNITS.iter().filter(|u| u.merge != Merge::Event) {
        let r = |e: &str| e.replace("{r}", "r");
        n += tx.execute(
            &format!(
                "INSERT INTO sync_dirty (project_id, unit_type, unit_id)
                 SELECT {p}, '{code}', {id} FROM {table} AS r
                  WHERE {p} = ?1
                    AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = {p} AND s.scope = {scope})",
                p = r(u.project),
                code = u.code,
                id = r(u.identity),
                table = u.table,
                scope = r(u.scope),
            ),
            [project_id],
        )?;
    }
    Ok(n)
}

/// 「继续同步」的结果（[`release_paused`]）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Released {
    /// 按原始状态恢复的单元数。
    pub restored: usize,
    /// 本机当前内容与同步版本不同、存成本机冲突的单元数。
    pub conflicts: usize,
}

/// 解除出站整体暂停（用户决定 ATM-D-794；WI-11 最小的「继续同步」，第 2 轮评审重新评估后的语义）：
/// **暂停期间没发出去的本机内容一律不发出去。**
///
/// 暂停时留下的标脏（[`super::withheld`]）分不出哪些是库外直接改的、哪些是暂停期间经 ATM 写的：两种都只是
/// `sync_dirty` 里的一行（暂停中 ATM 的写入什么都不捕获，只留标脏，见 `capture::keep_marks`），而且 ATM 在暂停
/// 期间写出的内容本身就可能取自库外改过的行。所以一视同仁：
/// - 每个单元先把本机当前内容与同步的头版本比较，不同就把当前内容存进 `sync_conflicts`（`source = 'QUARANTINE'`，
///   只在本机、不进检查点），用户还能找回；
/// - 再按原始状态重新物化这些业务行（[`super::apply::restore_units`]，在 `sync_applying` 下写：不写发件表、不分配
///   新版本，也不用先拉取或比较远端版本——之后收到的远端事务照常在头版本上应用）；
/// - 没有头版本的单元（暂停期间新建、从没发出过的行）原样留在本机，不发出；事件（`$ev`）只留在本机历史里。
///
/// `sync_touch` 里只有表名的证据一并删掉。`member` 为假（本机不在空间里，例如退出之后）时只清掉标记，不恢复：
/// 范围已经关了，什么都不会发出。范围已经关掉的项目（`sync_scope` 里没有）同样只清不恢复。
///
/// 推迟（ATM-D-796）：冲突记录的界面入口、「发布这些本机修改」、手机连接器在解除后的强制全量重发。
pub fn release_paused(
    tx: &Transaction<'_>,
    member: bool,
    now_ms: i64,
) -> rusqlite::Result<Released> {
    let units: Vec<(String, String, String)> = if member {
        tx.prepare(
            "SELECT project_id, unit_type, unit_id FROM sync_dirty d
              WHERE EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = d.project_id)
              GROUP BY project_id, unit_type, unit_id ORDER BY min(rowid)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?
    } else {
        Vec::new()
    };
    tx.execute("DELETE FROM sync_dirty", [])?;
    tx.execute("DELETE FROM sync_touch", [])?;
    let site: Option<u16> = tx
        .query_row("SELECT site FROM sync_space WHERE singleton = 1", [], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
        .and_then(|s| u16::try_from(s).ok());
    let mut out = Released::default();
    let mut by_project: Vec<(String, Vec<(String, Value)>)> = Vec::new();
    for (project, code, id_text) in &units {
        let unit =
            super::units::unit(code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", code.clone()))?;
        if unit.merge == Merge::Event {
            continue;
        }
        let id: Value = serde_json::from_str(id_text)
            .map_err(|e| internal("SYNC_UNIT_ID", format!("{code} {id_text}：{e}")))?;
        let key = unit_key(code, &id).map_err(super::protocol)?;
        if unit.merge == Merge::L
            && let Some(head) = super::plan::read_head(tx, project, &key)?
        {
            let synced: Option<Value> = head
                .mirror_json
                .as_deref()
                .filter(|_| !head.deleted)
                .map(serde_json::from_str)
                .transpose()
                .map_err(|e| internal("SYNC_STATE", format!("{key}：{e}")))?;
            let mine = super::units::read_row(tx, unit, project, &id, site)?.map(|c| c.mirror);
            if mine.clone().map(Value::Object) != synced {
                keep_as_conflict(tx, project, &key, &head.rev, mine, now_ms)?;
                out.conflicts += 1;
            }
        }
        match by_project.iter_mut().find(|(p, _)| p == project) {
            Some((_, list)) => list.push((code.clone(), id)),
            None => by_project.push((project.clone(), vec![(code.clone(), id)])),
        }
        out.restored += 1;
    }
    for (project, list) in &by_project {
        super::apply::restore_units(tx, project, list)?;
    }
    Ok(out)
}

/// 本机这一版存成只在本机的冲突（`QUARANTINE`），`won_rev` 是恢复到的同步版本。本机这一版没有真正的版本号：
/// `lost_rev` 用 `local:<发现时间>` 标出来源，冲突 ID 与合并冲突同一算法（§6.4）。行已删除时 `lost_json` 为空
/// （本机删掉了它）。
fn keep_as_conflict(
    tx: &Transaction<'_>,
    project: &str,
    key: &str,
    won_rev: &str,
    mine: Option<Map<String, Value>>,
    now_ms: i64,
) -> rusqlite::Result<()> {
    let lost_rev = format!("local:{now_ms}");
    let id = to_hex(&Sha256::digest(
        jcs::to_vec(&json!([key, lost_rev])).map_err(super::protocol)?,
    ));
    let lost_json = mine
        .map(|m| jcs::to_string(&Value::Object(m)))
        .transpose()
        .map_err(super::protocol)?;
    tx.execute(
        "INSERT OR IGNORE INTO sync_conflicts
           (id, project_id, unit_key, lost_rev, won_rev, lost_json, source, publishable, detected_at_ms, lost_hlc_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'QUARANTINE', 0, ?7, ?7)",
        params![id, project, key, lost_rev, won_rev, lost_json, now_ms],
    )?;
    Ok(())
}

/// 退出：删掉全部范围（之后的本机写入不再捕获），项目标 LEFT，空间标 PAUSED。本机业务数据、原始状态、
/// 发件表与收件表原样保留。
pub fn leave(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM sync_scope", [])?;
    tx.execute("UPDATE sync_projects SET state = 'LEFT'", [])?;
    tx.execute("UPDATE sync_space SET state = 'PAUSED'", [])?;
    Ok(())
}
