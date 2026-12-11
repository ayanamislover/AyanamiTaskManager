//! 项目级编号格式化器 `ProjectKeys`（ADR-019 §4、§5.3、§6；规格 `docs/multi-device-sync.md` §2.10、§2.11、§6.7；WI-01）。
//!
//! 对外输出的编号一律经过它，不直接调 [`crate::keys`] 的格式化函数（那些只在这里与 keys.rs 内部使用）。
//! 它持有项目代码、原机器号 `home_site`、歧义集合 `AK`（对照表里的全部 `old_key`，都是 `canon`）
//! 与每个歧义编号的候选。
//!
//! **从未同步的项目**（`home_site` 为 NULL）走 [`ProjectKeys::legacy`]：格式化与解析与 keys.rs 原来的函数
//! 逐字节相同，不认机器段、`~` 后缀与 `CODE~<ID>`，`local_no` 原样当编号（兼容合同「从未开启同步」一行）。

use crate::keys::{
    self, KeyClass, MAX_SITE, NO_MAX_IN_SEGMENT, NO_SEGMENT, RecordLetter, SUFFIX_MAX, SUFFIX_MIN,
};
use std::collections::BTreeMap;

/// 一个歧义编号（`canon ∈ AK`）的全部候选：当前持有这个号的条目，加上对照表里 `old_key = canon` 的实体。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Candidates {
    /// 当前持有这个号的条目 ID（没有人持有时为 `None`）。
    pub holder: Option<String>,
    /// 对照表里 `old_key = canon` 的实体 ID。
    pub aliased: Vec<String>,
}

impl Candidates {
    /// 去重后的全部候选 ID，持有者在前。
    pub fn all(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for id in self.holder.iter().chain(&self.aliased) {
            if !out.contains(&id.as_str()) {
                out.push(id);
            }
        }
        out
    }
}

/// 解析出的编号（§6.7.3）。找没找到由服务按 `(project_id, local_no)` 或 ID 查。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyRef {
    /// 普通编号或 `S<home>` 写法。`ambiguous` = `canon ∈ AK`：写入要返回 `KEY_AMBIGUOUS`，读取返回当前持有者。
    No {
        local_no: i64,
        canon: String,
        ambiguous: bool,
    },
    /// `X~S`：在 `canon(X)` 的全部候选里按 ID 后缀 `suffix`（已转大写）选。
    Suffix {
        local_no: i64,
        canon: String,
        suffix: String,
    },
    /// `CODE~<ULID>`：按 ID 找，类由调用方决定。
    Id(String),
}

/// 按后缀选候选的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick<'a> {
    One(&'a str),
    None,
    Many(Vec<&'a str>),
}

/// 项目级编号格式化器。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectKeys {
    code: String,
    home: Option<i64>,
    ambiguous: BTreeMap<String, Candidates>,
}

impl ProjectKeys {
    /// 从未同步的项目：与原来的格式化、解析完全相同。
    pub fn legacy(code: impl Into<String>) -> Self {
        ProjectKeys {
            code: code.into(),
            home: None,
            ambiguous: BTreeMap::new(),
        }
    }

    /// `home` 为 `None` 时等于 [`ProjectKeys::legacy`]（歧义集合忽略：从未同步的项目没有对照表）。
    pub fn new(
        code: impl Into<String>,
        home: Option<i64>,
        ambiguous: BTreeMap<String, Candidates>,
    ) -> Self {
        ProjectKeys {
            code: code.into(),
            home,
            ambiguous: if home.is_some() {
                ambiguous
            } else {
                BTreeMap::new()
            },
        }
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn home(&self) -> Option<i64> {
        self.home
    }

    /// 项目有原机器号（同步过，包括退出后：带机器段的编号保留）。
    pub fn synced(&self) -> bool {
        self.home.is_some()
    }

    /// 这个 `canon` 在歧义集合里时，它的候选。
    pub fn candidates(&self, canon: &str) -> Option<&Candidates> {
        self.ambiguous.get(canon)
    }

    /// 歧义集合 `AK`。
    pub fn ambiguous_keys(&self) -> impl Iterator<Item = &str> {
        self.ambiguous.keys().map(String::as_str)
    }

    /// 规范写法（§2.11）。从未同步的项目就是原来的写法；数据错误的 `local_no` 为 `None`。
    pub fn canon(&self, class: KeyClass, local_no: i64) -> Option<String> {
        if self.home.is_none() {
            return Some(keys::legacy_key(&self.code, class, local_no));
        }
        let (segment, n) = keys::split_local_no(local_no)?;
        Some(keys::canon_key(&self.code, class, segment, n))
    }

    /// 对外输出的编号（§6.7.4，N10 = B）。总能直接拿来写。
    pub fn format(&self, class: KeyClass, local_no: i64) -> String {
        let Some(home) = self.home else {
            return keys::legacy_key(&self.code, class, local_no);
        };
        // 数据错误（n = 0 或机器号越界）的行照原样输出，不 panic；这样的行本来就不能同步（§6.7.1 前置检查）。
        let Some((segment, n)) = keys::split_local_no(local_no) else {
            return keys::legacy_key(&self.code, class, local_no);
        };
        let canon = keys::canon_key(&self.code, class, segment, n);
        let Some(candidates) = self.ambiguous.get(&canon) else {
            return canon;
        };
        if segment.is_none() {
            return keys::canon_key(&self.code, class, Some(home), n);
        }
        let Some(holder) = candidates.holder.as_deref() else {
            return canon;
        };
        let others: Vec<&str> = candidates
            .all()
            .into_iter()
            .filter(|id| *id != holder)
            .collect();
        match suffix_len(holder, &others) {
            Some(len) => format!("{canon}~{}", tail(holder, len)),
            None => format!("{}~{holder}", self.code),
        }
    }

    pub fn task(&self, local_no: i64) -> String {
        self.format(KeyClass::Task, local_no)
    }

    pub fn blocker(&self, local_no: i64) -> String {
        self.format(KeyClass::Blocker, local_no)
    }

    pub fn review_request(&self, local_no: i64) -> String {
        self.format(KeyClass::ReviewRequest, local_no)
    }

    pub fn review_submission(&self, local_no: i64) -> String {
        self.format(KeyClass::ReviewSubmission, local_no)
    }

    pub fn record(&self, letter: RecordLetter, local_no: i64) -> String {
        self.format(KeyClass::Record(letter), local_no)
    }

    /// 展示用的编号：机器内序号 `n`，非原机器条目另给段机器号（ADR §6「显」一类）。从未同步的项目是 `(local_no, None)`。
    pub fn display_no(&self, local_no: i64) -> (i64, Option<i64>) {
        if self.home.is_none() {
            return (local_no, None);
        }
        match keys::split_local_no(local_no) {
            Some((segment, n)) => (n, segment),
            None => (local_no, None),
        }
    }

    /// 段机器号：原机器条目是 `home`。从未同步的项目为 `None`。
    pub fn site_of(&self, local_no: i64) -> Option<i64> {
        let home = self.home?;
        match keys::split_local_no(local_no) {
            Some((Some(s), _)) => Some(s),
            _ => Some(home),
        }
    }

    /// 解析任务、阻塞、评审请求、评审提交的编号（§6.7.3）。记录用 [`ProjectKeys::parse_record`]。
    pub fn parse_key(&self, class: KeyClass, input: &str) -> Option<KeyRef> {
        if self.home.is_none() {
            let no = match class {
                KeyClass::Task => keys::parse_task_key(&self.code, input),
                KeyClass::Blocker => keys::parse_blocker_key(&self.code, input),
                KeyClass::ReviewRequest => keys::parse_review_request_key(&self.code, input),
                KeyClass::ReviewSubmission => keys::parse_review_submission_key(&self.code, input),
                KeyClass::Record(_) => return self.parse_record(input).map(|(_, k)| k),
            }?;
            return Some(KeyRef::No {
                local_no: no,
                canon: keys::legacy_key(&self.code, class, no),
                ambiguous: false,
            });
        }
        self.parse_synced(class, &keys::normalize(input))
    }

    /// 解析记录编号：返回写法里的字母（`D` / `R`）与编号。`CODE~<ULID>` 没有字母，按 `R` 返回，由调用方按行的种类核对。
    pub fn parse_record(&self, input: &str) -> Option<(RecordLetter, KeyRef)> {
        if self.home.is_none() {
            let (letter, no) = keys::parse_record_key(&self.code, input)?;
            return Some((
                letter,
                KeyRef::No {
                    local_no: no,
                    canon: keys::legacy_key(&self.code, KeyClass::Record(letter), no),
                    ambiguous: false,
                },
            ));
        }
        let text = keys::normalize(input);
        if let Some(id) = self.full_id(&text) {
            return Some((RecordLetter::Other, KeyRef::Id(id)));
        }
        for letter in [RecordLetter::Decision, RecordLetter::Other] {
            if let Some(k) = self.parse_synced(KeyClass::Record(letter), &text) {
                return Some((letter, k));
            }
        }
        None
    }

    /// `CODE~<ULID>`。
    fn full_id(&self, text: &str) -> Option<String> {
        let id = text.strip_prefix(self.code.as_str())?.strip_prefix('~')?;
        (id.len() == 26 && is_crockford(id)).then(|| id.to_owned())
    }

    fn parse_synced(&self, class: KeyClass, text: &str) -> Option<KeyRef> {
        let home = self.home?;
        if let Some(id) = self.full_id(text) {
            return Some(KeyRef::Id(id));
        }
        let (body, suffix) = match text.rsplit_once('~') {
            Some((body, s)) => {
                if !(SUFFIX_MIN..=SUFFIX_MAX).contains(&s.len()) || !is_crockford(s) {
                    return None;
                }
                (body, Some(s))
            }
            None => (text, None),
        };
        let parts = keys::parse_parts(&self.code, class, body)?;
        let (local_no, canon, ambiguous) = match parts.site {
            None => {
                if parts.n >= NO_SEGMENT {
                    return None;
                }
                let canon = keys::canon_key(&self.code, class, None, parts.n);
                let ambiguous = self.ambiguous.contains_key(&canon);
                (parts.n, canon, ambiguous)
            }
            Some(s) => {
                if !(1..=NO_MAX_IN_SEGMENT).contains(&parts.n) || s > MAX_SITE {
                    return None;
                }
                if s == home {
                    // `S<home>` 写法直接定位原机器那条，不做歧义判断（`ali.old_key` 从不带 `S<home>`）。
                    (
                        parts.n,
                        keys::canon_key(&self.code, class, None, parts.n),
                        false,
                    )
                } else {
                    let canon = keys::canon_key(&self.code, class, Some(s), parts.n);
                    let ambiguous = self.ambiguous.contains_key(&canon);
                    ((s + 1) * NO_SEGMENT + parts.n, canon, ambiguous)
                }
            }
        };
        Some(match suffix {
            Some(s) => KeyRef::Suffix {
                local_no,
                canon,
                suffix: s.to_owned(),
            },
            None => KeyRef::No {
                local_no,
                canon,
                ambiguous,
            },
        })
    }
}

/// Crockford base32（ULID 的字母表：数字与大写字母，去掉 I、L、O、U）。
pub fn is_crockford(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_digit()
                || (b.is_ascii_uppercase() && !matches!(b, b'I' | b'L' | b'O' | b'U'))
        })
}

/// 能把 `holder` 与 `others` 互相区分开的最短 ID 后缀长度（从 `SUFFIX_MIN` 起）；到 `SUFFIX_MAX` 仍不行为 `None`。
pub fn suffix_len(holder: &str, others: &[&str]) -> Option<usize> {
    (SUFFIX_MIN..=SUFFIX_MAX).find(|&len| {
        let mine = tail(holder, len);
        others.iter().all(|o| tail(o, len) != mine)
    })
}

/// ID 末尾 `len` 个字节（ULID 是 ASCII）；切不到字符边界时整个 ID。
fn tail(id: &str, len: usize) -> &str {
    let start = id.len().saturating_sub(len);
    id.get(start..).unwrap_or(id)
}

/// 在候选里找 ID 以 `suffix` 结尾的（§2.11 `X~S`）。
pub fn pick_by_suffix<'a>(candidates: &[&'a str], suffix: &str) -> Pick<'a> {
    let hits: Vec<&'a str> = candidates
        .iter()
        .copied()
        .filter(|id| id.ends_with(suffix))
        .collect();
    match hits.as_slice() {
        [] => Pick::None,
        [one] => Pick::One(one),
        _ => Pick::Many(hits),
    }
}
