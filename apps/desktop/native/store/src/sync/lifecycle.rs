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

use std::collections::HashMap;

use atm_sync_protocol::desk::record::{OpKind, TxRecord};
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
    /// 按当前内容重新标脏、提交前发布的单元数。
    pub republished: usize,
    /// 另一台电脑在暂停期间也改过（收件表里有它没应用的新版本）、本机这一版没有发布、存成冲突的单元数。
    pub kept_remote: usize,
}

/// 解除出站整体暂停（用户决定 ATM-D-794；WI-11 最小的「继续同步」）。调用方先拉取一轮（暂停中只收不应用），
/// 让另一台电脑暂停期间发出的版本都已在收件表里，再在一个写事务里调这里。
///
/// 暂停时留下的标脏（[`super::withheld`]）按单元分两种：
/// - **另一台也改过**：收件表里有这个单元尚未应用的整行版本（L 单元）。本机这一版**不发布**，当前行的镜像存进
///   `sync_conflicts`（`source = 'QUARANTINE'`，只在本机，不进检查点），之后正常应用对方的版本。这样另一台电脑在
///   暂停期间的修改不会被恢复时新分配的、更大的版本悄悄盖掉（评审 min-WI11-r1 R1-1）；本机那一版仍可找回。
/// - **只有本机改过**：先删掉标脏，再按单元各插一行，update_hook 把这些行记成本连接本事务的，提交前的 flush
///   （`run_write` 的 settle）按**当前行**重新捕获它们（含引用闭包），事件按原样发出。M、A 单元按列取大、只增，
///   不会盖掉对方，一律走这一种。
///
/// `sync_touch` 里只有表名的证据无从逐行恢复，一并删掉：受影响的行要等下一次被改时才会再发（WI-11 的取舍）。
/// `republish` 为假（本机不在空间里，例如退出之后）时只清掉，不重新捕获：范围已经关了，捕获没有去处。
/// 范围已经关掉的项目（`sync_scope` 里没有）的单元同样只清不发。
///
/// 推迟（ATM-D-796）：「丢弃、按云端恢复」、列出单元让用户逐个看、冲突的界面入口、手机连接器在解除后的强制全量重发。
pub fn release_paused(
    tx: &Transaction<'_>,
    republish: bool,
    now_ms: i64,
) -> rusqlite::Result<Released> {
    let units: Vec<(String, String, String)> = if republish {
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
    let remote = if units.is_empty() {
        HashMap::new()
    } else {
        unapplied_versions(tx)?
    };
    let site: Option<u16> = tx
        .query_row("SELECT site FROM sync_space WHERE singleton = 1", [], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
        .and_then(|s| u16::try_from(s).ok());
    tx.execute("DELETE FROM sync_dirty", [])?;
    tx.execute("DELETE FROM sync_touch", [])?;
    let mut out = Released::default();
    for (project, code, id_text) in &units {
        let unit =
            super::units::unit(code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", code.clone()))?;
        if unit.merge == Merge::L {
            let id: Value = serde_json::from_str(id_text)
                .map_err(|e| internal("SYNC_UNIT_ID", format!("{code} {id_text}：{e}")))?;
            let key = unit_key(code, &id).map_err(super::protocol)?;
            if let Some(won) = remote.get(&(project.clone(), key.clone())) {
                let mine = super::units::read_row(tx, unit, project, &id, site)?;
                keep_as_conflict(tx, project, &key, won, mine.map(|c| c.mirror), now_ms)?;
                out.kept_remote += 1;
                continue;
            }
        }
        tx.execute(
            "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (?1, ?2, ?3)",
            params![project, code, id_text],
        )?;
        out.republished += 1;
    }
    Ok(out)
}

/// 收件表里还没应用的整行版本：`(项目, 单元键)` → 其中最大的 rev。
fn unapplied_versions(tx: &Transaction<'_>) -> rusqlite::Result<HashMap<(String, String), String>> {
    let mut out: HashMap<(String, String), String> = HashMap::new();
    let mut st =
        tx.prepare("SELECT project_id, tx_json FROM sync_inbox WHERE state <> 'APPLIED'")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (project, text) = row?;
        let value: Value =
            serde_json::from_str(&text).map_err(|e| internal("SYNC_INBOX", e.to_string()))?;
        let rec = TxRecord::parse(&value).map_err(super::protocol)?;
        for op in &rec.ops {
            if let OpKind::L { r, .. } = &op.kind {
                let key = unit_key(&op.t, &op.id).map_err(super::protocol)?;
                let rev = r.to_string();
                let slot = out.entry((project.clone(), key)).or_default();
                if rev > *slot {
                    *slot = rev;
                }
            }
        }
    }
    Ok(out)
}

/// 本机这一版存成只在本机的冲突（`QUARANTINE`）。没有真正的版本号：`lost_rev` 用 `local:<发现时间>` 标出来源，
/// 冲突 ID 与合并冲突同一算法（§6.4），同一次恢复重复执行不会多存。行已删除时 `lost_json` 为空（本机删掉了它）。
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
