//! flush 的捕获部分（§6.1.2）：读本连接的 `sync_dirty`，决定哪些项目暂扣，其余交给 [`super::plan`] 算出要发的
//! 单元，写进原始状态（`sync_heads` / `sync_versions` / `sync_acts` / `sync_rows` / `sync_known`），事件收进
//! 本事务，最后交给 [`super::records`] 拆分写进发件表。
//!
//! 同一事务里每次 flush 都整体重算：先把本事务写过的原始状态恢复成事务开始时的样子，再按本事务标过脏的全部单元
//! 重新计划，结果只取决于「事务开始时的原始状态 + 事务末尾的本机行」（改了又改回、M 单元的中间值都不留下）。

use atm_sync_protocol::desk::ids::new_ltx;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};

use super::plan::{self, Effect, Planner, Slot};
use super::state::{Head, TxState};
use super::units;
use super::{Touched, clock, internal, protocol, records};
use crate::sync_schema::Merge;

/// 本机在机器空间里的身份（`sync_space`）。
pub(crate) struct Space {
    pub site: u16,
    pub inc: String,
    pub level: u32,
}

fn space(conn: &Connection) -> rusqlite::Result<Space> {
    let row: Option<(i64, String, i64)> = conn
        .query_row(
            "SELECT site, inc, level FROM sync_space WHERE singleton = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (site, inc, level) =
        row.ok_or_else(|| internal("SYNC_NO_SPACE", "有正在捕获的范围，本机却没有加入机器空间"))?;
    Ok(Space {
        site: atm_sync_protocol::desk::ids::check_site(u64::try_from(site).unwrap_or(u64::MAX))
            .map_err(protocol)?,
        inc,
        level: u32::try_from(level)
            .ok()
            .filter(|l| *l >= 1)
            .ok_or_else(|| internal("SYNC_NO_SPACE", "sync_space.level"))?,
    })
}

/// `sync_dirty` 里的一行。
struct Mark {
    rowid: i64,
    project: String,
    code: String,
    id: String,
}

/// `sync_dirty` 里 rowid 在 `rowids` 里、此刻还在的行，按 rowid 排序。
fn marks(conn: &Connection, rowids: &[i64]) -> rusqlite::Result<Vec<Mark>> {
    let mut rows = Vec::new();
    for chunk in rowids.chunks(500) {
        let list = chunk
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut st = conn.prepare(&format!(
            "SELECT rowid, project_id, unit_type, unit_id FROM sync_dirty WHERE rowid IN ({list})"
        ))?;
        let got = st.query_map([], |r| {
            Ok(Mark {
                rowid: r.get(0)?,
                project: r.get(1)?,
                code: r.get(2)?,
                id: r.get(3)?,
            })
        })?;
        for row in got {
            rows.push(row?);
        }
    }
    rows.sort_by_key(|m| m.rowid);
    Ok(rows)
}

fn delete_marks(conn: &Connection, rowids: &[i64]) -> rusqlite::Result<()> {
    for chunk in rowids.chunks(500) {
        let list = chunk
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        conn.execute(
            &format!("DELETE FROM sync_dirty WHERE rowid IN ({list})"),
            [],
        )?;
    }
    Ok(())
}

/// 不属于本连接本事务的标脏单元：外部直接改库留下的，或以前的事务暂扣留下的。
fn foreign(
    conn: &Connection,
    own: &HashSet<i64>,
) -> rusqlite::Result<HashSet<(String, String, String)>> {
    let mut st = conn.prepare("SELECT rowid, project_id, unit_type, unit_id FROM sync_dirty")?;
    let rows = st.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
    })?;
    let mut out = HashSet::new();
    for row in rows {
        let (rowid, key) = row?;
        if !own.contains(&rowid) {
            out.insert(key);
        }
    }
    Ok(out)
}

/// 落账。`fresh` 是本连接自上次 flush 以来插进 `sync_dirty` 的 rowid：只认这些行（和本事务暂扣时留下的
/// [`TxState::kept`]），别的连接留下的行不读、不删（ADR §2.1「直接改库」不同步，R1-P1-01），只用来判断哪些项目
/// 有没发布的外部修改（评审 R3）。返回本次发出的单元（投影的输入）。
pub(crate) fn run(
    conn: &Connection,
    st: &mut TxState,
    fresh: &[i64],
) -> rusqlite::Result<Vec<Touched>> {
    let fresh = marks(conn, fresh)?;
    if fresh.is_empty() {
        // 标志为真、行却都不在了：保存点里标的脏行被 ROLLBACK TO 撤掉了。没有要落账的，只清标志。
        return Ok(Vec::new());
    }
    let kept = marks(conn, &st.kept)?;
    for m in &fresh {
        let u = (m.project.clone(), m.code.clone(), m.id.clone());
        if !st.units.contains(&u) {
            st.units.push(u);
        }
    }
    undo(conn, st)?;
    let space = space(conn)?;
    if st.ltx.is_none() {
        st.ltx = Some(new_ltx().ok_or_else(|| internal("SYNC_RANDOM", "取不到系统随机数"))?);
    }
    let hlc =
        clock::alloc(conn, st)?.ok_or_else(|| internal("SYNC_NO_SPACE", "本机没有加入机器空间"))?;
    let scopes = conn
        .prepare("SELECT project_id, scope FROM sync_scope")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<HashSet<(String, String)>>>()?;
    let own: HashSet<i64> = fresh.iter().chain(&kept).map(|m| m.rowid).collect();
    let foreign = foreign(conn, &own)?;
    // 暂扣按项目（评审 R3）：项目里有不属于本事务的标脏，说明它的本机行里有没发布的外部修改。ATM 在这个项目里
    // 的任何输出——镜像、闭包、事件载荷、从别的行派生的值（摘要草稿、会话复制、未改列的标题……）——都可能带着它，
    // 所以本事务在这个项目里什么都不发。这些行在事务里不会变（单写者；本连接插的行都是自己的），所以一个项目
    // 在整个事务里要么一直暂扣、要么一直不暂扣，后一次 flush 不会撤回前一次发出的内容。
    let mut held: BTreeSet<String> = foreign.iter().map(|u| u.0.clone()).collect();
    if !held.is_empty() && kb_from_held(conn, st, &held)? {
        held.insert(String::new());
    }
    if let Some(p) = held.intersection(&st.published).next() {
        return Err(internal(
            "SYNC_QUARANTINE_CHANGED",
            format!("项目 {p} 在本事务里先发布、后暂扣"),
        ));
    }
    let mut dirty = Vec::new();
    for (project, code, id_text) in st.units.clone() {
        st.projects.insert(project.clone());
        if held.contains(&project) {
            continue;
        }
        let id: Value = serde_json::from_str(&id_text)
            .map_err(|e| internal("SYNC_UNIT_ID", format!("{code} {id_text}：{e}")))?;
        let unit = units::unit(&code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", code.clone()))?;
        if unit.merge == Merge::Event {
            event(conn, st, &project, &id)?;
        } else {
            dirty.push((project, unit, id));
        }
    }
    let mut planner = Planner::new(conn, space.site, hlc, scopes);
    planner.run(st, &dirty)?;
    let touched = apply(conn, st, planner.plan)?;
    st.published.extend(st.ops.keys().cloned());
    st.published.extend(st.ev.keys().cloned());
    keep_marks(conn, st, fresh.into_iter().chain(kept), &held, &foreign)?;
    for project in st.projects.clone() {
        records::write(conn, st, &space, &project)?;
    }
    Ok(touched)
}

/// 跨范围来源（评审 R4-P1-01）：知识库修订的 `publishedBy` 带着作者会话所在项目的 `projectId` 与会话的
/// `agentId`（`service/src/knowledge.rs` 的 Agent 保存）。作者项目暂扣时，这个 `agentId` 可能正是外部改过的值，
/// 所以本事务写到的知识条目只要有一条的作者来自暂扣项目，知识库（项目 `""`）就整体暂扣。暂扣留下的标脏让知识库
/// 在以后的事务里继续暂扣，直到用户处理，所以之后再改这条知识也不会把这个作者带出去。
/// 这是生产代码里唯一从别的项目复制值进复制单元的路径（核对见 WI-03 r4 回应的通道表）。
fn kb_from_held(
    conn: &Connection,
    st: &TxState,
    held: &BTreeSet<String>,
) -> rusqlite::Result<bool> {
    let Some(kb) = units::unit("kb") else {
        return Ok(false);
    };
    for (project, code, id_text) in &st.units {
        if !project.is_empty() || code != kb.code {
            continue;
        }
        let id: Value = serde_json::from_str(id_text)
            .map_err(|e| internal("SYNC_UNIT_ID", format!("{code} {id_text}：{e}")))?;
        let Some(row) = units::read_row(conn, kb, project, &id, None)? else {
            continue;
        };
        let source = row
            .mirror
            .get("snapshot")
            .and_then(|s| s.pointer("/publishedBy/projectId"))
            .and_then(Value::as_str);
        if source.is_some_and(|p| held.contains(p)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 把本事务写过的原始状态恢复成事务开始时的样子（重算之前）。
fn undo(conn: &Connection, st: &mut TxState) -> rusqlite::Result<()> {
    for slot in std::mem::take(&mut st.wrote_heads) {
        match st.base.get(&slot).cloned().flatten() {
            Some(h) => write_head(conn, &slot.0, &slot.1, &h)?,
            None => {
                conn.execute(
                    "DELETE FROM sync_heads WHERE project_id = ?1 AND unit_key = ?2",
                    [&slot.0, &slot.1],
                )?;
            }
        }
    }
    for (slot, rev) in std::mem::take(&mut st.versions) {
        conn.execute(
            "DELETE FROM sync_versions WHERE project_id = ?1 AND unit_key = ?2 AND rev = ?3",
            params![slot.0, slot.1, rev],
        )?;
    }
    for slot in std::mem::take(&mut st.wrote_acts) {
        match st.acts_base.get(&slot).cloned().flatten() {
            Some(a) => write_acts(conn, &slot, &a)?,
            None => {
                conn.execute(
                    "DELETE FROM sync_acts WHERE project_id = ?1 AND unit_key = ?2",
                    [&slot.0, &slot.1],
                )?;
            }
        }
    }
    for slot in std::mem::take(&mut st.known_added) {
        conn.execute(
            "DELETE FROM sync_known WHERE project_id = ?1 AND unit_key = ?2",
            [&slot.0, &slot.1],
        )?;
    }
    for slot in std::mem::take(&mut st.rows_added) {
        conn.execute(
            "DELETE FROM sync_rows WHERE project_id = ?1 AND unit_key = ?2",
            [&slot.0, &slot.1],
        )?;
    }
    st.ops.clear();
    st.ev.clear();
    Ok(())
}

/// 计划里的单元按顺序写进原始状态与本事务的 op。
fn apply(
    conn: &Connection,
    st: &mut TxState,
    mut plan: plan::Plan,
) -> rusqlite::Result<Vec<Touched>> {
    let mut touched = Vec::new();
    for slot in plan.order {
        let p = plan.items.remove(&slot).expect("planned");
        let (project, key) = (&slot.0, &slot.1);
        match p.effect {
            Effect::Head(h) => {
                write_head(conn, project, key, &h)?;
                st.wrote_heads.insert(slot.clone());
                conn.execute(
                    "INSERT OR REPLACE INTO sync_versions (project_id, unit_key, rev, base, seen_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![project, key, h.rev, h.base, now_ms()],
                )?;
                st.versions.insert(slot.clone(), h.rev);
            }
            Effect::Acts(a) => {
                write_acts(conn, &slot, &a)?;
                st.wrote_acts.insert(slot.clone());
            }
            Effect::Fact(r, row) => {
                conn.execute(
                    "INSERT INTO sync_rows (project_id, unit_key, r, row_json) VALUES (?1, ?2, ?3, ?4)",
                    params![project, key, r, row],
                )?;
                st.rows_added.insert(slot.clone());
            }
            Effect::Keep => {}
        }
        let group = units::group_key(p.unit.code, key, &p.id);
        st.ops
            .entry(project.clone())
            .or_default()
            .put(key.clone(), group, p.op);
        let added = conn.execute(
            "INSERT OR IGNORE INTO sync_known (project_id, unit_key) VALUES (?1, ?2)",
            [project, key],
        )?;
        if added == 1 {
            st.known_added.insert(slot.clone());
        }
        touched.push(Touched {
            project_id: project.clone(),
            unit_type: p.unit.code,
            id: p.id,
        });
    }
    Ok(touched)
}

/// 暂扣项目里本连接标过脏的单元（含事件）各留一行标脏，好让以后的事务和 [`super::withheld`] 认出它们；这个单元
/// 已经有别的行（外部的或以前暂扣的）就不用再留。没暂扣的项目删掉本连接的行。
///
/// 一个项目在整个事务里暂扣与否不变（见 [`run`]），所以本事务任何一次 flush 标过的单元都在 `rows`（本次新标的
/// 加上以前留下的）里：前面 flush 发出过的单元所在的项目不会在后面变成暂扣（评审 R3-P1-02）。
fn keep_marks(
    conn: &Connection,
    st: &mut TxState,
    rows: impl Iterator<Item = Mark>,
    held: &BTreeSet<String>,
    foreign: &HashSet<(String, String, String)>,
) -> rusqlite::Result<()> {
    let (mut keep, mut drop) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    for m in rows {
        let unit = (m.project.clone(), m.code.clone(), m.id.clone());
        if held.contains(&m.project) && !foreign.contains(&unit) && seen.insert(unit) {
            keep.push(m.rowid);
        } else {
            drop.push(m.rowid);
        }
    }
    delete_marks(conn, &drop)?;
    keep.sort_unstable();
    st.kept = keep;
    Ok(())
}

fn event(conn: &Connection, st: &mut TxState, project: &str, id: &Value) -> rusqlite::Result<()> {
    let id = id
        .as_str()
        .ok_or_else(|| internal("SYNC_UNIT_ID", format!("$ev {id}")))?;
    if let Some((seq, ev)) = units::read_event(conn, project, id)? {
        st.ev.entry(project.to_owned()).or_default().insert(seq, ev);
    }
    Ok(())
}

fn write_head(conn: &Connection, project: &str, key: &str, h: &Head) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO sync_heads (project_id, unit_key, rev, base, cr, deleted, mirror_json, o_ref)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![project, key, h.rev, h.base, h.cr, h.deleted, h.mirror_json, h.o_ref],
    )?;
    Ok(())
}

fn write_acts(conn: &Connection, slot: &Slot, acts: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO sync_acts (project_id, unit_key, mirror_json) VALUES (?1, ?2, ?3)",
        params![slot.0, slot.1, acts],
    )?;
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
