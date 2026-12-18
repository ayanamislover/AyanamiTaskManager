//! 评审报告的解析（ATM-T-1286；原型是 codex-peer skill 的 `analyzeReport`）：首行结论、发现项与建议的
//! `review_submit`。格式由 [`crate::review_prompt`] 规定；旧报告的几种写法也认（`**P1-1：…**`、`**R10-P1-01：…**`）。
//!
//! 规则：
//! - 结论只看第一个非空行：`结论：APPROVED` / `结论：CHANGES_REQUESTED`（`APPROVED_WITH_FOLLOWUPS` 当 APPROVED）；
//!   复核标准的报告模板第一行只写结论词，也认。
//! - 发现项是单独一行的粗体标题：固定格式 `**<ID> · P<n> · <类别>：<标题>**`；一条固定格式都没有时才按旧写法
//!   解析。代码块里的行、旧写法里以「已解决」等开头的回顾行跳过；同一 ID 与等级只算一次。
//! - 有 P1 或首行是 CHANGES_REQUESTED → CHANGES_REQUESTED；只有 P2/P3 → APPROVED_WITH_FOLLOWUPS（前 20 条，
//!   每条 400 字）；否则 APPROVED。首行与解析结果对不上时给 warning，结论按更严的一边。

/// 报告首行的结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Approved,
    ChangesRequested,
}

/// 发现项用的是哪种写法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Fixed,
    Legacy,
    None,
}

/// 一个发现项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub id: String,
    /// 1、2、3。
    pub severity: u8,
    /// 固定格式里的类别；旧写法没有。
    pub category: Option<String>,
    pub title: String,
}

/// 建议提交的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Submit {
    Approved,
    ApprovedWithFollowups(Vec<String>),
    ChangesRequested,
}

impl Submit {
    pub fn verdict(&self) -> &'static str {
        match self {
            Submit::Approved => "APPROVED",
            Submit::ApprovedWithFollowups(_) => "APPROVED_WITH_FOLLOWUPS",
            Submit::ChangesRequested => "CHANGES_REQUESTED",
        }
    }
}

/// 一份报告的解析结果。`submit` 为 `None` 表示报告没有可认的结论（派单按失败处理）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Analysis {
    pub verdict: Option<Verdict>,
    pub format: Format,
    pub findings: Vec<Finding>,
    pub submit: Option<Submit>,
    pub warnings: Vec<String>,
}

impl Analysis {
    /// `[P1, P2, P3]` 各几条。
    pub fn counts(&self) -> [usize; 3] {
        let mut c = [0; 3];
        for f in &self.findings {
            c[usize::from(f.severity - 1)] += 1;
        }
        c
    }
}

/// followups 的条数与每条字数上限（与 review_submit 的校验一致）。
pub const FOLLOWUPS_MAX: usize = 20;
pub const FOLLOWUP_CHARS: usize = 400;

pub fn analyze(text: &str) -> Analysis {
    let verdict = parse_verdict(text);
    let (format, findings) = parse_findings(text);
    let mut warnings = Vec::new();
    if format == Format::Legacy {
        warnings.push("发现项不是固定格式，按旧写法解析，可能有遗漏或误判。".to_owned());
    }
    let submit = verdict.map(|v| suggest(v, &findings, &mut warnings));
    Analysis {
        verdict,
        format,
        findings,
        submit,
        warnings,
    }
}

fn suggest(verdict: Verdict, findings: &[Finding], warnings: &mut Vec<String>) -> Submit {
    let has_p1 = findings.iter().any(|f| f.severity == 1);
    let minor: Vec<&Finding> = findings.iter().filter(|f| f.severity != 1).collect();
    if verdict == Verdict::Approved && has_p1 {
        warnings.push(
            "报告首行是 APPROVED，但解析到 P1；建议按 CHANGES_REQUESTED 处理前先读报告核对。"
                .to_owned(),
        );
    }
    if verdict == Verdict::ChangesRequested && !has_p1 {
        warnings.push(
            "报告首行是 CHANGES_REQUESTED，但没解析到 P1；可能是标题没按格式写，读报告核对。"
                .to_owned(),
        );
    }
    if has_p1 || verdict == Verdict::ChangesRequested {
        return Submit::ChangesRequested;
    }
    if minor.is_empty() {
        return Submit::Approved;
    }
    if minor.len() > FOLLOWUPS_MAX {
        warnings.push(format!(
            "非阻塞发现 {} 条，followups 上限 {FOLLOWUPS_MAX}，只放了前 {FOLLOWUPS_MAX} 条。",
            minor.len()
        ));
    }
    Submit::ApprovedWithFollowups(
        minor
            .iter()
            .take(FOLLOWUPS_MAX)
            .map(|f| {
                clip_utf16(
                    &format!("{} · P{}：{}", f.id, f.severity, f.title),
                    FOLLOWUP_CHARS,
                )
            })
            .collect(),
    )
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

pub fn parse_verdict(text: &str) -> Option<Verdict> {
    let first = strip_bom(text).lines().find(|l| !l.trim().is_empty())?;
    let mut norm = first.trim().trim_start_matches('#').trim_start();
    norm = norm.strip_prefix("**").unwrap_or(norm);
    norm = norm.strip_suffix("**").unwrap_or(norm);
    let norm = norm.trim();
    let word = match norm.strip_prefix("结论") {
        Some(rest) => {
            let rest = rest.trim_start();
            let rest = rest.strip_prefix('：').or_else(|| rest.strip_prefix(':'))?;
            rest.trim_start()
        }
        // 复核标准的报告模板：第一行只写结论词。
        None => norm,
    };
    let word = word.trim().trim_matches(|c| c == '*' || c == '`').trim();
    // 通过只认整行恰好是结论词（可以包一层 ** 或反引号）：「APPROVED / CHANGES_REQUESTED」「APPROVED？」之类没有
    // 定论的不能当成通过提交（peer R1-3）。要求修改照旧认开头（模板里「CHANGES_REQUESTED ← …」照抄也算）：
    // 认错了也只是多一轮，不会放过阻塞项。
    if matches!(word, "APPROVED_WITH_FOLLOWUPS" | "APPROVED") {
        return Some(Verdict::Approved);
    }
    let after = word.strip_prefix("CHANGES_REQUESTED")?;
    (!after
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_'))
    .then_some(Verdict::ChangesRequested)
}

/// 按 UTF-16 码元截断（服务端的长度口径），不拆开一个字符（peer R1-15）。
fn clip_utf16(text: &str, max: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= max
        })
        .collect()
}

pub fn parse_findings(text: &str) -> (Format, Vec<Finding>) {
    let mut fixed = Vec::new();
    let mut legacy = Vec::new();
    let mut in_fence = false;
    for line in strip_bom(text).lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let Some(body) = list_prefix_stripped(line).strip_prefix("**") else {
            continue;
        };
        // 标识、等级、类别里都没有 `*`，标题取到第一个 `**` 为止：第一个 `**` 就是粗体的结尾。
        let Some(close) = body.find("**") else {
            continue;
        };
        let (inner, rest) = (&body[..close], &body[close + 2..]);
        if let Some(f) = fixed_finding(inner, rest) {
            fixed.push(f);
        } else if let Some(f) = legacy_finding(inner, rest) {
            legacy.push(f);
        }
    }
    let (format, pick) = if !fixed.is_empty() {
        (Format::Fixed, fixed)
    } else if !legacy.is_empty() {
        (Format::Legacy, legacy)
    } else {
        (Format::None, Vec::new())
    };
    let mut seen = std::collections::HashSet::new();
    let findings = pick
        .into_iter()
        .filter(|f| seen.insert((f.id.clone(), f.severity)))
        .collect();
    (format, findings)
}

/// 去掉行首的空白、`#` 标题标记与列表标记（`-`、`*`、`+`、`1.`、`1)`）。
fn list_prefix_stripped(line: &str) -> &str {
    let mut s = line.trim_start();
    let hashes = s.len() - s.trim_start_matches('#').len();
    if (1..=6).contains(&hashes) {
        let after = &s[hashes..];
        if after.starts_with(char::is_whitespace) {
            s = after.trim_start();
        }
    }
    if let Some(after) = s.strip_prefix(['-', '*', '+'])
        && after.starts_with(char::is_whitespace)
    {
        return after.trim_start();
    }
    let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0
        && let Some(after) = s[digits..].strip_prefix(['.', ')'])
        && after.starts_with(char::is_whitespace)
    {
        return after.trim_start();
    }
    s
}

fn split_colon(s: &str) -> Option<(&str, &str)> {
    let at = s.find(['：', ':'])?;
    let colon = s[at..].chars().next()?.len_utf8();
    Some((&s[..at], &s[at + colon..]))
}

fn severity(s: &str) -> Option<u8> {
    match s {
        "P1" => Some(1),
        "P2" => Some(2),
        "P3" => Some(3),
        _ => None,
    }
}

/// `<ID> · P<n> · <类别>：<标题>`。
fn fixed_finding(inner: &str, rest: &str) -> Option<Finding> {
    let mut parts = inner.splitn(3, '·');
    let id = parts.next()?.trim();
    let sev = severity(parts.next()?.trim())?;
    let (category, title) = split_colon(parts.next()?.trim_start())?;
    let id_ok = id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    let category = category.trim();
    if !id_ok || category.is_empty() {
        return None;
    }
    let mut title = clean_title(title.trim());
    if title.is_empty() {
        title = tail_title(rest);
    }
    Some(Finding {
        id: id.to_owned(),
        severity: sev,
        category: Some(category.to_owned()),
        title,
    })
}

/// 旧写法：`P1-1：…`、`P1：…`、`R10-P1-01：…`；粗体里只有标识时取粗体后的第一句。
fn legacy_finding(inner: &str, rest: &str) -> Option<Finding> {
    let (id, title) = split_colon(inner)?;
    let id = id.trim();
    let sev = legacy_severity(id)?;
    let mut title = clean_title(title.trim());
    if title.is_empty() {
        title = clean_title(&tail_title(rest));
    }
    const RECAP: [&str; 9] = [
        "已解决",
        "已关闭",
        "关闭",
        "已修复",
        "已闭合",
        "已处理",
        "resolved",
        "closed",
        "fixed",
    ];
    let lower = title.to_lowercase();
    if RECAP.iter().any(|r| lower.starts_with(r)) {
        return None;
    }
    Some(Finding {
        id: id.to_owned(),
        severity: sev,
        category: None,
        title,
    })
}

/// `(?:[A-Za-z][A-Za-z0-9]*-)?P[1-3](?:-[A-Za-z0-9]+)*` 的等级。
fn legacy_severity(id: &str) -> Option<u8> {
    let segs: Vec<&str> = id.split('-').collect();
    let alnum = |s: &&str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric());
    let word = |s: &str| {
        s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && s.chars().all(|c| c.is_ascii_alphanumeric())
    };
    if segs.len() >= 2
        && word(segs[0])
        && let Some(sev) = severity(segs[1])
        && segs[2..].iter().all(alnum)
    {
        return Some(sev);
    }
    let sev = severity(segs[0])?;
    segs[1..].iter().all(alnum).then_some(sev)
}

/// 去掉 Markdown 链接、「——（非）阻塞……」尾巴与结尾标点。
fn clean_title(t: &str) -> String {
    let mut s = unlink(t);
    let mut from = 0;
    while let Some(at) = s[from..].find("——").map(|i| i + from) {
        let after = s[at + "——".len()..].trim_start();
        let after = after.strip_prefix('非').unwrap_or(after);
        if after.starts_with("阻塞") {
            s.truncate(at);
            break;
        }
        from = at + "——".len();
    }
    s.trim_end_matches(|c: char| c.is_whitespace() || "。．.；;，,".contains(c))
        .trim()
        .to_owned()
}

/// `[文字](链接)` → `文字`。
fn unlink(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let parsed = after.find(']').and_then(|close| {
            let label = &after[..close];
            let tail = after[close + 1..].strip_prefix('(')?;
            let end = tail.find(')')?;
            (!label.is_empty()).then(|| (label, &tail[end + 1..]))
        });
        match parsed {
            Some((label, tail)) => {
                out.push_str(&rest[..open]);
                out.push_str(label);
                rest = tail;
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 粗体里只有标识时，取粗体后的第一句当标题。
fn tail_title(rest: &str) -> String {
    let s = rest.trim_start();
    let s = s
        .strip_prefix('：')
        .or_else(|| s.strip_prefix(':'))
        .unwrap_or(s)
        .trim_start();
    let end = s.find(['。', '；']).unwrap_or(s.len());
    s[..end].trim().chars().take(200).collect()
}
