//! 多台电脑同步下的公开编号（ADR-019 §4、§5.3；规格 §2.10、§2.11、§6.7；WI-01）：
//!
//! - [`project_keys`]：按项目行装出 [`ProjectKeys`]（`home_site`、对照表里的旧编号与各自的候选）。
//!   从未同步的项目（`home_site` 为 NULL）不读对照表，直接是 [`ProjectKeys::legacy`]。
//! - [`next_local_no`]：本机新建可编号条目时按机器取号（§6.7.1）。从未同步的项目照旧用原计数器。
//! - [`ineligible_numbers`]：发布或订阅前的前置检查（§6.7.1，`SYNC_PROJECT_NOT_ELIGIBLE`）。

use crate::events::{EventError, next_number};
use atm_domain::keys::{KeyClass, NO_MAX_IN_SEGMENT, NO_SEGMENT, RecordLetter, encode_local_no};
use atm_domain::project_keys::{Candidates, KeyRef, ProjectKeys};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::collections::BTreeMap;

/// 有公开编号的类，按 [`holder_of`] 的试探顺序。
const CLASSES: [KeyClass; 6] = [
    KeyClass::Task,
    KeyClass::Blocker,
    KeyClass::ReviewRequest,
    KeyClass::ReviewSubmission,
    KeyClass::Record(RecordLetter::Decision),
    KeyClass::Record(RecordLetter::Other),
];

/// 七个计数器与各自的表（§2.10）。
pub const COUNTERS: [(&str, &str); 7] = [
    ("work_item", "work_items"),
    ("record", "records"),
    ("blocker", "blockers"),
    ("objective", "objectives"),
    ("milestone", "milestones"),
    ("review_request", "review_requests"),
    ("review_submission", "review_submissions"),
];

/// 装出一个项目的编号格式化器。项目不存在时是代码为空的旧写法。
pub fn project_keys(c: &Connection, project_id: &str) -> rusqlite::Result<ProjectKeys> {
    let row: Option<(String, Option<i64>)> = c
        .query_row(
            "SELECT code, home_site FROM projects WHERE id = ?1",
            [project_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match row {
        Some((code, home)) => project_keys_with(c, project_id, code, home),
        None => Ok(ProjectKeys::legacy("")),
    }
}

/// 同上，已经读到项目代码与 `home_site` 时用。
pub fn project_keys_with(
    c: &Connection,
    project_id: &str,
    code: String,
    home: Option<i64>,
) -> rusqlite::Result<ProjectKeys> {
    let Some(home) = home else {
        return Ok(ProjectKeys::legacy(code));
    };
    let probe = ProjectKeys::new(code.clone(), Some(home), BTreeMap::new());
    let aliases: Vec<(String, String)> = c
        .prepare_cached(
            "SELECT old_key, entity_id FROM sync_aliases WHERE project_id = ?1 ORDER BY old_key, entity_id",
        )?
        .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut ambiguous: BTreeMap<String, Candidates> = BTreeMap::new();
    for (old_key, entity) in aliases {
        let fresh = !ambiguous.contains_key(&old_key);
        let holder = if fresh {
            holder_of(c, &probe, project_id, &old_key)?
        } else {
            None
        };
        let entry = ambiguous.entry(old_key).or_default();
        if fresh {
            entry.holder = holder;
        }
        entry.aliased.push(entity);
    }
    Ok(ProjectKeys::new(code, Some(home), ambiguous))
}

/// 规范编号现在由哪一条持有（按它的类与编号查）。
fn holder_of(
    c: &Connection,
    probe: &ProjectKeys,
    project_id: &str,
    canon: &str,
) -> rusqlite::Result<Option<String>> {
    for class in CLASSES {
        if let Some(KeyRef::No { local_no, .. }) = probe.parse_key(class, canon) {
            return id_at(c, class, project_id, local_no);
        }
    }
    Ok(None)
}

/// 某类条目里持有 `local_no` 的那一条的 ID。
pub fn id_at(
    c: &Connection,
    class: KeyClass,
    project_id: &str,
    local_no: i64,
) -> rusqlite::Result<Option<String>> {
    c.query_row(
        &format!(
            "SELECT id FROM {} WHERE project_id = ?1 AND local_no = ?2",
            class.table()
        ),
        params![project_id, local_no],
        |r| r.get(0),
    )
    .optional()
}

/// 本机新建一条可编号条目要用的 `local_no`（§6.7.1）。
///
/// - 项目从未同步（`home_site` 为 NULL）：原计数器，不设上限（与原来完全相同）。
/// - 本机在机器空间里、且不是原机器：计数器 `<名>@s<site>`，`local_no = (site + 1) × NO_SEGMENT + n`。
/// - 其余（本机就是原机器，或已经不在空间里）：原计数器。
///
/// 后两种情况下 `n` 超过 `NO_MAX_IN_SEGMENT` 报 [`EventError::NumberRangeExhausted`]，计数器不前进（事务回滚）。
pub fn next_local_no(
    tx: &Transaction<'_>,
    project_id: &str,
    name: &str,
) -> Result<i64, EventError> {
    let home: Option<i64> = tx
        .query_row(
            "SELECT home_site FROM projects WHERE id = ?1",
            [project_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(home) = home else {
        return next_number(tx, project_id, name);
    };
    let site: Option<i64> = tx
        .query_row("SELECT site FROM sync_space WHERE singleton = 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    match site {
        Some(site) if site != home => {
            let counter = format!("{name}@s{site}");
            tx.execute(
                "INSERT OR IGNORE INTO counters (project_id, name, next_value) VALUES (?1, ?2, 1)",
                params![project_id, counter],
            )?;
            let n = next_number(tx, project_id, &counter)?;
            encode_local_no(site, n).ok_or(EventError::NumberRangeExhausted(counter))
        }
        _ => {
            let n = next_number(tx, project_id, name)?;
            if n > NO_MAX_IN_SEGMENT {
                return Err(EventError::NumberRangeExhausted(name.to_owned()));
            }
            Ok(n)
        }
    }
}

/// 项目代码与机器段的歧义（ADR §4）：本机有已同步（`home_site` 非空）的项目 `X` 时，`X-S<数字>` 留给编号的
/// 机器段，新建、导入都不能用（`INVALID_PROJECT_CODE`，`reason: "RESERVED_FOR_SYNC"`）。从未开启同步时总是 `false`。
/// 发布与订阅时对空间登记的代码的检查归 WI-09。
pub fn reserved_for_sync(c: &Connection, code: &str) -> rusqlite::Result<bool> {
    let Some((base, segment)) = code.rsplit_once('-') else {
        return Ok(false);
    };
    let is_site = segment.len() > 1
        && segment.starts_with('S')
        && segment[1..].bytes().all(|b| b.is_ascii_digit());
    if base.is_empty() || !is_site {
        return Ok(false);
    }
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE code = ?1 AND home_site IS NOT NULL)",
        [base],
        |r| r.get(0),
    )
}

/// 发布或订阅前的前置检查（§6.7.1）：七类编号里 `local_no ≥ NO_SEGMENT` 的，返回（计数器名, 最大编号）。
/// 返回空表才可以同步；否则不能同步（`SYNC_PROJECT_NOT_ELIGIBLE`，WI-09 的发布与订阅调用）。
pub fn ineligible_numbers(
    c: &Connection,
    project_id: &str,
) -> rusqlite::Result<Vec<(&'static str, i64)>> {
    let mut out = Vec::new();
    for (counter, table) in COUNTERS {
        let max: Option<i64> = c.query_row(
            &format!("SELECT max(local_no) FROM {table} WHERE project_id = ?1"),
            [project_id],
            |r| r.get(0),
        )?;
        if let Some(max) = max.filter(|m| *m >= NO_SEGMENT) {
            out.push((counter, max));
        }
    }
    Ok(out)
}
