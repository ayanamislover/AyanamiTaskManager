//! 物化（§6.2「物化」）：先把本事务的全部 op 合并进原始状态（[`super::view`]），再按业务行统一规划，不逐 op 写
//! 业务表。规划是只读的：`INCOMPLETE`（新建的行缺组成单元）与 `NUMBER`（编号相撞）都在规划时判出，判出就整事务
//! 暂存，库里什么都没动。
//!
//! | 业务行 | 由哪些单元拼成 |
//! | --- | --- |
//! | `work_items` | 同 id 的 `wic`、`wis`（必需）与 `wia`（有就取，逐列取较大） |
//! | `agent_sessions` | `ses`（必需）与 `sesx`（有就取）；不复制的 NOT NULL 列按 §4「会话」补 |
//! | `review_requests` / `review_submissions` | 生效请求、生效提交（[`super::review`]） |
//! | 知识条目 | `kb`：新建条目（ID 优先 `origin_id`）或追加修订（§4「知识」） |
//! | `shf` | `work_item_shelf`；对方的动静把它带回来时怎么办见 [`super::shelf`] |
//! | `ack`、`ali` | `sync_conflict_acks`、`sync_aliases` |
//! | 其余 | 一个单元一行 |

use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};
use serde_json::{Map, Value, json};

use super::super::units;
use super::review::{self, Group};
use super::shelf;
use super::view::View;
use crate::search::index_knowledge_entry;

/// 一个单表业务行的写法。
#[derive(Clone, Debug)]
pub(super) struct Row {
    pub table: &'static str,
    pub id: String,
    /// 复制列：插入与更新都写。
    pub cols: Vec<(String, Value)>,
    /// M 单元的列：有值才写（`COALESCE`），没有就保留本机值。
    pub keep: Vec<(String, Value)>,
    /// 不复制的 NOT NULL 列：只在新建时补。
    pub on_insert: Vec<(&'static str, Value)>,
    /// 更新时另外写的不复制列（远端会话关闭后的占位 `connection_state`）。
    pub on_update: Vec<(&'static str, Value)>,
}

#[derive(Clone, Debug)]
pub(super) enum Write {
    Row(Row),
    Project(Map<String, Value>),
    Rel {
        ids: [String; 3],
        created_at: Option<Value>,
    },
    /// 只增事实（`pu`）：已存在就跳过。
    Fact(&'static str, Map<String, Value>),
    Review(Group),
    Knowledge {
        slug: String,
        mirror: Map<String, Value>,
        head: bool,
    },
    /// 搁置：任务与那一行；没有行就是拿回来了。
    Shelf(String, Option<Map<String, Value>>),
    Ack(String),
    Alias(String, String, Map<String, Value>),
}

/// 物化后带编号的业务行（`NUMBER` 判断与改号的输入）。
#[derive(Clone, Debug)]
pub(super) struct Numbered {
    pub table: &'static str,
    /// 编号单元（`wic`、`obj`、`ms`、`blk`、`rec`、`rrn`、`rsn`）。
    pub code: &'static str,
    pub id: String,
    pub local_no: i64,
}

#[derive(Default, Debug)]
pub(super) struct Plan {
    pub writes: Vec<Write>,
    pub numbered: Vec<Numbered>,
    /// 规划时就确定要删掉的业务行（评审组换生效者）：它们占的编号随之让出。
    pub freed: Vec<(&'static str, String)>,
}

pub(super) fn sql(v: &Value) -> Sql {
    match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .map(Sql::Integer)
            .unwrap_or_else(|| Sql::Real(n.as_f64().unwrap_or(0.0))),
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    }
}

fn columns(code: &str, m: &Map<String, Value>) -> Vec<(String, Value)> {
    units::unit(code)
        .map(|u| u.columns)
        .unwrap_or_default()
        .iter()
        .map(|c| ((*c).to_owned(), m.get(*c).cloned().unwrap_or(Value::Null)))
        .collect()
}

pub(super) fn project_seq(conn: &Connection, project: &str) -> rusqlite::Result<i64> {
    Ok(conn
        .query_row(
            "SELECT project_seq FROM projects WHERE id = ?1",
            [project],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

/// 新建行缺组成单元（§6.2 `INCOMPLETE`）：本事务碰到的每个组合行，必需的组合单元在合并后都要在；项目行也要在。
pub(super) fn incomplete(
    view: &View<'_>,
    ops: &[atm_sync_protocol::desk::record::Op],
) -> rusqlite::Result<Vec<Value>> {
    let mut missing = Vec::new();
    if !view.project.is_empty() {
        let here: bool = view.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE id = ?1)",
            [&view.project],
            |r| r.get(0),
        )?;
        if !here {
            missing.push(json!({"t": "prj", "id": view.project}));
        }
    }
    for op in ops {
        let need: &[&str] = match op.t.as_str() {
            "wic" | "wis" | "wia" => &["wic", "wis"],
            "rr" | "rrn" => &["rr", "rrn"],
            "rs" | "rsn" => &["rs", "rsn"],
            "ses" | "sesx" => &["ses"],
            _ => &[],
        };
        for t in need {
            let m = json!({"t": t, "id": op.id});
            if !view.live(t, &op.id)? && !missing.contains(&m) {
                missing.push(m);
            }
        }
    }
    Ok(missing)
}

fn numbered_of(
    code: &'static str,
    table: &'static str,
    id: &str,
    m: &Map<String, Value>,
) -> Option<Numbered> {
    m.get("local_no")
        .and_then(Value::as_i64)
        .map(|local_no| Numbered {
            table,
            code,
            id: id.to_owned(),
            local_no,
        })
}

/// 按本事务实际改动了原始状态的单元规划业务行（没胜出的版本、重复交付的版本不碰业务行，范围关闭期间的本机修改
/// 因此保留；没变的列逐列比较后不动）（调用前 [`incomplete`] 已经为空）。`site` 是本机 site（会话的 `origin_site`）。
///
/// 自动改号（[`super::number::AUTO_RENUMBER`]）启用时要另外标记「改号后需要按头版本重新物化」的行：那时暂存事务
/// 重试时它的编号 op 已经不会胜出，不在 `changed` 里（评审 R1-3）。
pub(super) fn plan(view: &View<'_>, site: Option<u16>) -> rusqlite::Result<Plan> {
    let mut plan = Plan::default();
    let mut done: Vec<(String, String)> = Vec::new();
    let seq = project_seq(view.conn, &view.project)?;
    for c in &view.changed {
        let id = c.id.as_str().map(str::to_owned).unwrap_or_default();
        let row_key = match c.code.as_str() {
            "wic" | "wis" | "wia" => ("work_items".to_owned(), id.clone()),
            "ses" | "sesx" => ("agent_sessions".to_owned(), id.clone()),
            "rr" | "rrn" | "rs" | "rsn" => match review::task_of(view, &c.code, &id)? {
                Some(w) => ("review".to_owned(), w),
                None => continue,
            },
            _ => (c.code.clone(), c.key.clone()),
        };
        if done.contains(&row_key) {
            continue;
        }
        done.push(row_key.clone());
        match c.code.as_str() {
            "wic" | "wis" | "wia" => work_item(view, &id, &mut plan)?,
            "ses" | "sesx" => session(view, &id, site, &mut plan)?,
            "rr" | "rrn" | "rs" | "rsn" => review::plan(view, &row_key.1, &mut plan)?,
            "prj" => {
                if let Some(m) = view.mirror("prj", &c.id)? {
                    plan.writes.push(Write::Project(m));
                }
            }
            "rel" => {
                let part = |i: usize| {
                    c.id.get(i)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                let created_at = view
                    .mirror("rel", &c.id)?
                    .map(|m| m.get("created_at").cloned().unwrap_or(Value::Null));
                plan.writes.push(Write::Rel {
                    ids: [part(0), part(1), part(2)],
                    created_at,
                });
            }
            "pu" => {
                if let Some((_, row)) = view.fact(&c.key)? {
                    plan.writes.push(Write::Fact("progress_updates", row));
                }
            }
            "kb" => {
                if let Some(m) = view.mirror("kb", &c.id)? {
                    plan.writes.push(Write::Knowledge {
                        slug: id.clone(),
                        mirror: m,
                        head: true,
                    });
                }
            }
            "shf" => plan
                .writes
                .push(Write::Shelf(id.clone(), view.mirror("shf", &c.id)?)),
            "ack" => plan.writes.push(Write::Ack(id.clone())),
            "ali" => {
                if let Some((_, row)) = view.fact(&c.key)? {
                    let part = |i: usize| {
                        c.id.get(i)
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned()
                    };
                    plan.writes.push(Write::Alias(part(0), part(1), row));
                }
            }
            code => single(view, code, &c.id, seq, &mut plan)?,
        }
    }
    for (id, m) in &view.older_kb {
        plan.writes.push(Write::Knowledge {
            slug: id.as_str().unwrap_or_default().to_owned(),
            mirror: m.clone(),
            head: false,
        });
    }
    Ok(plan)
}

fn single(
    view: &View<'_>,
    code: &str,
    id: &Value,
    seq: i64,
    plan: &mut Plan,
) -> rusqlite::Result<()> {
    let Some(unit) = units::unit(code) else {
        return Ok(());
    };
    // 非 rel 的 L 单元墓碑在接收时已拒收；这里只物化未删除的头版本。
    let Some(m) = view.mirror(code, id)? else {
        return Ok(());
    };
    let id = id.as_str().unwrap_or_default().to_owned();
    let mut on_insert = Vec::new();
    match unit.table {
        // §4：交接的 checkpoint_sequence、项目更新的 from/to_sequence 填本机当前项目序号。
        "handoffs" => on_insert.push(("checkpoint_sequence", json!(seq))),
        "project_updates" => {
            on_insert.push(("from_sequence", json!(seq)));
            on_insert.push(("to_sequence", json!(seq)));
        }
        _ => {}
    }
    if let Some(n) = numbered_of(unit.code, unit.table, &id, &m) {
        plan.numbered.push(n);
    }
    plan.writes.push(Write::Row(Row {
        table: unit.table,
        id,
        cols: columns(code, &m),
        keep: Vec::new(),
        on_insert,
        on_update: Vec::new(),
    }));
    Ok(())
}

fn work_item(view: &View<'_>, id: &str, plan: &mut Plan) -> rusqlite::Result<()> {
    let v = Value::String(id.to_owned());
    let (Some(wic), Some(wis)) = (view.mirror("wic", &v)?, view.mirror("wis", &v)?) else {
        return Ok(());
    };
    let acts = view
        .acts(
            &atm_sync_protocol::desk::units::unit_key("wia", &v).map_err(super::super::protocol)?,
        )?
        .unwrap_or_default();
    let mut cols = columns("wic", &wic);
    cols.extend(columns("wis", &wis));
    // 纯续租不发新版本（评审 min-r1 R1-1），本机租约可能比头版本里的新。领取人仍是本机同一个 session、本机租约
    // 又更晚时保留本机的，其余状态列照常按头版本（评审 min-r2 R2-4、min-r3 R3-2：只改标题、提交验收、转阻塞都
    // 不改领取人）。完成、取消、释放、转移领取改了领取人，按远端来。
    if keeps_local_lease(view, id, &wis)? {
        cols.retain(|(c, _)| c != "claim_lease_until");
    }
    if let Some(n) = numbered_of("wic", "work_items", id, &wic) {
        plan.numbered.push(n);
    }
    plan.writes.push(Write::Row(Row {
        table: "work_items",
        id: id.to_owned(),
        cols,
        keep: columns("wia", &acts),
        on_insert: Vec::new(),
        on_update: Vec::new(),
    }));
    Ok(())
}

/// 本机行的领取人与头版本里的是同一个本机 session（`origin_site IS NULL`），而且本机租约比头版本里的晚。
/// 租约是同一种格式的 UTC 时间串，按文本比较就是按时间比较。
fn keeps_local_lease(
    view: &View<'_>,
    id: &str,
    wis: &Map<String, Value>,
) -> rusqlite::Result<bool> {
    let Some(claim) = wis.get("claimed_by_session_id").and_then(Value::as_str) else {
        return Ok(false);
    };
    let remote = wis.get("claim_lease_until").and_then(Value::as_str);
    let local: Option<Option<String>> = view
        .conn
        .query_row(
            "SELECT w.claim_lease_until FROM work_items w JOIN agent_sessions s
                ON s.project_id = w.project_id AND s.id = w.claimed_by_session_id
              WHERE w.project_id = ?1 AND w.id = ?2 AND w.claimed_by_session_id = ?3
                AND s.origin_site IS NULL",
            params![view.project, id, claim],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match (local.flatten(), remote) {
        (Some(local), Some(remote)) => local.as_str() > remote,
        (Some(_), None) => true,
        (None, _) => false,
    })
}

/// §4「会话」：`origin_site` 等于本机 site 存 NULL；新建时 `work_state` 取 `sesx` 或 `IDLE`，`connection_state`
/// 按 `closed_at`，`updated_at` = `closed_at` 或 `started_at`。占位的 `connection_state` 不是在线事实。
fn session(view: &View<'_>, id: &str, site: Option<u16>, plan: &mut Plan) -> rusqlite::Result<()> {
    let v = Value::String(id.to_owned());
    let Some(mut ses) = view.mirror("ses", &v)? else {
        return Ok(());
    };
    if let (Some(site), Some(o)) = (site, ses.get("origin_site").and_then(Value::as_i64))
        && o == i64::from(site)
    {
        ses.insert("origin_site".into(), Value::Null);
    }
    let sesx = view.mirror("sesx", &v)?;
    let mut cols = columns("ses", &ses);
    if let Some(x) = &sesx {
        cols.extend(columns("sesx", x));
    }
    let closed = ses.get("closed_at").filter(|c| !c.is_null()).cloned();
    let work_state = sesx
        .as_ref()
        .and_then(|x| x.get("work_state").filter(|w| !w.is_null()).cloned())
        .unwrap_or_else(|| json!("IDLE"));
    let remote = !ses.get("origin_site").is_none_or(Value::is_null);
    let mut on_insert = vec![
        (
            "connection_state",
            json!(if closed.is_some() { "CLOSED" } else { "ONLINE" }),
        ),
        (
            "updated_at",
            closed
                .clone()
                .or_else(|| ses.get("started_at").cloned())
                .unwrap_or(Value::Null),
        ),
        ("git_available", json!(0)),
    ];
    if sesx.is_none() {
        on_insert.push(("work_state", work_state));
    }
    let on_update = if remote && closed.is_some() {
        vec![("connection_state", json!("CLOSED"))]
    } else {
        Vec::new()
    };
    plan.writes.push(Write::Row(Row {
        table: "agent_sessions",
        id: id.to_owned(),
        cols,
        keep: Vec::new(),
        on_insert,
        on_update,
    }));
    Ok(())
}

/// 有 `version` 的表（本机乐观锁版本：应用远端也加一，ADR §2.2）。
fn versioned(table: &str) -> bool {
    matches!(
        table,
        "objectives"
            | "milestones"
            | "work_items"
            | "checklist_items"
            | "blockers"
            | "records"
            | "agent_sessions"
    )
}

/// 有 `updated_at` 的表。
fn stamped(table: &str) -> bool {
    versioned(table) || matches!(table, "agents" | "project_updates")
}

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";

/// 单表行：有就逐列比较后更新（没变就不动，`version` 不加），没有就新建。
pub(super) fn upsert(conn: &Connection, project: &str, row: &Row) -> rusqlite::Result<()> {
    let t = row.table;
    let exists: bool = conn.query_row(
        &format!("SELECT EXISTS (SELECT 1 FROM {t} WHERE project_id = ?1 AND id = ?2)"),
        [project, &row.id],
        |r| r.get(0),
    )?;
    let mut args: Vec<Sql> = vec![Sql::Text(project.to_owned()), Sql::Text(row.id.clone())];
    if exists {
        let (mut sets, mut diffs) = (Vec::new(), Vec::new());
        for (c, v) in row
            .cols
            .iter()
            .map(|(c, v)| (c.as_str(), v))
            .chain(row.on_update.iter().map(|(c, v)| (*c, v)))
        {
            args.push(sql(v));
            let i = args.len();
            sets.push(format!("{c} = ?{i}"));
            diffs.push(format!("{c} IS NOT ?{i}"));
        }
        for (c, v) in &row.keep {
            args.push(sql(v));
            let i = args.len();
            sets.push(format!("{c} = coalesce(?{i}, {c})"));
            diffs.push(format!("coalesce(?{i}, {c}) IS NOT {c}"));
        }
        if versioned(t) {
            sets.push("version = version + 1".into());
        }
        if stamped(t) {
            sets.push(format!("updated_at = {NOW}"));
        }
        conn.execute(
            &format!(
                "UPDATE {t} SET {} WHERE project_id = ?1 AND id = ?2 AND ({})",
                sets.join(", "),
                diffs.join(" OR ")
            ),
            params_from_iter(args),
        )?;
        return Ok(());
    }
    let mut names = vec!["project_id".to_owned(), "id".to_owned()];
    let mut values = vec!["?1".to_owned(), "?2".to_owned()];
    for (c, v) in row
        .cols
        .iter()
        .chain(&row.keep)
        .map(|(c, v)| (c.as_str(), v))
        .chain(row.on_insert.iter().map(|(c, v)| (*c, v)))
    {
        args.push(sql(v));
        names.push(c.to_owned());
        values.push(format!("?{}", args.len()));
    }
    if stamped(t) && !names.iter().any(|n| n == "updated_at") {
        names.push("updated_at".into());
        values.push(NOW.into());
    }
    conn.execute(
        &format!(
            "INSERT INTO {t} ({}) VALUES ({})",
            names.join(", "),
            values.join(", ")
        ),
        params_from_iter(args),
    )?;
    Ok(())
}

/// 执行物化（调用方已经拿着 `sync_applying`）。
pub(super) fn execute(tx: &Transaction<'_>, project: &str, plan: &Plan) -> rusqlite::Result<()> {
    for w in &plan.writes {
        match w {
            Write::Row(row) => upsert(tx, project, row)?,
            Write::Project(m) => {
                let (name, desc) = (
                    sql(m.get("name").unwrap_or(&Value::Null)),
                    sql(m.get("description").unwrap_or(&Value::Null)),
                );
                tx.execute(
                    &format!(
                        "UPDATE projects SET name = ?2, description = ?3, version = version + 1, updated_at = {NOW}
                          WHERE id = ?1 AND (name IS NOT ?2 OR description IS NOT ?3)"
                    ),
                    params![project, name, desc],
                )?;
            }
            Write::Rel { ids, created_at } => match created_at {
                None => {
                    tx.execute(
                        "DELETE FROM work_item_relations WHERE project_id = ?1 AND source_id = ?2 AND target_id = ?3 AND relation_type = ?4",
                        params![project, ids[0], ids[1], ids[2]],
                    )?;
                }
                Some(at) => {
                    tx.execute(
                        "INSERT INTO work_item_relations (project_id, source_id, target_id, relation_type, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT (project_id, source_id, target_id, relation_type)
                         DO UPDATE SET created_at = excluded.created_at WHERE created_at IS NOT excluded.created_at",
                        params![project, ids[0], ids[1], ids[2], sql(at)],
                    )?;
                }
            },
            Write::Fact(table, row) => {
                let cols: Vec<&String> = row.keys().collect();
                let marks: Vec<String> = (0..cols.len()).map(|i| format!("?{}", i + 2)).collect();
                let mut args = vec![Sql::Text(project.to_owned())];
                args.extend(row.values().map(sql));
                tx.execute(
                    &format!(
                        "INSERT OR IGNORE INTO {table} (project_id, {}) VALUES (?1, {})",
                        cols.iter()
                            .map(|c| c.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        marks.join(", ")
                    ),
                    params_from_iter(args),
                )?;
            }
            Write::Review(g) => review::execute(tx, project, g)?,
            Write::Knowledge { slug, mirror, head } => knowledge(tx, slug, mirror, *head)?,
            Write::Shelf(task, row) => shelf::put(tx, project, task, row.as_ref())?,
            Write::Ack(id) => {
                tx.execute(
                    "INSERT OR IGNORE INTO sync_conflict_acks (project_id, conflict_id) VALUES (?1, ?2)",
                    [project, id],
                )?;
            }
            Write::Alias(old_key, entity, row) => {
                tx.execute(
                    "INSERT OR IGNORE INTO sync_aliases (project_id, old_key, entity_type, entity_id, origin_site, merged_at, src)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        project,
                        old_key,
                        sql(row.get("entity_type").unwrap_or(&Value::Null)),
                        entity,
                        sql(row.get("origin_site").unwrap_or(&Value::Null)),
                        sql(row.get("merged_at").unwrap_or(&Value::Null)),
                        sql(row.get("src").unwrap_or(&Value::Null)),
                    ],
                )?;
            }
        }
    }
    Ok(())
}

/// 修订快照里本机生成的三项（比较内容时去掉）。
fn content(snapshot: &Map<String, Value>) -> Map<String, Value> {
    let mut c = snapshot.clone();
    for k in ["id", "revision", "revisionId"] {
        c.remove(k);
    }
    c
}

/// §4「知识」：本机没有这个 slug 就新建条目（ID 优先 `origin_id`）；较新的版本追加修订并设为头，较旧的追加为
/// 非头修订（ADR D6）。内容与已有某条修订相同就不再追加（重复交付幂等）。
fn knowledge(
    tx: &Transaction<'_>,
    slug: &str,
    mirror: &Map<String, Value>,
    head: bool,
) -> rusqlite::Result<()> {
    let Some(Value::Object(snap)) = mirror.get("snapshot") else {
        return Ok(());
    };
    let mut body = snap.clone();
    let origin = body
        .remove("origin_id")
        .and_then(|v| v.as_str().map(str::to_owned));
    let archived = mirror.get("archived").and_then(Value::as_i64).unwrap_or(0);
    let entry: Option<String> = tx
        .query_row(
            "SELECT id FROM knowledge_entries WHERE slug = ?1",
            [slug],
            |r| r.get(0),
        )
        .optional()?;
    let id = match (entry, head) {
        (Some(id), _) => id,
        (None, false) => return Ok(()),
        (None, true) => {
            let taken = |id: &str| -> rusqlite::Result<bool> {
                tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM knowledge_entries WHERE id = ?1)",
                    [id],
                    |r| r.get(0),
                )
            };
            match origin {
                Some(o) if !taken(&o)? => o,
                _ => crate::events::ulid(tx)?,
            }
        }
    };
    let mut same: Option<i64> = None;
    let mut max = 0i64;
    {
        let mut st =
            // 外部工具写的快照可能存成 BLOB。
            tx.prepare("SELECT revision, CAST(snapshot AS TEXT) FROM knowledge_revisions WHERE entry_id = ?1")?;
        let rows = st.query_map([&id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (n, text) = row?;
            max = max.max(n);
            let old: Map<String, Value> = serde_json::from_str(&text).unwrap_or_default();
            if content(&old) == body {
                same = Some(n);
            }
        }
    }
    let revision = match same {
        Some(n) => n,
        None => {
            let n = max + 1;
            let rid = crate::events::ulid(tx)?;
            let mut snapshot = body.clone();
            snapshot.insert("id".into(), json!(id));
            snapshot.insert("revision".into(), json!(n));
            snapshot.insert("revisionId".into(), json!(rid));
            tx.execute(
                "INSERT INTO knowledge_revisions (entry_id, revision, revision_id, snapshot) VALUES (?1, ?2, ?3, ?4)",
                params![id, n, rid, Value::Object(snapshot).to_string()],
            )?;
            n
        }
    };
    if head {
        ensure_knowledge_meta(tx)?;
        let moved = tx.execute(
            "INSERT INTO knowledge_entries (id, slug, head_revision, version, archived) VALUES (?1, ?2, ?3, 1, ?4)
             ON CONFLICT (id) DO UPDATE SET head_revision = excluded.head_revision, archived = excluded.archived,
                 version = knowledge_entries.version + 1
             WHERE head_revision IS NOT excluded.head_revision OR archived IS NOT excluded.archived",
            params![id, slug, revision, archived],
        )?;
        index_knowledge_entry(tx, &id)?;
        // 目录可见的内容变了（新条目、换头、归档）：推进目录序号，旧的搜索游标随之失效；重复交付不推进。
        if moved > 0 {
            tx.execute("UPDATE knowledge_meta SET sequence = sequence + 1", [])?;
        }
    }
    Ok(())
}

/// 知识库身份（与第一次写知识、导入知识包同一语义）：本机还没有时，在这个事务里建（新世代，reason CREATED）。
/// 没有身份时读侧不发续页游标，按范围恢复也认不出知识库。
fn ensure_knowledge_meta(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let here: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM knowledge_meta)", [], |r| {
        r.get(0)
    })?;
    if here {
        return Ok(());
    }
    let id = crate::events::ulid(tx)?;
    let generation_id = crate::events::ulid(tx)?;
    let (generation, epoch) = crate::restore::allocate_generation(tx)
        .map_err(|e| super::super::internal("SYNC_KNOWLEDGE_META", e.to_string()))?;
    tx.execute(
        &format!(
            "INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at)
             VALUES (?1, 'KNOWLEDGE', ?2, 'CREATED', ?3, {NOW})"
        ),
        params![generation, id, epoch],
    )?;
    tx.execute(
        "INSERT INTO knowledge_meta (singleton, database_id, generation, sequence, scope_gen) VALUES (1, ?1, ?2, 0, ?3)",
        params![id, generation_id, generation],
    )?;
    Ok(())
}
