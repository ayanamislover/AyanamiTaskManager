//! flush 的捕获部分（§6.1.2）：取走本连接的 `sync_dirty` 行，交给 [`super::plan`] 算出要发的单元，写进原始状态
//! （`sync_heads` / `sync_versions` / `sync_acts` / `sync_rows` / `sync_known`），事件收进本事务，最后交给
//! [`super::records`] 拆分写进发件表。
//!
//! 同一事务里每次 flush 都整体重算：先把本事务写过的原始状态恢复成事务开始时的样子，再按本事务标过脏的全部单元
//! 重新计划，结果只取决于「事务开始时的原始状态 + 事务末尾的本机行」（改了又改回、M 单元的中间值都不留下）。

use atm_sync_protocol::desk::ids::new_ltx;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::collections::HashSet;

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

/// 取走 `sync_dirty` 里这些 rowid 的行（按标脏顺序）。行已经不在的跳过：保存点里标的被 ROLLBACK TO 撤掉了。
fn take_marks(
    conn: &Connection,
    rowids: &[i64],
) -> rusqlite::Result<Vec<(String, String, String)>> {
    let mut st = conn.prepare(
        "DELETE FROM sync_dirty WHERE rowid = ?1 RETURNING project_id, unit_type, unit_id",
    )?;
    let mut units = Vec::new();
    for rowid in rowids {
        units.extend(
            st.query_row([rowid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?,
        );
    }
    Ok(units)
}

/// 落账。`rowids` 是本连接自上次 flush 以来插进 `sync_dirty` 的行：只认这些，别的连接留下的不读、不删（由
/// [`super::lifecycle::adopt`] 收走）。返回本次发出的单元（投影的输入）。
pub(crate) fn run(
    conn: &Connection,
    st: &mut TxState,
    rowids: &[i64],
) -> rusqlite::Result<Vec<Touched>> {
    let fresh = take_marks(conn, rowids)?;
    if fresh.is_empty() {
        // 标志为真、行却都不在了：没有要落账的，只清标志。
        return Ok(Vec::new());
    }
    for u in fresh {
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
    let mut dirty = Vec::new();
    for (project, code, id_text) in st.units.clone() {
        st.projects.insert(project.clone());
        let id: Value = serde_json::from_str(&id_text)
            .map_err(|e| internal("SYNC_UNIT_ID", format!("{code} {id_text}：{e}")))?;
        let unit = units::unit(&code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", code.clone()))?;
        if unit.merge == Merge::Event {
            event(conn, st, &project, &id)?;
        } else {
            dirty.push((project, unit, id));
        }
    }
    let mut planner = Planner::new(conn, space.site, hlc, scopes, st.republish.clone());
    planner.run(st, &dirty)?;
    planner.inject(st)?;
    planner.force(st)?;
    let touched = apply(conn, st, planner.plan)?;
    for project in st.projects.clone() {
        records::write(conn, st, &space, &project)?;
    }
    Ok(touched)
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

fn event(conn: &Connection, st: &mut TxState, project: &str, id: &Value) -> rusqlite::Result<()> {
    let id = id
        .as_str()
        .ok_or_else(|| internal("SYNC_UNIT_ID", format!("$ev {id}")))?;
    if let Some((seq, ev)) = units::read_event(conn, project, id)? {
        st.ev.entry(project.to_owned()).or_default().insert(seq, ev);
    }
    Ok(())
}

pub(crate) fn write_head(
    conn: &Connection,
    project: &str,
    key: &str,
    h: &Head,
) -> rusqlite::Result<()> {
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
