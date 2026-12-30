//! 加入与退出机器空间的本机记账（ADR-019 §9、规格 §6.14；WI-09 的最小实现，用户决定 ATM-D-796）。
//!
//! 只有「同一个人的第二台电脑接着干活」要的几步，网络部分在 `atm_sync::desk_admin`：
//!
//! ```text
//! join_space      sync_space 一行（本机在空间里的身份）；退出过的先清掉上一个空间的收发记账
//! create_project  订阅的项目本机没有：用同 ID、同代码建出项目行（名称等由随后到达的 prj 单元带来）
//! subscribe       sync_projects ACTIVE、项目的 home_site、sync_scope（项目开 base / records / sessions，知识库开 kb）
//! publish_existing  把项目（或知识库）现有的全部条目标脏，本事务提交前的 flush 把它们作为初始事务写进发件表
//! leave           删 sync_scope（之后的本机写入不再捕获）、项目 LEFT、空间 PAUSED；本机数据原样保留
//! ```
//!
//! 退出之后再来（ADR-021）：清掉的只是「在哪个空间、收发到哪」；每个条目当初的版本（`sync_heads`、`sync_acts`、
//! `sync_rows`、`sync_versions`）留着。重新发布时没改过的按原版本发、退出之后改过的按新版本发（版本的时间是
//! 改的时间），两台电脑各发各的，照常取较新的合并。机器号不变：编号段、会话与任务归属都记着它。
//!
//! 推迟、留接口不实现（ATM-D-796）：同代码不同 ID 的合并改号（§6.14.1，现在调用方跳过这种项目）、每次启动的化身
//! 与待发记录重编（§6.14.2）、克隆识别（§6.14.3）、换钥（§6.15）、按单元分批的小事务（初始发布现在一个项目一个
//! 事务）、给迁移前的评审请求补摘要。

use rusqlite::{Transaction, params};

use atm_domain::keys::NO_SEGMENT;

use super::{internal, state};
use crate::sync_hooks;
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

/// 退出之后还留着的身份 `(设备号, 机器号)`：再开启、再加入时沿用。
pub fn past(tx: &Transaction<'_>) -> rusqlite::Result<Option<(String, u16)>> {
    use rusqlite::OptionalExtension;
    tx.query_row(
        "SELECT device_id, site FROM sync_space WHERE singleton = 1 AND state <> 'ACTIVE'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

/// 本机数据里出现过的机器号都小于它；从没同步过是 0。新空间把它以下的号留给原来的电脑。
pub fn sites_used(tx: &Transaction<'_>) -> rusqlite::Result<u32> {
    let numbered = crate::numbering::COUNTERS
        .iter()
        .map(|(_, t)| format!(" UNION ALL SELECT max(local_no) / {NO_SEGMENT} - 1 FROM {t}"))
        .collect::<String>();
    let max: Option<i64> = tx.query_row(
        &format!(
            "SELECT max(s) FROM (SELECT site AS s FROM sync_space
              UNION ALL SELECT max(home_site) FROM projects
              UNION ALL SELECT max(origin_site) FROM agent_sessions
              UNION ALL SELECT max(assigned_site) FROM work_items{numbered})"
        ),
        [],
        |r| r.get(0),
    )?;
    Ok(max.map_or(0, |m| u32::try_from(m + 1).unwrap_or(0)))
}

/// 只属于一个空间的记账：换空间时清掉（`tests/sync_rejoin.rs` 核对每张同步表都归了类）。
pub const OF_ONE_SPACE: [&str; 15] = [
    "sync_projects",
    "sync_scope",
    "sync_dirty",
    "sync_touch",
    "sync_known",
    "sync_outbox",
    "sync_inbox",
    "sync_streams",
    "sync_applied_extra",
    "sync_claims",
    "sync_reconcile",
    "sync_quarantine",
    "sync_scope_baseline",
    "sync_rekey",
    "sync_rekey_snapshot",
];

/// 记下本机在空间里的身份。退出过的先清掉上一个空间的记账（见模块说明）；返回知识库上次是不是在同步。
pub fn join_space(tx: &Transaction<'_>, m: &Membership) -> rusqlite::Result<bool> {
    use rusqlite::OptionalExtension;
    // 时间戳接着上一个空间的走，新改的版本一定比见过的都新。
    let hlc: Option<String> = tx
        .query_row(
            "SELECT hlc FROM sync_space WHERE singleton = 1 AND state <> 'ACTIVE'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let mut kb = false;
    if hlc.is_some() {
        kb = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_projects WHERE project_id = '' AND state = 'LEFT')",
            [],
            |r| r.get(0),
        )?;
        for t in OF_ONE_SPACE {
            tx.execute(&format!("DELETE FROM {t}"), [])?;
        }
        tx.execute("DELETE FROM sync_space", [])?;
    }
    tx.execute(
        &format!(
            "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
             VALUES (1, ?1, ?2, ?3, ?4, 1, ?5, 'ACTIVE', {NOW})"
        ),
        params![
            m.space_id,
            m.device_id,
            m.site,
            m.inc,
            hlc.as_deref().unwrap_or("0000000000000000")
        ],
    )?;
    past_used_numbers(tx, m.site)?;
    Ok(kb)
}

/// 本机取号的计数器推过本机这一段里已有的最大号：机器号变了、或这一段以前是别的电脑在用时，不会取到已经有的号。
fn past_used_numbers(tx: &Transaction<'_>, site: u16) -> rusqlite::Result<()> {
    for (name, table) in crate::numbering::COUNTERS {
        tx.execute(
            &format!(
                "INSERT INTO counters (project_id, name, next_value)
                 SELECT t.project_id, CASE p.home_site WHEN ?1 THEN '{name}' ELSE '{name}@s{site}' END,
                        max(t.local_no % {NO_SEGMENT}) + 1
                   FROM {table} t JOIN projects p ON p.id = t.project_id
                  WHERE t.local_no / {NO_SEGMENT} = CASE p.home_site WHEN ?1 THEN 0 ELSE ?1 + 1 END
                    AND p.home_site IS NOT NULL
                  GROUP BY t.project_id
                 ON CONFLICT (project_id, name) DO UPDATE SET next_value = max(next_value, excluded.next_value)"
            ),
            [site],
        )?;
    }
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

/// 把项目（`""` 是知识库）现有的全部条目标脏。历史事件留在本机，只有一种例外：没结束的任务最近一次交给了谁
/// （`work.assigned`）。项目开始同步之前就能交任务，那台靠这条事件认出交接说明与带过去的代码。范围没打开的单元不标。
/// 本事务提交前的 flush（`run_write` 的 settle）把它们作为初始事务写进发件表。返回标脏的行数。
///
/// 以前同步过的（退出之后再来）同样整个再发一遍：没改过的按原来的版本，删掉的关系边连同墓碑。
pub fn publish_existing(tx: &Transaction<'_>, project_id: &str) -> rusqlite::Result<usize> {
    let hooks =
        sync_hooks::of(tx).ok_or_else(|| internal("SYNC_NO_HOOKS", "发布需要注册了钩子的连接"))?;
    let mut st = state::take(&hooks);
    st.republish.insert(project_id.to_owned());
    state::put(&hooks, st);
    let mut n = tx.execute(
        "INSERT INTO sync_dirty (project_id, unit_type, unit_id)
         SELECT project_id, 'rel', substr(unit_key, 5) FROM sync_heads
          WHERE project_id = ?1 AND substr(unit_key, 1, 4) = 'rel|'",
        [project_id],
    )?;
    for u in UNITS {
        let r = |e: &str| e.replace("{r}", "r");
        // 事件带着自己的 ID，那台已经有的会跳过；别的电脑写的（载荷里有 `site`）由它自己发。
        let only = match u.merge {
            Merge::Event => {
                "AND r.type = 'work.assigned' AND json_extract(r.payload_json, '$.site') IS NULL
                 AND r.seq = (SELECT MAX(e.seq) FROM events e WHERE e.project_id = r.project_id
                                AND e.type = 'work.assigned' AND e.aggregate_id = r.aggregate_id)
                 AND EXISTS (SELECT 1 FROM work_items w WHERE w.project_id = r.project_id AND w.id = r.aggregate_id
                               AND w.status NOT IN ('DONE', 'CANCELLED'))"
            }
            _ => "",
        };
        n += tx.execute(
            &format!(
                "INSERT INTO sync_dirty (project_id, unit_type, unit_id)
                 SELECT {p}, '{code}', {id} FROM {table} AS r
                  WHERE {p} = ?1
                    AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = {p} AND s.scope = {scope}) {only}",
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

/// 解除出站整体暂停（用户决定 ATM-D-794；WI-11 最小的「继续同步」，只做「发布这些本机修改」一种）。
///
/// 暂停时留下的标脏（[`super::withheld`]）全部收归本事务：先删掉，再按单元各插一行，update_hook 把这些行记成本连接
/// 本事务的，提交前的 flush（`run_write` 的 settle）按**当前行**重新捕获它们（含引用闭包），事件按原样发出。
/// 与另一台电脑重叠的修改不特殊处理：这次发出的是一次普通的本机修改，合并时取较新的那一版，另一版进
/// `sync_conflicts`（ATM-D-796）。
/// `sync_touch` 里只有表名的证据无从逐行恢复，一并删掉：受影响的行要等下一次被改时才会再发（WI-11 的取舍）。
///
/// `republish` 为假（本机不在空间里，例如退出之后）时只清掉，不重新捕获：范围已经关了，捕获没有去处。
/// 范围已经关掉的项目（`sync_scope` 里没有）的单元同样只清不发。返回重新标脏的单元数。
///
/// 推迟（ATM-D-796）：「丢弃、按云端恢复」、列出单元让用户逐个看、手机连接器在解除后的强制全量重发。
pub fn release_paused(tx: &Transaction<'_>, republish: bool) -> rusqlite::Result<usize> {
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
    tx.execute("DELETE FROM sync_dirty", [])?;
    tx.execute("DELETE FROM sync_touch", [])?;
    for (project, unit, id) in &units {
        tx.execute(
            "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (?1, ?2, ?3)",
            params![project, unit, id],
        )?;
    }
    Ok(units.len())
}

/// 退出：删掉全部范围（之后的本机写入不再捕获），在同步的项目标 LEFT，空间标 PAUSED。本机业务数据、原始状态、
/// 发件表与收件表原样保留。
pub fn leave(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM sync_scope", [])?;
    tx.execute(
        "UPDATE sync_projects SET state = 'LEFT' WHERE state <> 'DETACHED'",
        [],
    )?;
    tx.execute("UPDATE sync_space SET state = 'PAUSED'", [])?;
    Ok(())
}
