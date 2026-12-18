//! 公开 key 的格式化与解析（01 W-001、W-009、W-012；00 C-11、C-15）。
//!
//! - 所有 key 入参先 trim（JS 语义）再转大写（00 C-15，放宽方向：2.x 区分大小写的旧调用照样能解析）。
//! - 编号部分只认 ASCII 数字，按数值比较，补零位数不限（`ATM-T-12` 与 `ATM-T-0012` 是同一项），
//!   超过 JS 安全整数的不认。
//! - 解析只看格式与项目代码；「这个编号的行是否存在」由服务按 `(project_id, local_no)` 查，
//!   所以另一个项目的 key 永远解析不到本项目的行。

use crate::text::js_trim;

/// JS `Number.MAX_SAFE_INTEGER`。
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

// ---- 多台电脑同步的编号段（ADR-019 §4；规格 §1、§2.10、§2.11）----
// 与规格 §1 的常量总表一致（WI-06 在 `sync-protocol/src/desk/limits.rs` 定义同名常量）。

/// 机器 `s` 的条目 `local_no = (s + 1) × NO_SEGMENT + n`。
pub const NO_SEGMENT: i64 = 1_000_000;
/// 一个编号段里最大的 `n`。
pub const NO_MAX_IN_SEGMENT: i64 = 999_999;
/// 最大机器号。
pub const MAX_SITE: i64 = 9_999;
/// `~` 后缀的最短、最长字符数。
pub const SUFFIX_MIN: usize = 6;
pub const SUFFIX_MAX: usize = 11;

/// 有公开编号的几类条目。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyClass {
    Task,
    Blocker,
    ReviewRequest,
    ReviewSubmission,
    Record(RecordLetter),
}

impl KeyClass {
    /// 编号里的类字母。
    pub fn letter(self) -> &'static str {
        match self {
            KeyClass::Task => "T",
            KeyClass::Blocker => "B",
            KeyClass::ReviewRequest => "RR",
            KeyClass::ReviewSubmission => "RS",
            KeyClass::Record(RecordLetter::Decision) => "D",
            KeyClass::Record(RecordLetter::Other) => "R",
        }
    }

    /// 补零位数：记录 3 位，其余 4 位（超过位数时原样）。
    fn width(self) -> usize {
        match self {
            KeyClass::Record(_) => 3,
            _ => 4,
        }
    }

    /// 这类条目所在的表。
    pub fn table(self) -> &'static str {
        match self {
            KeyClass::Task => "work_items",
            KeyClass::Blocker => "blockers",
            KeyClass::ReviewRequest => "review_requests",
            KeyClass::ReviewSubmission => "review_submissions",
            KeyClass::Record(_) => "records",
        }
    }
}

/// 原来的写法（从未同步的项目）：`local_no` 原样当编号。
pub fn legacy_key(project_code: &str, class: KeyClass, local_no: i64) -> String {
    match class {
        KeyClass::Task => task_key(project_code, local_no),
        KeyClass::Blocker => blocker_key(project_code, local_no),
        KeyClass::ReviewRequest => review_request_key(project_code, local_no),
        KeyClass::ReviewSubmission => review_submission_key(project_code, local_no),
        KeyClass::Record(letter) => record_key(project_code, letter, local_no),
    }
}

/// 规范写法 `canon`（§2.11）：原机器条目（`segment` 为 `None`）不带机器段，其余带 `S<s>`（十进制、无前导零）。
pub fn canon_key(project_code: &str, class: KeyClass, segment: Option<i64>, n: i64) -> String {
    let width = class.width();
    match segment {
        None => format!("{project_code}-{}-{n:0width$}", class.letter()),
        Some(s) => format!("{project_code}-S{s}-{}-{n:0width$}", class.letter()),
    }
}

/// `local_no` 拆成（段机器号，段内序号）（§2.10）：`< NO_SEGMENT` 是原机器条目，段机器号为 `None`。
/// `n = 0`、机器号超过 `MAX_SITE`、`local_no < 1` 都是数据错误，返回 `None`。
pub fn split_local_no(local_no: i64) -> Option<(Option<i64>, i64)> {
    if local_no < 1 {
        return None;
    }
    if local_no < NO_SEGMENT {
        return Some((None, local_no));
    }
    let (s, n) = (local_no / NO_SEGMENT - 1, local_no % NO_SEGMENT);
    (n != 0 && s <= MAX_SITE).then_some((Some(s), n))
}

/// 机器 `site` 的第 `n` 号条目的 `local_no`；越界为 `None`。
pub fn encode_local_no(site: i64, n: i64) -> Option<i64> {
    ((0..=MAX_SITE).contains(&site) && (1..=NO_MAX_IN_SEGMENT).contains(&n))
        .then(|| (site + 1) * NO_SEGMENT + n)
}

/// 编号去掉项目代码后的两部分：机器段（写法里的 `S<s>`）与编号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyParts {
    pub site: Option<i64>,
    pub n: i64,
}

/// 按「代码-[S<s>-]类-编号」拆一个**已规范化**（[`normalize`]）的编号；不判断机器号与编号的范围。
/// 只给同步过的项目用：编号至少一位（§10.5：`ATM-D-7` 的 canon 是 `ATM-D-007`）。从未同步的项目走原来的
/// `parse_*_key`（记录仍要求至少 3 位，W-012）。
pub fn parse_parts(project_code: &str, class: KeyClass, text: &str) -> Option<KeyParts> {
    let rest = text.strip_prefix(project_code)?.strip_prefix('-')?;
    let (site, rest) = match machine_segment(rest) {
        Some((s, r)) => (Some(s), r),
        None => (None, rest),
    };
    let digits = rest.strip_prefix(class.letter())?.strip_prefix('-')?;
    Some(KeyParts {
        site,
        n: digits_value(digits, 1)?,
    })
}

/// `S<数字>-…` → (机器号, 余下)。没有类字母是 `S`，所以不会和类混淆。
fn machine_segment(rest: &str) -> Option<(i64, &str)> {
    let after = rest.strip_prefix('S')?;
    let (digits, tail) = after.split_once('-')?;
    Some((digits_value(digits, 1)?, tail))
}

/// 从一个完整编号里拆出可能的项目代码（ADR §4「项目代码与机器段的歧义」）：先是按最后一个 `-<类>-` 切出的
/// 代码（原来的规则），它以 `-S<数字>` 结尾时再给去掉机器段的代码。`~` 后缀先去掉；`CODE~<ULID>` 只有一个代码。
/// 哪一个成立由服务按本机的项目决定（两个都成立时 `KEY_AMBIGUOUS`，`reason: "PROJECT_CODE"`）。
pub fn project_code_candidates(input: &str, letter: &str) -> Vec<String> {
    let text = normalize(input);
    // `CODE~<26 位 ULID>`：完整 ID 写法只有一个代码，就是 `~` 前面的整段（代码本身可以含 `-T-` 这类片段，
    // 例如 `A-T-B`，不能据此排除）。后缀最长 11 位，26 位的尾巴只可能是完整 ID。
    let ulid = |id: &str| {
        id.len() == 26
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b.is_ascii_uppercase() && !b"ILOU".contains(&b)))
    };
    let body = match text.rsplit_once('~') {
        Some((code, id)) if ulid(id) => {
            return if code.is_empty() {
                Vec::new()
            } else {
                vec![code.to_owned()]
            };
        }
        Some((body, _)) => body,
        None => text.as_str(),
    };
    let marker = format!("-{letter}-");
    let Some(at) = body.rfind(&marker) else {
        return Vec::new();
    };
    let digits = &body[at + marker.len()..];
    if at == 0 || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Vec::new();
    }
    let code = &body[..at];
    let mut out = vec![code.to_owned()];
    if let Some((short, segment)) = code.rsplit_once('-')
        && !short.is_empty()
        && segment.len() > 1
        && segment.starts_with('S')
        && segment[1..].bytes().all(|b| b.is_ascii_digit())
    {
        out.push(short.to_owned());
    }
    out
}

/// 原来跨项目列表认编号的规则切出的项目代码（2.x 与 3.0 基线的 `split_task_key`：规范化后按最后一个
/// `-<类>-` 切，前面整段就是代码）。它可以是空串、可以含 `~`，这样的代码不会是本机的项目（项目代码大写字母
/// 开头、只有大写字母、数字与连字符），只用来让「本机没有这个代码的项目」的输入照原来按编号查（查不到），
/// 不退回文字查询（评审第 4 轮 P1-01）。现存项目一律按 [`project_code_candidates`] 与项目自己的规则判断。
pub fn legacy_code_candidate(input: &str, letter: &str) -> Option<String> {
    let text = normalize(input);
    let (code, _) = text.rsplit_once(&format!("-{letter}-"))?;
    Some(code.to_owned())
}

/// C-15：trim 后转大写。
pub fn normalize(input: &str) -> String {
    js_trim(input).to_uppercase()
}

pub fn task_key(project_code: &str, local_no: i64) -> String {
    format!("{project_code}-T-{local_no:04}")
}

/// 阻塞记录的公开 key（C-11 起完成门不再外泄内部 id）。2.x 没有 blocker key，这是 v6 新增的格式。
pub fn blocker_key(project_code: &str, local_no: i64) -> String {
    format!("{project_code}-B-{local_no:04}")
}

pub fn review_request_key(project_code: &str, local_no: i64) -> String {
    format!("{project_code}-RR-{local_no:04}")
}

pub fn review_submission_key(project_code: &str, local_no: i64) -> String {
    format!("{project_code}-RS-{local_no:04}")
}

/// 记录 key：DECISION 是 `D`，其余种类都是 `R`，补零到 3 位。
pub fn record_key(project_code: &str, kind: RecordLetter, local_no: i64) -> String {
    format!("{project_code}-{}-{local_no:03}", kind.letter())
}

/// quick task 的 key（全局，不带项目代码）。
pub fn quick_key(local_no: i64) -> String {
    format!("Q-{local_no:04}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RecordLetter {
    /// `D`：DECISION。
    Decision,
    /// `R`：DECISION 以外的种类。
    Other,
}

impl RecordLetter {
    fn letter(self) -> char {
        match self {
            RecordLetter::Decision => 'D',
            RecordLetter::Other => 'R',
        }
    }
}

/// `{CODE}-T-<数字>` → local_no。
pub fn parse_task_key(project_code: &str, input: &str) -> Option<i64> {
    number_after(&normalize(input), &format!("{project_code}-T-"), 1)
}

pub fn parse_blocker_key(project_code: &str, input: &str) -> Option<i64> {
    number_after(&normalize(input), &format!("{project_code}-B-"), 1)
}

pub fn parse_review_request_key(project_code: &str, input: &str) -> Option<i64> {
    number_after(&normalize(input), &format!("{project_code}-RR-"), 1)
}

pub fn parse_review_submission_key(project_code: &str, input: &str) -> Option<i64> {
    number_after(&normalize(input), &format!("{project_code}-RS-"), 1)
}

/// 证据 `atm_record` 的 key（W-012）：`{CODE}-D-` 或 `{CODE}-R-` 加**至少 3 位**数字。
pub fn parse_record_key(project_code: &str, input: &str) -> Option<(RecordLetter, i64)> {
    let text = normalize(input);
    let rest = text.strip_prefix(project_code)?.strip_prefix('-')?;
    let (letter, digits) = match rest.strip_prefix("D-") {
        Some(d) => (RecordLetter::Decision, d),
        None => (RecordLetter::Other, rest.strip_prefix("R-")?),
    };
    Some((letter, digits_value(digits, 3)?))
}

fn number_after(text: &str, prefix: &str, min_digits: usize) -> Option<i64> {
    digits_value(text.strip_prefix(prefix)?, min_digits)
}

fn digits_value(digits: &str, min_digits: usize) -> Option<i64> {
    if digits.len() < min_digits || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // 前导零任意多，先去掉再判断大小，避免 "000…0001" 溢出解析。
    let significant = digits.trim_start_matches('0');
    if significant.len() > 16 {
        return None;
    }
    let value: u64 = if significant.is_empty() {
        0
    } else {
        significant.parse().ok()?
    };
    (value <= MAX_SAFE_INTEGER).then_some(value as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn w001_task_keys_parse_with_any_padding() {
        assert_eq!(parse_task_key("ATM", "ATM-T-12"), Some(12));
        assert_eq!(parse_task_key("ATM", "ATM-T-0012"), Some(12));
        assert_eq!(
            parse_task_key("ATM", "ATM-T-0000000000000000000012"),
            Some(12)
        );
        assert_eq!(task_key("ATM", 12), "ATM-T-0012");
        assert_eq!(task_key("ATM", 12345), "ATM-T-12345");
    }

    #[test]
    fn c15_keys_are_trimmed_and_uppercased() {
        assert_eq!(parse_task_key("ATM", "  atm-t-0012\u{FEFF}"), Some(12));
        assert_eq!(parse_review_request_key("ATM", "atm-rr-1"), Some(1));
    }

    #[test]
    fn w001_malformed_or_foreign_keys_do_not_parse() {
        for bad in [
            "OTHER-T-0012",
            "ATM-T-12a",
            "ATM-T-",
            "ATM-T--1",
            "ATM-T-+1",
            "ATM-T-1 2",
            "ATM-T-１２",
            "ATMX-T-0012",
            "ATM-D-012",
            "ATM-T-9007199254740992",
        ] {
            assert_eq!(parse_task_key("ATM", bad), None, "{bad}");
        }
        assert_eq!(
            parse_task_key("ATM", "ATM-T-9007199254740991"),
            Some(9_007_199_254_740_991)
        );
    }

    #[test]
    fn w009_review_keys_keep_their_own_prefix() {
        assert_eq!(parse_review_request_key("ATM", "ATM-RR-0001"), Some(1));
        assert_eq!(parse_review_request_key("ATM", "ATM-RS-0001"), None);
        assert_eq!(parse_review_request_key("ATM", "OTH-RR-0001"), None);
        assert_eq!(parse_review_submission_key("ATM", "ATM-RS-7"), Some(7));
        assert_eq!(review_request_key("ATM", 1), "ATM-RR-0001");
        assert_eq!(review_submission_key("ATM", 1), "ATM-RS-0001");
    }

    #[test]
    fn w012_record_keys_need_three_digits() {
        assert_eq!(
            parse_record_key("ATM", "ATM-D-0398"),
            Some((RecordLetter::Decision, 398))
        );
        assert_eq!(
            parse_record_key("ATM", "atm-r-001"),
            Some((RecordLetter::Other, 1))
        );
        assert_eq!(parse_record_key("ATM", "ATM-D-98"), None);
        assert_eq!(parse_record_key("ATM", "ATM-X-398"), None);
        assert_eq!(parse_record_key("ATM", "OTH-D-398"), None);
        assert_eq!(record_key("ATM", RecordLetter::Decision, 398), "ATM-D-398");
        assert_eq!(record_key("ATM", RecordLetter::Other, 7), "ATM-R-007");
    }

    #[test]
    fn c11_blocker_keys_round_trip() {
        assert_eq!(blocker_key("ATM", 3), "ATM-B-0003");
        assert_eq!(parse_blocker_key("ATM", "atm-b-3"), Some(3));
        assert_eq!(parse_blocker_key("ATM", "ATM-T-3"), None);
        assert_eq!(quick_key(5), "Q-0005");
    }
}
