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

// ---------- 编号查询的唯一入口 ----------
//
// 输入分类 × 作用域 × 结果收拢在 [`lookup`] 一处（评审第 2 轮）：
//
// | 输入 | 显式项目（`Scope::Project`） | 跨项目（`Scope::Cross`） |
// |---|---|---|
// | 不像编号 | `NotAKey`：调用方照原来处理（文字查询、旧规则） | 同左 |
// | 合法编号、命中 | `Hit` | 恰好一个项目命中：`Hit`；多于一个：`KEY_AMBIGUOUS(PROJECT_CODE)` |
// | 合法编号、没命中 | `Miss`：按「找不到」处理，不退回文字查询 | 没有项目命中而有项目认得出：`Miss` |
// | 解析失败（`~` 后缀多条、旧编号写入） | `KEY_AMBIGUOUS`，照样报出 | 同左 |
// | 本机没有这个代码的项目（含原来的规则切出的空代码、含 `~` 的代码） | 不适用 | 原来的写法：`Miss`（照原来按编号查、查不到）；同步写法：`NotAKey` |
//
// 显式项目只在该项目里解析，别的项目的歧义挡不住它。从未同步的项目只认原来的写法（`ProjectKeys::legacy`），
// `~`、机器段写法在那里一律是 `NotAKey`，输出与报错与原来相同。原来的写法不查存在与否（`Hit` 只表示编号
// 算得出），与原来按 `local_no` 查询的语义一致。

/// 在哪里解析：显式给出的一个项目，或按编号里的项目代码找本机项目。
#[derive(Clone, Copy)]
pub(crate) enum Scope<'a> {
    Project { id: &'a str, keys: &'a ProjectKeys },
    Cross,
}

/// 命中的那一条。
pub(crate) struct Found {
    pub code: String,
    pub project_id: String,
    pub keys: ProjectKeys,
    pub class: KeyClass,
    pub local_no: i64,
    /// 写法里的记录字母（`CODE~<ULID>` 没有字母，为 `None`）。
    pub written_letter: Option<RecordLetter>,
}

pub(crate) enum Lookup {
    /// 不像这几类的编号（调用方照原来处理）。
    NotAKey,
    /// 认得出是编号，作用域里没有这一条。`class` 是写法给出的类（完整 ID 在多类里都没找到时为 `None`），
    /// `code` 是认出它的项目。`legacy`：是按原来的写法认出的（从未同步的项目，或本机没有这个代码的项目）。
    /// 这时 `code` 只供查找用（规范化过的），调用方对外显示或报错要照原来的规则取项目代码（评审第 5 轮 P1-01）。
    Miss {
        code: String,
        class: Option<KeyClass>,
        legacy: bool,
    },
    Hit(Found),
}

/// 编号查询的唯一入口（见上表）。`classes` 是允许的条目类，按顺序尝试（记录只试一次，D、R 由写法决定）。
pub(crate) fn lookup(
    c: &Connection,
    scope: Scope<'_>,
    classes: &[KeyClass],
    input: &str,
    intent: Intent,
) -> Result<Lookup, DomainError> {
    match scope {
        Scope::Project { id, keys } => lookup_in(c, id, keys, classes, input, intent),
        Scope::Cross => {
            let mut codes: Vec<String> = Vec::new();
            // 记录的写法可能是 D 也可能是 R：两种字母都找候选代码。
            let letters: Vec<&str> = classes
                .iter()
                .flat_map(|c| match c {
                    KeyClass::Record(_) => vec!["D", "R"],
                    other => vec![other.letter()],
                })
                .collect();
            for &letter in &letters {
                for code in atm_domain::keys::project_code_candidates(input, letter) {
                    if !codes.contains(&code) {
                        codes.push(code);
                    }
                }
            }
            // 原来的规则切出的代码排在最后：空代码（`-T-0001`）、含 `~` 的代码（`AB~C-T-0001`）这类本机不会有的
            // 项目也照原来进缺失项目的分支（按编号查、查不到），不退回文字查询。
            for &letter in &letters {
                if let Some(code) = atm_domain::keys::legacy_code_candidate(input, letter)
                    && !codes.contains(&code)
                {
                    codes.push(code);
                }
            }
            let mut hits: Vec<Found> = Vec::new();
            let mut miss = None;
            let mut missing_legacy = None;
            for code in codes {
                let row: Option<(String, Option<i64>)> = c
                    .query_row(
                        "SELECT id, home_site FROM projects WHERE code = ?1",
                        [&code],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(db)?;
                let Some((id, home)) = row else {
                    // 本机没有这个代码的项目：原来的写法照原来按编号查（查不到任何条目），不退回文字查询。
                    // 只认原来的写法（`ProjectKeys::legacy`），同步写法在不存在的项目里认不出。
                    if missing_legacy.is_none() {
                        let legacy = ProjectKeys::legacy(code.clone());
                        missing_legacy = match lookup_in(c, "", &legacy, classes, input, intent)? {
                            Lookup::Hit(f) => Some(Lookup::Miss {
                                code,
                                class: Some(f.class),
                                legacy: true,
                            }),
                            m @ Lookup::Miss { .. } => Some(m),
                            Lookup::NotAKey => None,
                        };
                    }
                    continue;
                };
                let keys = with_home(c, &id, code, home)?;
                match lookup_in(c, &id, &keys, classes, input, intent)? {
                    Lookup::Hit(f) => hits.push(f),
                    m @ Lookup::Miss { .. } => {
                        miss.get_or_insert(m);
                    }
                    Lookup::NotAKey => {}
                }
            }
            if hits.len() > 1 {
                return Err(project_code_error(c, input, &hits)?);
            }
            Ok(match hits.pop() {
                Some(f) => Lookup::Hit(f),
                None => miss.or(missing_legacy).unwrap_or(Lookup::NotAKey),
            })
        }
    }
}

fn lookup_in(
    c: &Connection,
    project_id: &str,
    keys: &ProjectKeys,
    classes: &[KeyClass],
    input: &str,
    intent: Intent,
) -> Result<Lookup, DomainError> {
    let mut recognised: Vec<KeyClass> = Vec::new();
    let mut tried_record = false;
    for &class in classes {
        let (parsed, written_letter, class) = match class {
            KeyClass::Record(_) => {
                if tried_record {
                    continue;
                }
                tried_record = true;
                let Some((letter, parsed)) = keys.parse_record(input) else {
                    continue;
                };
                let letter = (!matches!(parsed, KeyRef::Id(_))).then_some(letter);
                let class = KeyClass::Record(letter.unwrap_or(RecordLetter::Other));
                (parsed, letter, class)
            }
            _ => match keys.parse_key(class, input) {
                Some(parsed) => (parsed, None, class),
                None => continue,
            },
        };
        recognised.push(class);
        if let Some(local_no) = resolve_ref(c, keys, project_id, class, parsed, input, intent)? {
            // 完整 ID 的记录：类按行的种类定（D 或 R）。
            let class = match (class, written_letter) {
                (KeyClass::Record(_), None) => {
                    KeyClass::Record(record_letter(c, project_id, local_no)?)
                }
                _ => class,
            };
            return Ok(Lookup::Hit(Found {
                code: keys.code().to_owned(),
                project_id: project_id.to_owned(),
                keys: keys.clone(),
                class,
                local_no,
                written_letter,
            }));
        }
    }
    Ok(match recognised.as_slice() {
        [] => Lookup::NotAKey,
        [one] => Lookup::Miss {
            code: keys.code().to_owned(),
            class: Some(*one),
            legacy: !keys.synced(),
        },
        _ => Lookup::Miss {
            code: keys.code().to_owned(),
            class: None,
            legacy: !keys.synced(),
        },
    })
}

fn record_letter(
    c: &Connection,
    project_id: &str,
    local_no: i64,
) -> Result<RecordLetter, DomainError> {
    let kind: Option<String> = c
        .query_row(
            "SELECT kind FROM records WHERE project_id = ?1 AND local_no = ?2",
            params![project_id, local_no],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)?;
    Ok(if kind.as_deref() == Some("DECISION") {
        RecordLetter::Decision
    } else {
        RecordLetter::Other
    })
}

/// 多于一个项目命中：`KEY_AMBIGUOUS`（`reason: "PROJECT_CODE"`，规格 §6.7.3），候选带项目代码，由调用方带上
/// `project` 重试。
fn project_code_error(
    c: &Connection,
    input: &str,
    hits: &[Found],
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
    .detail("reason", "PROJECT_CODE")
    .detail("input", input)
    .detail("candidates", Value::Array(candidates)))
}

/// 工具层对一个任务编号的分类（[`crate::write::Service::task_key_kind`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskKeyKind {
    /// 项目里认不出（或项目不存在、读不到）。
    NotAKey,
    /// 从未同步的项目认得出：只可能是原来的写法。
    Legacy,
    /// 同步过的项目认得出（任何写法；解析失败如 `~` 后缀匹配多条也算认出，由服务按编号报出）。
    Synced,
}

impl crate::write::Service {
    /// 派单入口与 `atm_task_create` 引用的分类：`input` 在项目 `project_code` 里是不是认得出的任务编号，以及项目
    /// 是否同步过（[`lookup`] 的显式项目作用域，只分类、不要求命中）。调用方据此决定准入，不自己解析编号。
    pub fn task_key_kind(&self, project_code: &str, input: &str) -> TaskKeyKind {
        let (code, input) = (atm_domain::keys::normalize(project_code), input.to_owned());
        self.store()
            .read(move |tx| -> Result<TaskKeyKind, DomainError> {
                let row: Option<(String, Option<i64>)> = tx
                    .query_row(
                        "SELECT id, home_site FROM projects WHERE code = ?1",
                        [&code],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(db)?;
                let Some((id, home)) = row else {
                    return Ok(TaskKeyKind::NotAKey);
                };
                let keys = with_home(tx, &id, code, home)?;
                let found = lookup(
                    tx,
                    Scope::Project {
                        id: &id,
                        keys: &keys,
                    },
                    &[KeyClass::Task],
                    &input,
                    Intent::Read,
                );
                Ok(match found {
                    Ok(Lookup::NotAKey) => TaskKeyKind::NotAKey,
                    _ if keys.synced() => TaskKeyKind::Synced,
                    _ => TaskKeyKind::Legacy,
                })
            })
            .unwrap_or(TaskKeyKind::NotAKey)
    }
}

/// 本项目某类条目的编号 → `local_no`（[`lookup`] 的显式项目作用域）。`Ok(None)` = 不像编号或没有这一条
/// （调用方报该类的 `*_NOT_FOUND`）。
pub(crate) fn resolve(
    c: &Connection,
    keys: &ProjectKeys,
    project_id: &str,
    class: KeyClass,
    input: &str,
    intent: Intent,
) -> Result<Option<i64>, DomainError> {
    let scope = Scope::Project {
        id: project_id,
        keys,
    };
    Ok(match lookup(c, scope, &[class], input, intent)? {
        Lookup::Hit(f) => Some(f.local_no),
        _ => None,
    })
}

/// 记录编号：返回写法里的字母（`CODE~<ULID>` 没有字母，为 `None`，调用方不核对种类）与 `local_no`。
pub(crate) fn resolve_record(
    c: &Connection,
    keys: &ProjectKeys,
    project_id: &str,
    input: &str,
    intent: Intent,
) -> Result<Option<(Option<RecordLetter>, i64)>, DomainError> {
    let scope = Scope::Project {
        id: project_id,
        keys,
    };
    let class = KeyClass::Record(RecordLetter::Other);
    Ok(match lookup(c, scope, &[class], input, intent)? {
        Lookup::Hit(f) => Some((f.written_letter, f.local_no)),
        _ => None,
    })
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
    .detail("reason", reason)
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
