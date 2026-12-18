//! 编号相撞与改号（§6.7.2，ADR §9）。
//!
//! ```text
//! 相撞: 两个不同 ID 的可编号条目（同一计数器），物化后的 local_no 相同（rr、rs 只看生效的那条）
//! 保留: cr 较小的那条；改号方: owner = 这个编号所在段的机器号（local_no < NO_SEGMENT 时是 home）
//! owner 发现本段相撞: m = 较大那条的编号单元最新镜像（sync_heads 或暂存事务里该单元的 op）
//!   m.local_no = 本段下一个号；作为一个独立事务写出 op = {r: 新 rev, b: m 的 rev, cr 不变, v: m}
//!   同事务写 ali 事实：old_key = 改号前的规范编号，entity = 较大那条，src = RENUMBER
//! ```
//!
//! 让号方本来就在本机业务表里时，改号就是一次普通的本机写入（改 `local_no`，触发器标脏、flush 发出）；让号方是
//! 暂存事务带来的、本机还没有的条目时，改号版本直接发出（`TxState::inject`），之后重试暂存事务，该单元按取较新
//! 落改号后的镜像。不是本段的相撞只暂存，等 owner 改号；「接手」是 USER 操作（WI-11）。
//!
//! **自动改号暂不启用**（[`AUTO_RENUMBER`] = false，用户决定收窄范围）：同步的用途是同一个人在另一台电脑上接着
//! 干活，编号相撞只会来自恢复备份或克隆数据目录。相撞的事务一律稳定暂存 `NUMBER`（`missing_json` 记着相撞的
//! 表、编号、持有者与来者），留给「等待中的数据」提示用户处理（WI-11）；不消耗计数器、不写改号事务、不算进展。
//! 下面的 [`renumber`] 保留为接口。启用前要补的（WI-04 第 1 轮评审 R1-3～R1-8）：改号后需要重新物化的行单独
//! 标记；取本机已知的最新镜像（含收件表）并复核仍相撞；新号避开本次规划里的号、允许计划内的让号方；范围关着不
//! 改号；改号版本带外键引用闭包；改号与原事务同一个事务物化。

use atm_domain::keys::{KeyClass, RecordLetter, split_local_no};
use atm_sync_protocol::desk::record::{Body, OpKind, TxRecord};
use atm_sync_protocol::desk::units::unit_key;
use atm_sync_protocol::jcs;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Map, Value, json};

use super::super::plan::read_head;
use super::super::state::{self, Inject};
use super::super::{clock, internal, protocol, units};
use super::rows::Plan;
use crate::numbering::{COUNTERS, next_local_no, project_keys};
use crate::sync_hooks;

/// 自动改号的开关（见模块说明）。关着时编号相撞只暂存。
pub(super) const AUTO_RENUMBER: bool = false;

/// 本机 site 与项目的原机器号。
fn sites(conn: &Connection, project: &str) -> rusqlite::Result<(Option<i64>, Option<i64>)> {
    let site: Option<i64> = conn
        .query_row("SELECT site FROM sync_space WHERE singleton = 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    let home: Option<i64> = conn
        .query_row(
            "SELECT home_site FROM projects WHERE id = ?1",
            [project],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok((site, home))
}

fn counter(table: &str) -> Option<&'static str> {
    COUNTERS.iter().find(|(_, t)| *t == table).map(|(n, _)| *n)
}

/// 规划里有没有相撞：返回第一处（暂存原因 `NUMBER` 的 `missing_json`）。
pub(super) fn collision(
    conn: &Connection,
    project: &str,
    plan: &Plan,
) -> rusqlite::Result<Option<Value>> {
    for (i, n) in plan.numbered.iter().enumerate() {
        let planned = plan.numbered[..i]
            .iter()
            .find(|o| o.table == n.table && o.local_no == n.local_no && o.id != n.id)
            .map(|o| o.id.clone());
        let holder = match planned {
            Some(h) => Some(h),
            None => conn
                .query_row(
                    &format!(
                        "SELECT id FROM {} WHERE project_id = ?1 AND local_no = ?2 AND id <> ?3",
                        n.table
                    ),
                    params![project, n.local_no, n.id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .filter(|h| {
                    // 这次规划里会删掉或改号的行让出编号。
                    !plan.freed.iter().any(|(t, id)| *t == n.table && id == h)
                        && !plan
                            .numbered
                            .iter()
                            .any(|o| o.table == n.table && o.id == *h && o.local_no != n.local_no)
                }),
        };
        if let Some(holder) = holder {
            return Ok(Some(json!({
                "table": n.table, "code": n.code, "local_no": n.local_no,
                "holder": holder, "incoming": n.id,
            })));
        }
    }
    Ok(None)
}

/// 物化了本机段里的编号：把本机计数器推过它，以后本机取号不再撞（§6.7.1「推计数器」的应用侧）。
pub(super) fn push_counters(conn: &Connection, project: &str, plan: &Plan) -> rusqlite::Result<()> {
    let (Some(site), Some(home)) = sites(conn, project)? else {
        return Ok(());
    };
    for n in &plan.numbered {
        let (Some((seg, k)), Some(name)) = (split_local_no(n.local_no), counter(n.table)) else {
            continue;
        };
        if seg.unwrap_or(home) != site {
            continue;
        }
        let name = if site == home {
            name.to_owned()
        } else {
            format!("{name}@s{site}")
        };
        conn.execute(
            "INSERT OR IGNORE INTO counters (project_id, name, next_value) VALUES (?1, ?2, 1)",
            params![project, name],
        )?;
        conn.execute(
            "UPDATE counters SET next_value = max(next_value, ?3) WHERE project_id = ?1 AND name = ?2",
            params![project, name, k + 1],
        )?;
    }
    Ok(())
}

fn class_of(table: &str, kind: Option<&str>) -> Option<(KeyClass, &'static str)> {
    Some(match table {
        "work_items" => (KeyClass::Task, "WORK_ITEM"),
        "blockers" => (KeyClass::Blocker, "BLOCKER"),
        "review_requests" => (KeyClass::ReviewRequest, "REVIEW_REQUEST"),
        "review_submissions" => (KeyClass::ReviewSubmission, "REVIEW_SUBMISSION"),
        "records" if kind == Some("DECISION") => {
            (KeyClass::Record(RecordLetter::Decision), "RECORD")
        }
        "records" => (KeyClass::Record(RecordLetter::Other), "RECORD"),
        _ => return None,
    })
}

/// `(镜像, rev, cr)`。
type Latest = (Map<String, Value>, String, Option<String>);

/// 某个编号单元的最新版本：暂存事务里的 op 优先（它比本机头新或同一个），否则本机头版本。
/// 返回 `(镜像, rev, cr)`。
fn latest(
    conn: &Connection,
    project: &str,
    rec: &TxRecord,
    code: &str,
    id: &str,
) -> rusqlite::Result<Option<Latest>> {
    let staged = rec.ops.iter().find_map(|op| match &op.kind {
        OpKind::L {
            r,
            cr,
            body: Body::Mirror(m),
            ..
        } if op.t == code && op.id.as_str() == Some(id) => {
            Some((m.clone(), r.to_string(), cr.map(|c| c.to_string())))
        }
        _ => None,
    });
    let key = unit_key(code, &json!(id)).map_err(protocol)?;
    let head = read_head(conn, project, &key)?.and_then(|h| {
        let m: Map<String, Value> = serde_json::from_str(h.mirror_json.as_deref()?).ok()?;
        Some((m, h.rev, h.cr))
    });
    Ok(match (staged, head) {
        (Some(s), Some(h)) => Some(if s.1 >= h.1 { s } else { h }),
        (s, h) => s.or(h),
    })
}

/// 编号单元的同行单元（改号事务一起原样补发，好让接收方独立落库：新建行要 `wic` + `wis`、`rr` + `rrn`、`rs` + `rsn`）。
fn companions(code: &str) -> &'static [&'static str] {
    match code {
        "wic" => &["wis"],
        "rrn" => &["rr"],
        "rsn" => &["rs"],
        _ => &[],
    }
}

fn mark(conn: &Connection, project: &str, code: &str, id: &Value) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (?1, ?2, ?3)",
        params![project, code, jcs::to_string(id).map_err(protocol)?],
    )?;
    Ok(())
}

/// 暂存原因 `NUMBER` 的事务（`(stream, q)`）：本机是这个编号段的 owner 就改号，返回是否改了。
/// 在一个本机写事务里调用（有钩子的连接）；调用方提交前 flush，改号随之发出。
pub(crate) fn renumber(
    tx: &Transaction<'_>,
    project: &str,
    stream: &str,
    q: u64,
) -> rusqlite::Result<bool> {
    let row: Option<(String, Option<String>)> = tx
        .query_row(
            "SELECT tx_json, missing_json FROM sync_inbox
              WHERE project_id = ?1 AND stream = ?2 AND q = ?3 AND state = 'STAGED' AND stage_reason = 'NUMBER'",
            params![project, stream, i64::try_from(q).unwrap_or(i64::MAX)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((tx_json, Some(info))) = row else {
        return Ok(false);
    };
    let rec = TxRecord::parse(
        &serde_json::from_str(&tx_json).map_err(|e| internal("SYNC_INBOX", e.to_string()))?,
    )
    .map_err(protocol)?;
    let info: Value =
        serde_json::from_str(&info).map_err(|e| internal("SYNC_INBOX", e.to_string()))?;
    let (Some(table), Some(code), Some(no), Some(holder), Some(incoming)) = (
        info["table"].as_str(),
        info["code"].as_str(),
        info["local_no"].as_i64(),
        info["holder"].as_str(),
        info["incoming"].as_str(),
    ) else {
        return Ok(false);
    };
    let (Some(site), Some(home)) = sites(tx, project)? else {
        return Ok(false);
    };
    let Some((seg, _)) = split_local_no(no) else {
        return Ok(false);
    };
    if seg.unwrap_or(home) != site {
        return Ok(false);
    }
    let unit = units::unit(code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", code.to_owned()))?;
    let (Some(inc), held) = (
        latest(tx, project, &rec, code, incoming)?,
        latest(tx, project, &rec, code, holder)?,
    ) else {
        return Ok(false);
    };
    // 保留 cr 较小的那条；没有 cr 的（不应出现）一律让号。
    let holder_loses = matches!((&held, &inc.2), (Some((_, _, Some(h))), Some(i)) if h > i);
    let holder_row: bool = tx.query_row(
        &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE project_id = ?1 AND id = ?2)"),
        [project, holder],
        |r| r.get(0),
    )?;
    if holder_loses && !holder_row {
        return Ok(false);
    }
    let Some(name) = counter(table) else {
        return Ok(false);
    };
    // 改号版本必须比暂存的版本新（P3）：先吸收暂存事务的 hlc，flush 再分配。
    clock::absorb_hlc(tx, rec.hlc)?;
    // 新号取本段计数器；计数器先推过本段已用的最大号（本机行不一定都经计数器取号，例如恢复、手工导入）。
    let (lo, hi) = match seg {
        None => (1, atm_domain::keys::NO_SEGMENT - 1),
        Some(s) => {
            let base = (s + 1) * atm_domain::keys::NO_SEGMENT;
            (base + 1, base + atm_domain::keys::NO_MAX_IN_SEGMENT)
        }
    };
    let used: Option<i64> = tx.query_row(
        &format!(
            "SELECT max(local_no) FROM {table} WHERE project_id = ?1 AND local_no BETWEEN ?2 AND ?3"
        ),
        params![project, lo, hi],
        |r| r.get(0),
    )?;
    if let Some((_, k)) = used.and_then(split_local_no) {
        let counter = if site == home {
            name.to_owned()
        } else {
            format!("{name}@s{site}")
        };
        tx.execute(
            "INSERT OR IGNORE INTO counters (project_id, name, next_value) VALUES (?1, ?2, 1)",
            params![project, counter],
        )?;
        tx.execute(
            "UPDATE counters SET next_value = max(next_value, ?3) WHERE project_id = ?1 AND name = ?2",
            params![project, counter, k + 1],
        )?;
    }
    let fresh =
        next_local_no(tx, project, name).map_err(|e| internal("SYNC_RENUMBER", e.to_string()))?;
    let (loser, kind) = if holder_loses {
        let kind: Option<String> = if table == "records" {
            tx.query_row(
                "SELECT kind FROM records WHERE project_id = ?1 AND id = ?2",
                [project, holder],
                |r| r.get(0),
            )
            .optional()?
        } else {
            None
        };
        let versioned = matches!(
            table,
            "work_items" | "blockers" | "records" | "objectives" | "milestones"
        );
        tx.execute(
            &format!(
                "UPDATE {table} SET local_no = ?3{} WHERE project_id = ?1 AND id = ?2",
                if versioned {
                    ", version = version + 1"
                } else {
                    ""
                }
            ),
            params![project, holder, fresh],
        )?;
        let hooks = sync_hooks::of(tx)
            .ok_or_else(|| internal("SYNC_NO_HOOKS", "改号需要注册了钩子的连接"))?;
        let mut st = state::take(&hooks);
        for c in companions(code) {
            st.force.push((project.to_owned(), c, json!(holder)));
        }
        state::put(&hooks, st);
        (holder.to_owned(), kind)
    } else {
        let (mut m, rev, cr) = inc;
        let kind = m.get("kind").and_then(Value::as_str).map(str::to_owned);
        m.insert("local_no".into(), json!(fresh));
        let hooks = sync_hooks::of(tx)
            .ok_or_else(|| internal("SYNC_NO_HOOKS", "改号需要注册了钩子的连接"))?;
        let mut st = state::take(&hooks);
        st.inject.push(Inject {
            project: project.to_owned(),
            code: unit.code,
            id: json!(incoming),
            mirror: m,
            base: rev,
            cr,
            forwards: rec
                .ops
                .iter()
                .filter(|op| {
                    companions(code).contains(&op.t.as_str()) && op.id.as_str() == Some(incoming)
                })
                .cloned()
                .collect(),
        });
        state::put(&hooks, st);
        mark(tx, project, unit.code, &json!(incoming))?;
        (incoming.to_owned(), kind)
    };
    if let Some((class, entity_type)) = class_of(table, kind.as_deref())
        && let Some(old_key) = project_keys(tx, project)?.canon(class, no)
    {
        tx.execute(
            "INSERT OR IGNORE INTO sync_aliases (project_id, old_key, entity_type, entity_id, origin_site, merged_at, src)
             VALUES (?1, ?2, ?3, ?4, ?5, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 'RENUMBER')",
            params![project, old_key, entity_type, loser, site],
        )?;
        if units::scope_open(tx, project, "base")? {
            mark(tx, project, "ali", &json!([old_key, loser]))?;
        }
    }
    Ok(true)
}
