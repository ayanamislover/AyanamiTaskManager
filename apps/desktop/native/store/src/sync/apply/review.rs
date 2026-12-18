//! 评审请求与提交的物化（§4「评审请求与提交」）：事实全部在 `sync_rows`；业务表每个 REVIEW 任务只物化 `r` 最大
//! 的请求（生效请求），每个生效请求只物化它名下 `r` 最大的提交（生效提交）。生效者变了，就整组重新物化：删掉旧的
//! 提交行与请求行，插入新的生效请求与它的生效提交（外键 `DEFERRABLE INITIALLY DEFERRED`，提交时一致即可）。
//! 编号来自独立的 `rrn`、`rsn` 单元，改号只改编号单元，不改变事实的 `r`。

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::rows::{Numbered, Plan, Row, Write, upsert};
use super::view::View;

/// 一个 REVIEW 任务的整组业务行。
#[derive(Clone, Debug)]
pub(super) struct Group {
    pub w: String,
    pub req: Row,
    pub sub: Option<Row>,
}

fn text(row: &serde_json::Map<String, Value>, c: &str) -> Option<String> {
    row.get(c).and_then(Value::as_str).map(str::to_owned)
}

/// 被改动的 `rr`、`rrn`、`rs`、`rsn` 所属的 REVIEW 任务。
pub(super) fn task_of(view: &View<'_>, code: &str, id: &str) -> rusqlite::Result<Option<String>> {
    let request = match code {
        "rr" | "rrn" => id.to_owned(),
        _ => {
            let Some((_, rs)) = view.fact(&format!("rs|{}", json!(id)))? else {
                return Ok(None);
            };
            let Some(r) = text(&rs, "request_id") else {
                return Ok(None);
            };
            r
        }
    };
    Ok(view
        .fact(&format!("rr|{}", json!(request)))?
        .and_then(|(_, rr)| text(&rr, "review_work_item_id")))
}

fn version(
    conn: &Connection,
    project: &str,
    table: &str,
    id: Option<&str>,
) -> rusqlite::Result<i64> {
    let Some(id) = id else { return Ok(0) };
    Ok(conn
        .query_row(
            &format!("SELECT version FROM {table} WHERE project_id = ?1 AND id = ?2"),
            [project, id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

fn local_no(view: &View<'_>, code: &str, id: &str) -> rusqlite::Result<Option<i64>> {
    Ok(view
        .mirror(code, &json!(id))?
        .and_then(|m| m.get("local_no").and_then(Value::as_i64)))
}

fn row(code: &str, fact: &serde_json::Map<String, Value>, no: i64) -> Vec<(String, Value)> {
    let mut cols: Vec<(String, Value)> = super::super::units::unit(code)
        .map(|u| u.columns)
        .unwrap_or_default()
        .iter()
        .map(|c| {
            (
                (*c).to_owned(),
                fact.get(*c).cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    cols.push(("local_no".into(), json!(no)));
    cols
}

/// 规划 REVIEW 任务 `w` 的整组行。生效请求还没有编号单元时不物化（新建的行缺组成单元已由 `INCOMPLETE` 挡住）。
pub(super) fn plan(view: &View<'_>, w: &str, plan: &mut Plan) -> rusqlite::Result<()> {
    let conn = view.conn;
    let project = view.project.as_str();
    let reqs = view.facts_where("rr", "review_work_item_id", w)?;
    let Some((rid, _, rr)) = reqs.last() else {
        return Ok(());
    };
    let Some(no) = local_no(view, "rrn", rid)? else {
        return Ok(());
    };
    // 不复制的版本列（迁移前请求的绑定用；同步中的请求按内容摘要绑定，§4 末段）：填本机当前值。
    let ck = version(
        conn,
        project,
        "checklist_items",
        text(rr, "parent_checklist_id").as_deref(),
    )?;
    let req = Row {
        table: "review_requests",
        id: rid.clone(),
        cols: row("rr", rr, no),
        keep: Vec::new(),
        on_insert: vec![("parent_checklist_version", json!(ck))],
        on_update: Vec::new(),
    };
    plan.numbered.push(Numbered {
        table: "review_requests",
        code: "rrn",
        id: rid.clone(),
        local_no: no,
    });
    let subs = view.facts_where("rs", "request_id", rid)?;
    let mut sub = None;
    if let Some((sid, _, rs)) = subs.last()
        && let Some(no) = local_no(view, "rsn", sid)?
    {
        let task = version(conn, project, "work_items", Some(w))?;
        sub = Some(Row {
            table: "review_submissions",
            id: sid.clone(),
            cols: row("rs", rs, no),
            keep: Vec::new(),
            on_insert: vec![
                ("review_task_version", json!(task)),
                ("parent_checklist_version", json!(ck)),
            ],
            on_update: Vec::new(),
        });
        plan.numbered.push(Numbered {
            table: "review_submissions",
            code: "rsn",
            id: sid.clone(),
            local_no: no,
        });
    }
    // 换掉的旧行让出编号（NUMBER 判断不把它们算作持有者）。
    let cur: Option<String> = conn
        .query_row(
            "SELECT id FROM review_requests WHERE project_id = ?1 AND review_work_item_id = ?2",
            [project, w],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = cur.filter(|c| c != rid) {
        let mut st = conn.prepare(
            "SELECT id FROM review_submissions WHERE project_id = ?1 AND request_id = ?2",
        )?;
        let olds = st.query_map([project, old.as_str()], |r| r.get::<_, String>(0))?;
        for s in olds {
            plan.freed.push(("review_submissions", s?));
        }
        plan.freed.push(("review_requests", old));
    }
    let cur_sub: Option<String> = conn
        .query_row(
            "SELECT id FROM review_submissions WHERE project_id = ?1 AND request_id = ?2",
            [project, rid.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = cur_sub.filter(|c| sub.as_ref().is_none_or(|s| s.id != *c)) {
        plan.freed.push(("review_submissions", old));
    }
    plan.writes.push(Write::Review(Group {
        w: w.to_owned(),
        req,
        sub,
    }));
    Ok(())
}

pub(super) fn execute(tx: &Transaction<'_>, project: &str, g: &Group) -> rusqlite::Result<()> {
    let cur: Option<String> = tx
        .query_row(
            "SELECT id FROM review_requests WHERE project_id = ?1 AND review_work_item_id = ?2",
            [project, g.w.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = cur.filter(|c| *c != g.req.id) {
        tx.execute(
            "DELETE FROM review_submissions WHERE project_id = ?1 AND request_id = ?2",
            params![project, old],
        )?;
        tx.execute(
            "DELETE FROM review_requests WHERE project_id = ?1 AND id = ?2",
            params![project, old],
        )?;
    }
    upsert(tx, project, &g.req)?;
    let cur_sub: Option<String> = tx
        .query_row(
            "SELECT id FROM review_submissions WHERE project_id = ?1 AND request_id = ?2",
            [project, g.req.id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = cur_sub.filter(|c| g.sub.as_ref().is_none_or(|s| s.id != *c)) {
        tx.execute(
            "DELETE FROM review_submissions WHERE project_id = ?1 AND id = ?2",
            params![project, old],
        )?;
    }
    if let Some(sub) = &g.sub {
        upsert(tx, project, sub)?;
    }
    Ok(())
}
