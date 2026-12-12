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

use rusqlite::{Transaction, params};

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
    use rusqlite::OptionalExtension;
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

/// 退出：删掉全部范围（之后的本机写入不再捕获），项目标 LEFT，空间标 PAUSED。本机业务数据、原始状态、
/// 发件表与收件表原样保留。
pub fn leave(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM sync_scope", [])?;
    tx.execute("UPDATE sync_projects SET state = 'LEFT'", [])?;
    tx.execute("UPDATE sync_space SET state = 'PAUSED'", [])?;
    Ok(())
}
