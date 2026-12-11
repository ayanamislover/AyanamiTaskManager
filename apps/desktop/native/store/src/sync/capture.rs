//! flush 的捕获部分（§6.1.2）：读 `sync_dirty`，按单元生成 op、写原始状态（`sync_heads` / `sync_versions` /
//! `sync_acts` / `sync_rows`）、引用闭包、事件，最后交给 [`super::records`] 拆分写进发件表。

use atm_sync_protocol::desk::ids::{Hlc, Rev, new_ltx};
use atm_sync_protocol::desk::record::{Body, Op, OpKind, Row};
use atm_sync_protocol::desk::units::{unit_digest, unit_key};
use atm_sync_protocol::jcs;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashSet};

use super::state::{Head, TxState};
use super::units::{self, Current};
use super::{Touched, clock, internal, protocol, records};
use crate::sync_schema::{Merge, Unit};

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

/// 一次 flush 的上下文。
struct Cx<'c> {
    conn: &'c Connection,
    space: Space,
    hlc: Hlc,
    scopes: HashSet<(String, String)>,
    projects: BTreeSet<String>,
    touched: Vec<Touched>,
}

impl Cx<'_> {
    fn open(&self, project: &str, scope: &str) -> bool {
        self.scopes
            .contains(&(project.to_owned(), scope.to_owned()))
    }
}

/// `sync_dirty` 里 rowid 为 `marks` 的行，按 rowid 顺序，同一单元只留第一次。
fn own_marks(conn: &Connection, marks: &[i64]) -> rusqlite::Result<Vec<(String, String, String)>> {
    let mut rows: Vec<(i64, String, String, String)> = Vec::new();
    for chunk in marks.chunks(500) {
        let list = chunk
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut st = conn.prepare(&format!(
            "SELECT rowid, project_id, unit_type, unit_id FROM sync_dirty WHERE rowid IN ({list})"
        ))?;
        let got = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        for row in got {
            rows.push(row?);
        }
    }
    rows.sort_by_key(|r| r.0);
    let mut seen = HashSet::new();
    Ok(rows
        .into_iter()
        .map(|(_, p, u, id)| (p, u, id))
        .filter(|k| seen.insert(k.clone()))
        .collect())
}

fn delete_marks(conn: &Connection, marks: &[i64]) -> rusqlite::Result<()> {
    for chunk in marks.chunks(500) {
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

/// 落账。`marks` 是本连接本事务插进 `sync_dirty` 的 rowid：只认这些行，别的连接（没注册钩子的外部写入）
/// 留下的行不读、不删（ADR §2.1「直接改库」不同步，R1-P1-01）。返回本次捕获的单元（投影的输入）。
pub(crate) fn run(
    conn: &Connection,
    st: &mut TxState,
    marks: &[i64],
) -> rusqlite::Result<Vec<Touched>> {
    let dirty = own_marks(conn, marks)?;
    if dirty.is_empty() {
        // 标志为真、行却都不在了：保存点里标的脏行被 ROLLBACK TO 撤掉了。没有要落账的，只清标志。
        return Ok(Vec::new());
    }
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
    let mut cx = Cx {
        conn,
        space,
        hlc,
        scopes,
        projects: BTreeSet::new(),
        touched: Vec::new(),
    };
    for (project, code, id_text) in dirty {
        let id: Value = serde_json::from_str(&id_text)
            .map_err(|e| internal("SYNC_UNIT_ID", format!("{code} {id_text}：{e}")))?;
        let unit = units::unit(&code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", code.clone()))?;
        cx.projects.insert(project.clone());
        if unit.merge == Merge::Event {
            event(&mut cx, st, &project, &id)?;
        } else {
            capture(&mut cx, st, &project, unit, &id)?;
        }
    }
    delete_marks(conn, marks)?;
    for project in &cx.projects {
        records::write(conn, st, &cx.space, project)?;
    }
    Ok(cx.touched)
}

fn event(cx: &mut Cx<'_>, st: &mut TxState, project: &str, id: &Value) -> rusqlite::Result<()> {
    let id = id
        .as_str()
        .ok_or_else(|| internal("SYNC_UNIT_ID", format!("$ev {id}")))?;
    if let Some((seq, ev)) = units::read_event(cx.conn, project, id)? {
        st.ev.entry(project.to_owned()).or_default().insert(seq, ev);
    }
    Ok(())
}

fn read_head(conn: &Connection, project: &str, key: &str) -> rusqlite::Result<Option<Head>> {
    conn.query_row(
        "SELECT rev, base, cr, deleted, mirror_json, o_ref FROM sync_heads WHERE project_id = ?1 AND unit_key = ?2",
        [project, key],
        |r| {
            Ok(Head {
                rev: r.get(0)?,
                base: r.get(1)?,
                cr: r.get(2)?,
                deleted: r.get(3)?,
                mirror_json: r.get(4)?,
                o_ref: r.get(5)?,
            })
        },
    )
    .optional()
}

fn write_head(conn: &Connection, project: &str, key: &str, h: &Head) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO sync_heads (project_id, unit_key, rev, base, cr, deleted, mirror_json, o_ref)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![project, key, h.rev, h.base, h.cr, h.deleted, h.mirror_json, h.o_ref],
    )?;
    Ok(())
}

fn parse_rev(s: &str) -> rusqlite::Result<Rev> {
    Rev::parse(s).map_err(protocol)
}

fn text(v: &Value) -> rusqlite::Result<String> {
    jcs::to_string(v).map_err(protocol)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// 一个标脏的单元（或闭包要补发、当前没有头版本的目标）按本机当前行生成 op。
fn capture(
    cx: &mut Cx<'_>,
    st: &mut TxState,
    project: &str,
    unit: &'static Unit,
    id: &Value,
) -> rusqlite::Result<()> {
    let key = unit_key(unit.code, id).map_err(protocol)?;
    let row = units::read_row(cx.conn, unit, project, id, Some(cx.space.site))?;
    // 守卫④：范围在 flush 时已经关了的单元不进发件表（触发器只在标脏那一刻看范围）。
    let scope = row
        .as_ref()
        .map_or_else(|| units::static_scope(unit), |r| r.scope.clone());
    if !cx.open(project, &scope) {
        return Ok(());
    }
    let op = match unit.merge {
        Merge::L => match capture_l(cx, st, project, unit, id, &key, row.as_ref())? {
            Some(op) => op,
            None => return Ok(()),
        },
        Merge::M => match capture_m(cx, st, project, unit, id, &key, row.as_ref())? {
            Some(op) => op,
            None => return Ok(()),
        },
        Merge::A => match row.as_ref() {
            Some(row) => capture_a(cx, project, unit, id, &key, row, false)?,
            None => return Ok(()),
        },
        Merge::Event => return Ok(()),
    };
    emit(cx, st, project, unit, id, key, op, row.map(|r| r.mirror))
}

/// 放进本事务的 op、记进 `sync_known`、按引用闭包补发目标。
#[allow(clippy::too_many_arguments)]
fn emit(
    cx: &mut Cx<'_>,
    st: &mut TxState,
    project: &str,
    unit: &'static Unit,
    id: &Value,
    key: String,
    op: Op,
    mirror: Option<Map<String, Value>>,
) -> rusqlite::Result<()> {
    let group = units::group_key(unit.code, &key, id);
    st.ops
        .entry(project.to_owned())
        .or_default()
        .put(key.clone(), group, op);
    cx.conn.execute(
        "INSERT OR IGNORE INTO sync_known (project_id, unit_key) VALUES (?1, ?2)",
        [project, key.as_str()],
    )?;
    cx.touched.push(Touched {
        project_id: project.to_owned(),
        unit_type: unit.code,
        id: id.clone(),
    });
    if let Some(mirror) = mirror {
        for (target, tid) in units::references(unit.code, id, &mirror) {
            ensure(cx, st, project, target, &tid)?;
        }
    }
    // 同一业务行的另一组从没发过时一起发出（接收方新建行要两组；编号单元与事实同事务，§4）。
    for companion in units::companions(unit.code) {
        ensure(cx, st, project, companion, id)?;
    }
    Ok(())
}

fn capture_l(
    cx: &mut Cx<'_>,
    st: &mut TxState,
    project: &str,
    unit: &'static Unit,
    id: &Value,
    key: &str,
    row: Option<&Current>,
) -> rusqlite::Result<Option<Op>> {
    let slot = (project.to_owned(), key.to_owned());
    if !st.base.contains_key(&slot) {
        let head = read_head(cx.conn, project, key)?;
        st.base.insert(slot.clone(), head);
    }
    let b0 = st.base[&slot].clone();
    let mirror = row.map(|r| Value::Object(r.mirror.clone()));
    let dg = unit_digest(unit.code, id, mirror.as_ref()).map_err(protocol)?;
    let forced = st.touched.contains(&slot);
    // 改了又改回原值：恢复事务开始时的头版本，撤掉本事务写的版本元数据与 op，就当没改。
    if let Some(b0) = &b0
        && parse_rev(&b0.rev)?.digest == dg
        && !forced
    {
        write_head(cx.conn, project, key, b0)?;
        drop_version(cx.conn, st, &slot)?;
        if let Some(ops) = st.ops.get_mut(project) {
            ops.remove(key);
        }
        return Ok(None);
    }
    let rev = Rev {
        hlc: cx.hlc,
        site: cx.space.site,
        digest: dg,
    };
    let base = b0.as_ref().map(|b| parse_rev(&b.rev)).transpose()?;
    let cr = match b0.as_ref().and_then(|b| b.cr.as_deref()) {
        Some(cr) => Some(parse_rev(cr)?),
        None => units::numbered(unit.code).then_some(rev),
    };
    let head = Head {
        rev: rev.to_string(),
        base: base.map(|b| b.to_string()),
        cr: cr.map(|c| c.to_string()),
        deleted: mirror.is_none(),
        mirror_json: mirror.as_ref().map(text).transpose()?,
        o_ref: None,
    };
    write_head(cx.conn, project, key, &head)?;
    drop_version(cx.conn, st, &slot)?;
    cx.conn.execute(
        "INSERT OR REPLACE INTO sync_versions (project_id, unit_key, rev, base, seen_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![project, key, head.rev, head.base, now_ms()],
    )?;
    st.versions.insert(slot, head.rev.clone());
    let body = match mirror {
        Some(Value::Object(m)) => Body::Mirror(m),
        _ => Body::Deleted,
    };
    Ok(Some(Op {
        t: unit.code.to_owned(),
        id: id.clone(),
        kind: OpKind::L {
            r: rev,
            b: base,
            cr,
            body,
        },
        fw: false,
        extra: Map::new(),
    }))
}

fn drop_version(
    conn: &Connection,
    st: &mut TxState,
    slot: &(String, String),
) -> rusqlite::Result<()> {
    if let Some(rev) = st.versions.remove(slot) {
        conn.execute(
            "DELETE FROM sync_versions WHERE project_id = ?1 AND unit_key = ?2 AND rev = ?3",
            params![slot.0, slot.1, rev],
        )?;
    }
    Ok(())
}

/// 字符串按字典序，数字按数值，NULL 最小（§4「M」）。
fn larger(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (_, Value::Null) => !a.is_null(),
        (Value::Null, _) => false,
        (Value::String(x), Value::String(y)) => x > y,
        (Value::Number(x), Value::Number(y)) => x.as_f64() > y.as_f64(),
        _ => false,
    }
}

/// M 单元（§6.1.2「M」）：op 是本行最终的非空复制列；`sync_acts` = 事务开始前的值与它逐列取最大。
/// 同一事务里多次 flush 每次都从事务前的值重算，所以本机原始状态等于「已发出的 ⊔ 这次发出的」。
fn capture_m(
    cx: &mut Cx<'_>,
    st: &mut TxState,
    project: &str,
    unit: &'static Unit,
    id: &Value,
    key: &str,
    row: Option<&Current>,
) -> rusqlite::Result<Option<Op>> {
    let Some(row) = row else { return Ok(None) };
    let m: Map<String, Value> = row
        .mirror
        .iter()
        .filter(|(_, v)| !v.is_null())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let slot = (project.to_owned(), key.to_owned());
    if !st.acts_base.contains_key(&slot) {
        let before: Option<String> = cx
            .conn
            .query_row(
                "SELECT mirror_json FROM sync_acts WHERE project_id = ?1 AND unit_key = ?2",
                [project, key],
                |r| r.get(0),
            )
            .optional()?;
        st.acts_base.insert(slot.clone(), before);
    }
    let stored = st.acts_base[&slot].clone();
    let mut acts: Map<String, Value> = match stored {
        Some(s) => serde_json::from_str(&s)
            .map_err(|e| internal("SYNC_STATE", format!("sync_acts {key}：{e}")))?,
        None => Map::new(),
    };
    for (k, v) in &m {
        if acts.get(k).is_none_or(|old| larger(v, old)) {
            acts.insert(k.clone(), v.clone());
        }
    }
    cx.conn.execute(
        "INSERT OR REPLACE INTO sync_acts (project_id, unit_key, mirror_json) VALUES (?1, ?2, ?3)",
        params![project, key, text(&Value::Object(acts))?],
    )?;
    Ok(Some(Op {
        t: unit.code.to_owned(),
        id: id.clone(),
        kind: OpKind::M { m },
        fw: false,
        extra: Map::new(),
    }))
}

/// A 单元的事实：已在 `sync_rows` 里就原样沿用（创建它的 rev 不变），否则按本事务的 hlc 新建。
fn capture_a(
    cx: &mut Cx<'_>,
    project: &str,
    unit: &'static Unit,
    id: &Value,
    key: &str,
    row: &Current,
    fw: bool,
) -> rusqlite::Result<Op> {
    let stored: Option<(String, String)> = cx
        .conn
        .query_row(
            "SELECT r, row_json FROM sync_rows WHERE project_id = ?1 AND unit_key = ?2",
            [project, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (r, a) = match stored {
        Some((r, a)) => (
            parse_rev(&r)?,
            serde_json::from_str::<Map<String, Value>>(&a)
                .map_err(|e| internal("SYNC_STATE", format!("sync_rows {key}：{e}")))?,
        ),
        None => {
            let a = Value::Object(row.mirror.clone());
            let r = Rev {
                hlc: cx.hlc,
                site: cx.space.site,
                digest: unit_digest(unit.code, id, Some(&a)).map_err(protocol)?,
            };
            cx.conn.execute(
                "INSERT INTO sync_rows (project_id, unit_key, r, row_json) VALUES (?1, ?2, ?3, ?4)",
                params![project, key, r.to_string(), text(&a)?],
            )?;
            (r, row.mirror.clone())
        }
    };
    Ok(Op {
        t: unit.code.to_owned(),
        id: id.clone(),
        kind: OpKind::A {
            r,
            row: Row::Inline(a),
        },
        fw,
        extra: Map::new(),
    })
}

/// 引用闭包（§4）：目标不在 `sync_known`、也不在本事务的 op 里时，把它的当前状态一起发出。
/// 有头版本（或事实）就原样补发、带 `fw: 1`（§6.1.4）；从没同步过的就是本机的新版本。递归。
fn ensure(
    cx: &mut Cx<'_>,
    st: &mut TxState,
    project: &str,
    code: &'static str,
    id: &Value,
) -> rusqlite::Result<()> {
    let key = unit_key(code, id).map_err(protocol)?;
    if st.ops.get(project).is_some_and(|o| o.contains(&key)) {
        return Ok(());
    }
    let known: bool = cx.conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sync_known WHERE project_id = ?1 AND unit_key = ?2)",
        [project, key.as_str()],
        |r| r.get(0),
    )?;
    if known {
        return Ok(());
    }
    let unit = units::unit(code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", code))?;
    forward(cx, st, project, unit, id, &key)
}

fn forward(
    cx: &mut Cx<'_>,
    st: &mut TxState,
    project: &str,
    unit: &'static Unit,
    id: &Value,
    key: &str,
) -> rusqlite::Result<()> {
    let row = units::read_row(cx.conn, unit, project, id, Some(cx.space.site))?;
    match unit.merge {
        Merge::L => {
            let Some(head) = read_head(cx.conn, project, key)? else {
                // 从没同步过：行不在（悬空引用，例如没有外键的 session_id）就不发，否则是本机的新版本。
                return match row {
                    Some(_) => capture(cx, st, project, unit, id),
                    None => Ok(()),
                };
            };
            let scope = row
                .as_ref()
                .map_or_else(|| units::static_scope(unit), |r| r.scope.clone());
            if !cx.open(project, &scope) {
                return Ok(());
            }
            let body = match &head.mirror_json {
                Some(m) if !head.deleted => Body::Mirror(
                    serde_json::from_str(m)
                        .map_err(|e| internal("SYNC_STATE", format!("sync_heads {key}：{e}")))?,
                ),
                _ => Body::Deleted,
            };
            let mirror = match &body {
                Body::Mirror(m) => Some(m.clone()),
                _ => None,
            };
            let op = Op {
                t: unit.code.to_owned(),
                id: id.clone(),
                kind: OpKind::L {
                    r: parse_rev(&head.rev)?,
                    b: head.base.as_deref().map(parse_rev).transpose()?,
                    cr: head.cr.as_deref().map(parse_rev).transpose()?,
                    body,
                },
                fw: true,
                extra: Map::new(),
            };
            emit(cx, st, project, unit, id, key.to_owned(), op, mirror)
        }
        Merge::A => {
            let Some(row) = row else { return Ok(()) };
            if !cx.open(project, &row.scope) {
                return Ok(());
            }
            let has_fact: bool = cx.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sync_rows WHERE project_id = ?1 AND unit_key = ?2)",
                [project, key],
                |r| r.get(0),
            )?;
            let op = capture_a(cx, project, unit, id, key, &row, has_fact)?;
            emit(
                cx,
                st,
                project,
                unit,
                id,
                key.to_owned(),
                op,
                Some(row.mirror),
            )
        }
        // M 单元（wia）不是任何引用的目标。
        Merge::M | Merge::Event => Ok(()),
    }
}
