//! 应用远端修改之后的派生重算（ADR-019 §2.5、§2.6；规格 §6.5；WI-05 的最小实现，用户决定 ATM-D-796）。
//!
//! 应用器（WI-04）物化业务行之后经进程级注入点 [`atm_store::sync::set_projector`] 调 [`project`]，输入是这个事务
//! **实际改动了原始状态**的单元。同步的用途是同一个人换一台电脑接着干活，所以这里只做「接力之后本机数据正确」
//! 所需的三件事，都只针对改动过的单元：
//!
//! | 改动 | 重算 |
//! | --- | --- |
//! | `wis` T；`ck`、`blk` 所属的 T | 复核生效状态（§6.5 ②③）：**关着**（[`GATE_PROJECTION`]），接收方保持原始状态 |
//! | `wic`、`wis`、`ck`，或上面改了状态 | 本项目的进度（`computed_progress`，W-110），只写值或来源变了的行 |
//! | `wic` T（连同它 `DISCOVERED_FROM` 关系的另一端）、`DISCOVERED_FROM` 边的两端 | 任务的搜索文档（标题、描述、关系文字） |
//! | `pu`（与 `wic` 改标题） | 任务进度的搜索文档（最近一条进度） |
//! | `rec` | 记录的搜索文档 |
//!
//! 知识库（`project_id = ""`）的搜索索引在物化时已经建好（`index_knowledge_entry`），这里不管。
//!
//! 推迟、留接口不实现（ATM-D-796）：
//! - §6.5 ②③ 复核生效状态的投影整体关着（[`GATE_PROJECTION`]，协调方决定）：接力场景用不着，打开反而会让两台
//!   机器看到不同的状态（发送方 DONE、接收方 VERIFYING，例如历史导入的 DONE 任务带着没做完的检查项）。代码保留。
//! - §6.5 ①「批准针对旧版本」：服务层还不写 `review_requests.parent_checklist_digest`（恒为 NULL），照 §6.5 比较
//!   会把每一个批准都判成过期。[`stale_approval`] 恒为 `false`，补齐摘要之后在那里实现。
//! - 会话关闭释放领取（`ses.closed_at`，§6.5 ③ 第三支）、`MERGED_INCOMPLETE` 标记与 brief notice。
//! - 有效图（§6.6，环里 rev 最大的任务视为无父）：这里遇到父指针成环只是不再沿环递归，取库里的现值。
//! - 本机写入时的投影：本机写入走服务层，进度、完成门、搜索文档在同一事务里已经算好。这里只在应用远端（持有
//!   `sync_applying`）时工作，本机 flush 时返回 `false`，不改变 §6.1.1 ④ 的判断。
//! - lineage 的机器维度。
//!
//! 从未开启同步时应用器不会运行，这里也就不会被调用。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use atm_domain::keys::RecordLetter;
use atm_domain::progress::{self, ChecklistWeight, ChildProgress, Progress, ProgressSource};
use atm_domain::project_keys::ProjectKeys;
use atm_domain::work::Status;
use atm_store::search::{self, Doc};
use atm_store::sync::Touched;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};

use crate::work::core::{checklist_status, source_str};

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";

/// 复核生效状态的投影（§6.5 ②③）。关着：接收方的任务状态保持原始头，与发送方看到的一致（ATM-D-796）。
/// 打开前要先处理「历史数据里 DONE 但完成门不满足」的任务，否则两台机器会显示不同的状态。
pub const GATE_PROJECTION: bool = false;

/// 装上进程级的投影函数（服务构造时调用；已经装过时什么都不做）。
pub fn install() {
    let _ = atm_store::sync::set_projector(project);
}

/// 投影函数（[`atm_store::sync::Projector`]）。返回本机任务行的状态组或进度是否变了。
pub fn project(conn: &Connection, touched: &[Touched]) -> rusqlite::Result<bool> {
    if touched.is_empty() || !applying(conn)? {
        return Ok(false);
    }
    let mut by_project: BTreeMap<&str, Vec<&Touched>> = BTreeMap::new();
    for t in touched.iter().filter(|t| !t.project_id.is_empty()) {
        by_project.entry(&t.project_id).or_default().push(t);
    }
    let mut changed = false;
    for (p, units) in by_project {
        changed |= project_one(conn, p, &units)?;
    }
    Ok(changed)
}

fn applying(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM sync_applying)", [], |r| {
        r.get(0)
    })
}

fn column(
    conn: &Connection,
    table: &str,
    col: &str,
    project: &str,
    id: &str,
) -> rusqlite::Result<Option<String>> {
    Ok(conn
        .query_row(
            &format!("SELECT {col} FROM {table} WHERE project_id = ?1 AND id = ?2"),
            [project, id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

#[derive(Default)]
struct Affected {
    /// 复核生效状态要重看的任务。
    gate: BTreeSet<String>,
    /// 本事务物化过的任务行（版本已经加过）。
    rows: HashSet<String>,
    progress: bool,
    task_docs: BTreeSet<String>,
    progress_docs: BTreeSet<String>,
    records: BTreeSet<String>,
}

fn affected(conn: &Connection, p: &str, units: &[&Touched]) -> rusqlite::Result<Affected> {
    let mut a = Affected::default();
    for t in units {
        let id = t.id.as_str().unwrap_or_default().to_owned();
        match t.unit_type {
            "wic" => {
                a.rows.insert(id.clone());
                a.task_docs.insert(id.clone());
                // 标题改了：「工作中发现（于）…」关系另一端的文档里写着这个标题，一起刷新（评审 min-r1 R1-6）。
                a.task_docs.extend(discovered_neighbours(conn, p, &id)?);
                a.progress_docs.insert(id);
                a.progress = true;
            }
            "wis" => {
                a.rows.insert(id.clone());
                a.gate.insert(id);
                a.progress = true;
            }
            "wia" => {
                a.rows.insert(id);
            }
            "ck" | "blk" => {
                let table = if t.unit_type == "ck" {
                    "checklist_items"
                } else {
                    "blockers"
                };
                if let Some(w) = column(conn, table, "work_item_id", p, &id)? {
                    a.gate.insert(w);
                }
                a.progress |= t.unit_type == "ck";
            }
            "pu" => {
                if let Some(w) = column(conn, "progress_updates", "work_item_id", p, &id)? {
                    a.progress_docs.insert(w);
                }
            }
            "rec" => {
                a.records.insert(id);
            }
            "rel" => {
                let part = |i: usize| t.id.get(i).and_then(Value::as_str).map(str::to_owned);
                if part(2).as_deref() == Some("DISCOVERED_FROM") {
                    a.task_docs.extend(part(0));
                    a.task_docs.extend(part(1));
                }
            }
            _ => {}
        }
    }
    Ok(a)
}

/// `DISCOVERED_FROM` 关系另一端的任务（与服务层改标题时刷新的范围相同）。
fn discovered_neighbours(conn: &Connection, p: &str, id: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT CASE WHEN source_id = ?2 THEN target_id ELSE source_id END FROM work_item_relations
          WHERE project_id = ?1 AND relation_type = 'DISCOVERED_FROM' AND (source_id = ?2 OR target_id = ?2)",
    )?
    .query_map([p, id], |r| r.get(0))?
    .collect()
}

fn project_one(conn: &Connection, p: &str, units: &[&Touched]) -> rusqlite::Result<bool> {
    let a = affected(conn, p, units)?;
    let mut changed = false;
    if GATE_PROJECTION {
        for t in &a.gate {
            changed |= gate(conn, p, t)?;
        }
    }
    if a.progress || changed {
        changed |= recompute(conn, p, &a.rows)?;
    }
    if a.task_docs.is_empty() && a.progress_docs.is_empty() && a.records.is_empty() {
        return Ok(changed);
    }
    let keys = atm_store::numbering::project_keys(conn, p)?;
    for t in &a.task_docs {
        task_doc(conn, p, &keys, t)?;
    }
    for t in &a.progress_docs {
        progress_doc(conn, p, &keys, t)?;
    }
    for r in &a.records {
        record_doc(conn, p, &keys, r)?;
    }
    Ok(changed)
}

// ---------- 复核生效状态（§6.5 ②③） ----------

/// 状态组：`(status, phase, completed_at, claimed_by_session_id, claim_lease_until)`。
type StateGroup = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn raw_head(
    conn: &Connection,
    p: &str,
    code: &str,
    id: &str,
) -> rusqlite::Result<Option<Map<String, Value>>> {
    let key = format!("{code}|{}", Value::String(id.to_owned()));
    let text: Option<Option<String>> = conn
        .query_row(
            "SELECT mirror_json FROM sync_heads WHERE project_id = ?1 AND unit_key = ?2",
            [p, &key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(text
        .flatten()
        .and_then(|t| serde_json::from_str::<Map<String, Value>>(&t).ok()))
}

/// §6.5 ②：任务的全部检查项都满足（SKIPPED，或 DONE 且不要求证据或有证据，且批准没有过期），并且没有 ACTIVE
/// 阻塞（W-094）。检查项与阻塞是 L 单元，本机行就是它们的原始头。
fn satisfied(conn: &Connection, p: &str, task: &str) -> rusqlite::Result<bool> {
    let unmet: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM checklist_items WHERE project_id = ?1 AND work_item_id = ?2
                          AND NOT (status = 'SKIPPED'
                                   OR (status = 'DONE' AND (evidence_required = 0
                                       OR json_array_length(coalesce(evidence_json, '[]')) > 0))))
              OR EXISTS (SELECT 1 FROM blockers WHERE project_id = ?1 AND work_item_id = ?2 AND status = 'ACTIVE')",
        [p, task],
        |r| r.get(0),
    )?;
    if unmet {
        return Ok(false);
    }
    let mut st = conn.prepare_cached(
        "SELECT id FROM checklist_items WHERE project_id = ?1 AND work_item_id = ?2 AND status = 'DONE'",
    )?;
    let items: Vec<String> = st
        .query_map([p, task], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for k in items {
        if stale_approval(conn, p, &k)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// §6.5 ①「批准针对旧版本」。推迟（ATM-D-796）：服务层还不写 `parent_checklist_digest`，没有可比的摘要。
/// 实现时：取 `sync_rows` 里 `parent_checklist_id = K` 的全部 `rr` 事实名下 `r` 最大的 `rs`，APPROVED 且它的请求
/// 摘要不等于 `ck_digest(K 的头版本)` 即过期。
fn stale_approval(_conn: &Connection, _p: &str, _checklist_id: &str) -> rusqlite::Result<bool> {
    Ok(false)
}

fn text(m: &Map<String, Value>, c: &str) -> Option<String> {
    m.get(c).and_then(Value::as_str).map(str::to_owned)
}

/// §6.5 ③：按原始头算出本机行的状态组，与现值不同才写。
fn gate(conn: &Connection, p: &str, task: &str) -> rusqlite::Result<bool> {
    let Some(raw) = raw_head(conn, p, "wis", task)? else {
        return Ok(false);
    };
    let current: Option<StateGroup> = conn
        .query_row(
            "SELECT status, phase, completed_at, claimed_by_session_id, claim_lease_until
               FROM work_items WHERE project_id = ?1 AND id = ?2",
            [p, task],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some(current) = current else {
        return Ok(false);
    };
    let status = text(&raw, "status");
    let mut out: StateGroup = (
        status.clone(),
        text(&raw, "phase"),
        text(&raw, "completed_at"),
        text(&raw, "claimed_by_session_id"),
        text(&raw, "claim_lease_until"),
    );
    let terminal = matches!(status.as_deref(), Some("DONE" | "CANCELLED"));
    if status.as_deref() == Some("DONE") && !satisfied(conn, p, task)? {
        out.0 = Some("VERIFYING".into());
        out.1 = Some("VERIFYING".into());
        out.2 = None;
    }
    if terminal {
        out.3 = None;
        out.4 = None;
    }
    if out == current {
        return Ok(false);
    }
    conn.execute(
        &format!(
            "UPDATE work_items SET status = ?3, phase = ?4, completed_at = ?5, claimed_by_session_id = ?6,
               claim_lease_until = ?7, version = version + 1, updated_at = {NOW}
             WHERE project_id = ?1 AND id = ?2"
        ),
        params![p, task, out.0, out.1, out.2, out.3, out.4],
    )?;
    Ok(true)
}

// ---------- 进度（W-110） ----------

struct TaskRow {
    parent: Option<String>,
    status: Status,
    reported: Option<f64>,
    before: Option<Progress>,
    weight: f64,
}

fn parse_source(text: &str) -> Option<ProgressSource> {
    Some(match text {
        "CHILDREN" => ProgressSource::Children,
        "CHECKLIST" => ProgressSource::Checklist,
        "REPORTED" => ProgressSource::Reported,
        "NONE" => ProgressSource::None,
        _ => return None,
    })
}

/// 本项目全部任务按当前行重算一次（一次读入、内存里沿父子树自底向上算），只写值或来源变了的行；没被本事务物化
/// 过的行同时版本加一（与服务层 `recompute_one` 相同）。整项目重算：父指针改了时，旧父任务也要重算，而物化之后
/// 已经读不到旧父。
fn recompute(conn: &Connection, p: &str, rows: &HashSet<String>) -> rusqlite::Result<bool> {
    let mut tasks: BTreeMap<String, TaskRow> = BTreeMap::new();
    {
        let mut st = conn.prepare_cached(
            "SELECT id, parent_id, status, reported_progress, computed_progress, progress_source, weight
               FROM work_items WHERE project_id = ?1",
        )?;
        let mut q = st.query([p])?;
        while let Some(r) = q.next()? {
            let status: String = r.get(2)?;
            let Some(status) = Status::parse(&status) else {
                continue;
            };
            let source: String = r.get(5)?;
            tasks.insert(
                r.get(0)?,
                TaskRow {
                    parent: r.get(1)?,
                    status,
                    reported: r.get(3)?,
                    before: parse_source(&source).map(|source| Progress {
                        value: r.get(4).unwrap_or(0.0),
                        source,
                    }),
                    weight: r.get(6)?,
                },
            );
        }
    }
    let mut checklist: HashMap<String, Vec<ChecklistWeight>> = HashMap::new();
    {
        let mut st = conn.prepare_cached(
            "SELECT work_item_id, status, weight FROM checklist_items WHERE project_id = ?1",
        )?;
        let mut q = st.query([p])?;
        while let Some(r) = q.next()? {
            let status: String = r.get(1)?;
            if let Some(status) = checklist_status(&status) {
                checklist
                    .entry(r.get(0)?)
                    .or_default()
                    .push(ChecklistWeight {
                        status,
                        weight: r.get(2)?,
                    });
            }
        }
    }
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for (id, t) in &tasks {
        if let Some(parent) = t.parent.as_deref().filter(|p| tasks.contains_key(*p)) {
            children.entry(parent).or_default().push(id);
        }
    }
    let mut calc = Calc {
        tasks: &tasks,
        children: &children,
        checklist: &checklist,
        done: HashMap::new(),
        visiting: HashSet::new(),
    };
    let ids: Vec<&String> = tasks.keys().collect();
    for id in &ids {
        calc.eval(id);
    }
    let mut changed = false;
    for id in ids {
        let t = &tasks[id];
        let after = calc.done[id.as_str()];
        if t.before
            .is_some_and(|b| !progress::recompute_bumps_version(b, after))
        {
            continue;
        }
        let bump = i64::from(!rows.contains(id));
        conn.execute(
            &format!(
                "UPDATE work_items SET computed_progress = ?3, progress_source = ?4, version = version + ?5,
                   updated_at = CASE WHEN ?5 = 1 THEN {NOW} ELSE updated_at END
                 WHERE project_id = ?1 AND id = ?2"
            ),
            params![p, id, after.value, source_str(after.source), bump],
        )?;
        changed = true;
    }
    Ok(changed)
}

struct Calc<'a> {
    tasks: &'a BTreeMap<String, TaskRow>,
    children: &'a HashMap<&'a str, Vec<&'a str>>,
    checklist: &'a HashMap<String, Vec<ChecklistWeight>>,
    done: HashMap<&'a str, Progress>,
    visiting: HashSet<&'a str>,
}

impl<'a> Calc<'a> {
    /// 子项先算。父指针成环时（有效图推迟）环上回到已在路径上的任务就取它库里的现值。
    fn eval(&mut self, id: &'a str) -> f64 {
        if let Some(p) = self.done.get(id) {
            return p.value;
        }
        let t = &self.tasks[id];
        if !self.visiting.insert(id) {
            return t.before.map_or(0.0, |b| b.value);
        }
        let kids: Vec<&'a str> = self.children.get(id).cloned().unwrap_or_default();
        let mut list = Vec::with_capacity(kids.len());
        for c in kids {
            let value = self.eval(c);
            let child = &self.tasks[c];
            list.push(ChildProgress {
                status: child.status,
                computed_progress: value,
                weight: child.weight,
            });
        }
        let empty = Vec::new();
        let checklist = self.checklist.get(id).unwrap_or(&empty);
        let after = progress::compute(t.status, &list, checklist, t.reported);
        self.visiting.remove(id);
        self.done.insert(id, after);
        after.value
    }
}

// ---------- 搜索文档 ----------

/// 与服务层 `Work::write_search` 相同：标题、描述，加上「工作中发现（于）…」的关系文字。
fn task_doc(conn: &Connection, p: &str, keys: &ProjectKeys, id: &str) -> rusqlite::Result<()> {
    let row: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT local_no, title, description, updated_at FROM work_items WHERE project_id = ?1 AND id = ?2",
            [p, id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((no, title, description, updated_at)) = row else {
        return Ok(());
    };
    let relations: Vec<(String, i64, String, i64, String)> = conn
        .prepare_cached(
            "SELECT r.source_id, s.local_no, s.title, t.local_no, t.title
               FROM work_item_relations r
               JOIN work_items s ON s.project_id = r.project_id AND s.id = r.source_id
               JOIN work_items t ON t.project_id = r.project_id AND t.id = r.target_id
              WHERE r.project_id = ?1 AND r.relation_type = 'DISCOVERED_FROM' AND (r.source_id = ?2 OR r.target_id = ?2)
              ORDER BY r.created_at, r.source_id, r.target_id",
        )?
        .query_map([p, id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut parts = Vec::new();
    if !description.is_empty() {
        parts.push(description);
    }
    for (source, source_no, source_title, target_no, target_title) in relations {
        parts.push(if source == id {
            format!("工作中发现于 {} {target_title}", keys.task(target_no))
        } else {
            format!("工作中发现 {} {source_title}", keys.task(source_no))
        });
    }
    search::upsert_doc(
        conn,
        &Doc {
            project_id: p,
            entity_type: "WORK_ITEM",
            entity_id: id,
            entity_key: &keys.task(no),
            title: &title,
            body: &parts.join("\n"),
            updated_at: &updated_at,
        },
    )
}

/// 任务进度的文档：最近一条进度的摘要（与服务层 `add_progress` 相同的形状）。
fn progress_doc(
    conn: &Connection,
    p: &str,
    keys: &ProjectKeys,
    task: &str,
) -> rusqlite::Result<()> {
    let row: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT w.local_no, w.title, u.summary, u.created_at
               FROM progress_updates u JOIN work_items w ON w.project_id = u.project_id AND w.id = u.work_item_id
              WHERE u.project_id = ?1 AND u.work_item_id = ?2
              ORDER BY u.created_at DESC, u.id DESC LIMIT 1",
            [p, task],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((no, title, summary, at)) = row else {
        return Ok(());
    };
    search::upsert_doc(
        conn,
        &Doc {
            project_id: p,
            entity_type: "PROGRESS",
            entity_id: task,
            entity_key: &keys.task(no),
            title: &title,
            body: &summary,
            updated_at: &at,
        },
    )
}

/// 记录的文档（与服务层记录、复核结论记录相同：`摘要\n正文`）。
fn record_doc(conn: &Connection, p: &str, keys: &ProjectKeys, id: &str) -> rusqlite::Result<()> {
    let row: Option<(i64, String, String, String, String, String)> = conn
        .query_row(
            "SELECT local_no, kind, title, summary, detail, updated_at FROM records WHERE project_id = ?1 AND id = ?2",
            [p, id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()?;
    let Some((no, kind, title, summary, detail, updated_at)) = row else {
        return Ok(());
    };
    let letter = if kind == "DECISION" {
        RecordLetter::Decision
    } else {
        RecordLetter::Other
    };
    search::upsert_doc(
        conn,
        &Doc {
            project_id: p,
            entity_type: "RECORD",
            entity_id: id,
            entity_key: &keys.record(letter, no),
            title: &title,
            body: &format!("{summary}\n{detail}"),
            updated_at: &updated_at,
        },
    )
}
