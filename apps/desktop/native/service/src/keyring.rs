//! 项目编号的装载与解析（ADR-019 §5.3、§6；规格 §2.11、§6.7.3；WI-01）。
//!
//! - [`load`]：按项目行装出 [`ProjectKeys`]。从未同步的项目（`home_site` 为 NULL）不读对照表，
//!   直接是 [`ProjectKeys::legacy`]，输出与原来逐字节相同。
//! - [`resolve`]：把输入编号解析成本项目某类条目的 `local_no`。用对照表里的旧编号写入返回 `KEY_AMBIGUOUS`
//!   （`reason: "RENUMBERED"`），读取返回当前持有者；`X~S` 按 ID 后缀在全部候选里选；`CODE~<ULID>` 按 ID 找。
//!   读取命中歧义编号时的 `notice` 由 WI-08 接进 brief 与回执。

use crate::read::db;
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::keys::{KeyClass, RecordLetter};
use atm_domain::project_keys::{KeyRef, Pick, ProjectKeys, pick_by_suffix};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// 这次解析是读还是写（§2.11：歧义编号写入被拒，读取返回当前持有者）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Intent {
    Read,
    Write,
}

/// 按项目 ID 装出编号格式化器（项目不存在时是代码为空的旧写法）。
pub(crate) fn load(c: &Connection, project_id: &str) -> Result<ProjectKeys, DomainError> {
    atm_store::numbering::project_keys(c, project_id).map_err(db)
}

/// 已经读到项目代码与 `home_site` 时用。
pub(crate) fn with_home(
    c: &Connection,
    project_id: &str,
    code: String,
    home: Option<i64>,
) -> Result<ProjectKeys, DomainError> {
    atm_store::numbering::project_keys_with(c, project_id, code, home).map_err(db)
}

/// 按项目代码装（跨项目的行只带代码时用）。没有这个项目时是这个代码的旧写法。
pub(crate) fn by_code(c: &Connection, code: &str) -> Result<ProjectKeys, DomainError> {
    let row: Option<(String, Option<i64>)> = c
        .query_row(
            "SELECT id, home_site FROM projects WHERE code = ?1",
            [code],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db)?;
    match row {
        Some((id, home)) => with_home(c, &id, code.to_owned(), home),
        None => Ok(ProjectKeys::legacy(code)),
    }
}

/// 一个跨项目编号在本机的一种解释（ADR §4）：哪个项目、哪类条目、哪个 `local_no`。
pub(crate) struct Interp {
    pub code: String,
    pub project_id: String,
    pub keys: ProjectKeys,
    pub class: KeyClass,
    pub local_no: i64,
}

/// 跨项目的编号（只带代码）的全部解释：按 [`project_code_candidates`](atm_domain::keys::project_code_candidates)
/// 给出的代码找本机存在的项目，在每个项目里按 `classes` 依次解析（读取），每个项目至多一种解释。
/// 解析出错（`~` 后缀匹配到多条等）照样报出。从未同步的项目只认原来的写法，所以项目全都从未同步时至多
/// 一种解释（与原来按最后一个 `-<类>-` 切的规则相同）。
pub(crate) fn interpretations(
    c: &Connection,
    classes: &[KeyClass],
    input: &str,
) -> Result<Vec<Interp>, DomainError> {
    let mut out: Vec<Interp> = Vec::new();
    for &class in classes {
        for code in atm_domain::keys::project_code_candidates(input, class.letter()) {
            if out.iter().any(|h| h.code == code) {
                continue;
            }
            let row: Option<(String, Option<i64>)> = c
                .query_row(
                    "SELECT id, home_site FROM projects WHERE code = ?1",
                    [&code],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(db)?;
            let Some((id, home)) = row else {
                continue;
            };
            let keys = with_home(c, &id, code.clone(), home)?;
            let hit = match class {
                KeyClass::Record(_) => resolve_record(c, &keys, &id, input, Intent::Read)?
                    .map(|(l, no)| (KeyClass::Record(l.unwrap_or(RecordLetter::Other)), no)),
                _ => resolve(c, &keys, &id, class, input, Intent::Read)?.map(|no| (class, no)),
            };
            if let Some((class, local_no)) = hit {
                out.push(Interp {
                    code,
                    project_id: id,
                    keys,
                    class,
                    local_no,
                });
            }
        }
    }
    Ok(out)
}

/// 两种以上解释：`KEY_AMBIGUOUS`（`reason: "PROJECT_CODE"`，规格 §6.7.3），候选带项目代码，由调用方带上 `project` 重试。
pub(crate) fn project_code_error(
    c: &Connection,
    input: &str,
    hits: &[Interp],
) -> Result<DomainError, DomainError> {
    let mut candidates = Vec::new();
    for h in hits {
        let id = id_at(c, h.class, &h.project_id, h.local_no)?;
        let (title, version) = match &id {
            Some(id) => title_version(c, h.class, &h.project_id, id)?,
            None => (Value::Null, Value::Null),
        };
        candidates.push(json!({
            "key": h.keys.format(h.class, h.local_no),
            "project": h.code,
            "site": h.keys.site_of(h.local_no),
            "siteName": Value::Null,
            "title": title,
            "version": version,
        }));
    }
    Ok(DomainError::new(
        ErrorCode::KEY_AMBIGUOUS,
        format!("编号 {input} 可以是不止一个项目的：带上 project 重试"),
    )
    .reason("PROJECT_CODE")
    .detail("input", input)
    .detail("candidates", Value::Array(candidates)))
}

/// 跨项目的任务类编号：恰好一种解释时返回 `(项目代码, local_no)`；没有是 `None`；多于一种是 `PROJECT_CODE` 歧义。
pub(crate) fn resolve_cross(
    c: &Connection,
    class: KeyClass,
    input: &str,
) -> Result<Option<(String, i64)>, DomainError> {
    let mut hits = interpretations(c, &[class], input)?;
    if hits.len() > 1 {
        return Err(project_code_error(c, input, &hits)?);
    }
    Ok(hits.pop().map(|h| (h.code, h.local_no)))
}

/// 跨项目的行按代码取格式化器，同一个代码只装一次。
#[derive(Default)]
pub(crate) struct KeysCache(BTreeMap<String, ProjectKeys>);

impl KeysCache {
    pub(crate) fn get(&mut self, c: &Connection, code: &str) -> Result<&ProjectKeys, DomainError> {
        if !self.0.contains_key(code) {
            let keys = by_code(c, code)?;
            self.0.insert(code.to_owned(), keys);
        }
        Ok(&self.0[code])
    }
}

/// 搜索文档对应条目现在的编号（§6.7.4：结构化编号按条目 ID 现算）。任务与它的进度按任务，记录按记录；
/// 别的类型或条目已经不在时是 `None`（调用方用存下来的）。
pub(crate) fn current_key(
    c: &Connection,
    keys: &ProjectKeys,
    project_id: &str,
    entity_type: &str,
    entity_id: &str,
) -> Result<Option<String>, DomainError> {
    match entity_type {
        "WORK_ITEM" | "PROGRESS" => {
            Ok(no_of(c, KeyClass::Task, project_id, entity_id)?.map(|no| keys.task(no)))
        }
        "RECORD" => c
            .query_row(
                "SELECT kind, local_no FROM records WHERE project_id = ?1 AND id = ?2",
                params![project_id, entity_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(db)
            .map(|row| {
                row.map(|(kind, no)| {
                    let letter = if kind == "DECISION" {
                        RecordLetter::Decision
                    } else {
                        RecordLetter::Other
                    };
                    keys.record(letter, no)
                })
            }),
        _ => Ok(None),
    }
}

/// 展示用编号的机器号：非原机器条目在 `view` 末尾加 `site`（`localNo` 已经是机器内序号）。
/// 从未同步的项目与原机器条目不加，输出与原来逐字节相同。
pub(crate) fn put_site(view: &mut Value, keys: &ProjectKeys, local_no: i64) {
    if let (Some(site), Some(map)) = (keys.display_no(local_no).1, view.as_object_mut()) {
        map.insert("site".into(), json!(site));
    }
}

fn id_at(
    c: &Connection,
    class: KeyClass,
    project_id: &str,
    local_no: i64,
) -> Result<Option<String>, DomainError> {
    atm_store::numbering::id_at(c, class, project_id, local_no).map_err(db)
}

fn no_of(
    c: &Connection,
    class: KeyClass,
    project_id: &str,
    id: &str,
) -> Result<Option<i64>, DomainError> {
    c.query_row(
        &format!(
            "SELECT local_no FROM {} WHERE project_id = ?1 AND id = ?2",
            class.table()
        ),
        params![project_id, id],
        |r| r.get(0),
    )
    .optional()
    .map_err(db)
}

/// 把输入编号解析成 `local_no`。`Ok(None)` = 格式不对或没有这一条（调用方报该类的 `*_NOT_FOUND`）。
pub(crate) fn resolve(
    c: &Connection,
    keys: &ProjectKeys,
    project_id: &str,
    class: KeyClass,
    input: &str,
    intent: Intent,
) -> Result<Option<i64>, DomainError> {
    let parsed = match class {
        KeyClass::Record(_) => keys.parse_record(input).map(|(_, k)| k),
        _ => keys.parse(class, input),
    };
    let Some(parsed) = parsed else {
        return Ok(None);
    };
    resolve_ref(c, keys, project_id, class, parsed, input, intent)
}

/// 记录编号：返回写法里的字母（`CODE~<ULID>` 没有字母，为 `None`，调用方不核对种类）与 `local_no`。
pub(crate) fn resolve_record(
    c: &Connection,
    keys: &ProjectKeys,
    project_id: &str,
    input: &str,
    intent: Intent,
) -> Result<Option<(Option<RecordLetter>, i64)>, DomainError> {
    let Some((letter, parsed)) = keys.parse_record(input) else {
        return Ok(None);
    };
    let letter = (!matches!(parsed, KeyRef::Id(_))).then_some(letter);
    let class = KeyClass::Record(letter.unwrap_or(RecordLetter::Other));
    Ok(resolve_ref(c, keys, project_id, class, parsed, input, intent)?.map(|no| (letter, no)))
}

fn resolve_ref(
    c: &Connection,
    keys: &ProjectKeys,
    project_id: &str,
    class: KeyClass,
    parsed: KeyRef,
    input: &str,
    intent: Intent,
) -> Result<Option<i64>, DomainError> {
    match parsed {
        KeyRef::No {
            local_no,
            canon,
            ambiguous,
        } => {
            if ambiguous && intent == Intent::Write {
                let ids = candidate_ids(c, keys, class, project_id, &canon, local_no)?;
                return Err(ambiguous_error(
                    c,
                    keys,
                    class,
                    project_id,
                    input,
                    &ids,
                    "RENUMBERED",
                )?);
            }
            Ok(Some(local_no))
        }
        KeyRef::Id(id) => no_of(c, class, project_id, &id),
        KeyRef::Suffix {
            local_no,
            canon,
            suffix,
        } => {
            let ids = candidate_ids(c, keys, class, project_id, &canon, local_no)?;
            let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
            match pick_by_suffix(&refs, &suffix) {
                Pick::None => Ok(None),
                Pick::One(id) => no_of(c, class, project_id, id),
                Pick::Many(hits) => {
                    let hits: Vec<String> = hits.into_iter().map(str::to_owned).collect();
                    Err(ambiguous_error(
                        c, keys, class, project_id, input, &hits, "SUFFIX",
                    )?)
                }
            }
        }
    }
}

/// `canon` 的全部候选：当前持有 `local_no` 的条目，加上对照表里 `old_key = canon` 的实体。
fn candidate_ids(
    c: &Connection,
    keys: &ProjectKeys,
    class: KeyClass,
    project_id: &str,
    canon: &str,
    local_no: i64,
) -> Result<Vec<String>, DomainError> {
    let mut ids: Vec<String> = Vec::new();
    if let Some(holder) = id_at(c, class, project_id, local_no)? {
        ids.push(holder);
    }
    if let Some(cands) = keys.candidates(canon) {
        for id in &cands.aliased {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
    }
    Ok(ids)
}

/// `KEY_AMBIGUOUS`：`candidates[]` 每项 `{key, site, siteName, title, version}`（§6.7.3）。`key` 是可以直接写的
/// 编号；`reason = SUFFIX`（后缀匹配到多个）时给完整 ID 写法。`siteName` 来自名册，WI-08 接上之前为 `null`。
fn ambiguous_error(
    c: &Connection,
    keys: &ProjectKeys,
    class: KeyClass,
    project_id: &str,
    input: &str,
    ids: &[String],
    reason: &'static str,
) -> Result<DomainError, DomainError> {
    let mut candidates: Vec<Value> = Vec::new();
    for id in ids {
        let Some(local_no) = no_of(c, class, project_id, id)? else {
            continue;
        };
        let (title, version) = title_version(c, class, project_id, id)?;
        let key = if reason == "SUFFIX" {
            format!("{}~{id}", keys.code())
        } else {
            keys.format(class, local_no)
        };
        candidates.push(json!({
            "key": key,
            "site": keys.site_of(local_no),
            "siteName": Value::Null,
            "title": title,
            "version": version,
        }));
    }
    Ok(DomainError::new(
        ErrorCode::KEY_AMBIGUOUS,
        format!("编号 {input} 有不止一种含义：按 candidates 里的编号选一条重试"),
    )
    .reason(reason)
    .detail("input", input)
    .detail("candidates", Value::Array(candidates)))
}

fn title_version(
    c: &Connection,
    class: KeyClass,
    project_id: &str,
    id: &str,
) -> Result<(Value, Value), DomainError> {
    let sql = match class {
        KeyClass::Task => "SELECT title, version FROM work_items WHERE project_id = ?1 AND id = ?2",
        KeyClass::Blocker => {
            "SELECT title, version FROM blockers WHERE project_id = ?1 AND id = ?2"
        }
        KeyClass::Record(_) => {
            "SELECT title, version FROM records WHERE project_id = ?1 AND id = ?2"
        }
        KeyClass::ReviewRequest | KeyClass::ReviewSubmission => {
            return Ok((Value::Null, Value::Null));
        }
    };
    let row: Option<(String, i64)> = c
        .query_row(sql, params![project_id, id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(db)?;
    Ok(row.map_or((Value::Null, Value::Null), |(t, v)| (json!(t), json!(v))))
}
