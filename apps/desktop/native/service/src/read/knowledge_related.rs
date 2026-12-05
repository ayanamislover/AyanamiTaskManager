//! brief 被动推送的相关知识（ATM-T-1221）。
//!
//! Agent 不会每次都记得去搜知识库。begin / brief 时拿“正在做什么”去和知识条目比，挑最多 3 条附在 brief 的
//! `knowledge` 里，Agent 不用记得去搜，相关的条目自己出现。
//!
//! 方向是反过来的：不是把任务标题切词去搜知识（标题是长句，切出来的词大多是噪声），而是拿每条知识自己写好的
//! `tags`、`aliases`（作者为“什么时候该想起它”挑的词）去任务文字里找。两条路径算相关：
//!
//! - **仓库**：条目的 `appliesTo` 里写着本项目绑定的某个路径。
//! - **关键词**：条目至少两个 tag / alias 出现在任务文字里，并且其中至少一个是少见词（最多
//!   [`RARE_DF`] 条知识有它）。「windows」「排障」这类很多条目都有的词，凑两个也不够，
//!   不然提到 Windows 的任务会把一堆无关条目推出来。
//!
//! 拉丁字母开头或结尾的关键词按词边界匹配（「ci」不会命中 decision）；中文按子串匹配。排序：仓库命中在前，
//! 再按关键词的稀有度之和（Σ ln(1 + N/df)）降序，同分 id 倒序。

use super::db;
use atm_domain::error::DomainError;
use rusqlite::{Transaction, params};
use serde_json::{Value, json};
use std::collections::HashMap;

/// 最多推几条。
pub(crate) const MAX_RELATED: usize = 3;
/// 少见词：最多这么多条知识带着它。
pub(crate) const RARE_DF: usize = 2;
/// why 里列出的命中词最多几个。
const WHY_WORDS: usize = 4;

struct Candidate {
    id: String,
    title: String,
    keywords: Vec<String>,
    applies_to: Vec<String>,
}

fn lines(s: &str) -> impl Iterator<Item = &str> {
    s.split('\n').map(str::trim).filter(|t| !t.is_empty())
}

/// 路径比较用：小写、分隔符统一成 `\`、去掉末尾分隔符。
fn path_form(s: &str) -> String {
    s.to_lowercase()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_owned()
}

fn latin(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

/// 路径名里的字符：字母数字（含中文等）以及 Windows 文件名里常见的 ASCII 标点。`\` 是组件分隔符，不算。
///
/// 空格、逗号、分号、全角标点算边界：appliesTo 里路径后面常跟说明（「R:\Repo\Foo（2026-12 状态）」
/// 「R:\Repo\Foo, R:\Other」）。代价是名字里带空格的相邻目录（`R:\Repo\Foo Bar`）会被当成 `R:\Repo\Foo`
/// 的说明而命中——自由文本里分不出“空格是名字的一部分”还是“路径到此为止”（peer ATM-T-1218 r2 R2-1，
/// 已知限制，写在 docs/local-knowledge.md）。
fn path_char(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(
            c,
            '_' | '-'
                | '.'
                | '+'
                | '&'
                | '\''
                | '@'
                | '#'
                | '$'
                | '%'
                | '!'
                | '~'
                | '^'
                | '='
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
        )
}

/// `applies`（已 [`path_form`]）里出现了项目路径 `repo`（已 [`path_form`]），并且落在路径组件边界上：
/// 前面不是路径字符或 `\`，后面是结尾、`\`（子目录也算）或非路径字符（「（2026-12 状态）」这类说明）。
/// `R:\Repo\Foo` 不命中 `R:\Repo\FooBar`。只有盘符的绑定（`r:`）不比，它说明不了是哪个仓库
/// （peer ATM-T-1218 r1 F3）。
fn names_repo(applies: &str, repo: &str) -> bool {
    if !repo.contains('\\') {
        return false;
    }
    let mut from = 0;
    while let Some(at) = applies[from..].find(repo) {
        let start = from + at;
        let end = start + repo.len();
        let before = applies[..start].chars().next_back();
        let after = applies[end..].chars().next();
        let left_ok = !before.is_some_and(|c| path_char(c) || c == '\\');
        let right_ok = !after.is_some_and(path_char);
        if left_ok && right_ok {
            return true;
        }
        from = start + repo.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// `keyword`（已小写）出现在 `text`（已小写）里；拉丁字母那一端要落在词边界上。
fn occurs(text: &str, keyword: &str) -> bool {
    let (Some(first), Some(last)) = (keyword.chars().next(), keyword.chars().last()) else {
        return false;
    };
    let mut from = 0;
    while let Some(at) = text[from..].find(keyword) {
        let start = from + at;
        let end = start + keyword.len();
        let before = text[..start].chars().next_back();
        let after = text[end..].chars().next();
        let left_ok = !latin(first) || !before.is_some_and(latin);
        let right_ok = !latin(last) || !after.is_some_and(latin);
        if left_ok && right_ok {
            return true;
        }
        from = start + first.len_utf8();
    }
    false
}

/// 与 `context`（任务标题等）和本项目路径相关的知识，最多 [`MAX_RELATED`] 条：`{id, title, why}`。
pub(crate) fn related(
    tx: &Transaction<'_>,
    project_id: &str,
    context: &[String],
) -> Result<Vec<Value>, DomainError> {
    let mut st = tx
        .prepare(
            "SELECT e.id, f.title, f.tags, f.aliases, f.applies_to
             FROM knowledge_fts f JOIN knowledge_entries e ON e.id = f.entry_id
             WHERE e.archived = 0",
        )
        .map_err(db)?;
    let candidates: Vec<Candidate> = st
        .query_map([], |r| {
            let (tags, aliases, applies): (String, String, String) =
                (r.get(2)?, r.get(3)?, r.get(4)?);
            let mut keywords: Vec<String> = Vec::new();
            for k in lines(&tags).chain(lines(&aliases)) {
                let k = k.to_lowercase();
                if k.chars().count() >= 2 && !keywords.contains(&k) {
                    keywords.push(k);
                }
            }
            Ok(Candidate {
                id: r.get(0)?,
                title: r.get(1)?,
                keywords,
                applies_to: lines(&applies).map(path_form).collect(),
            })
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let paths: Vec<String> = tx
        .prepare("SELECT canonical_path FROM project_paths WHERE project_id = ?1")
        .map_err(db)?
        .query_map(params![project_id], |r| r.get::<_, String>(0))
        .map_err(db)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db)?
        .iter()
        .map(|p| path_form(p))
        .filter(|p| !p.is_empty())
        .collect();
    let text = context.join("\n").to_lowercase();
    let mut df: HashMap<&str, usize> = HashMap::new();
    for c in &candidates {
        for k in &c.keywords {
            *df.entry(k.as_str()).or_default() += 1;
        }
    }
    let n = candidates.len() as f64;
    let mut scored: Vec<(bool, f64, &Candidate, Vec<&str>)> = Vec::new();
    for c in &candidates {
        let in_repo = c
            .applies_to
            .iter()
            .any(|a| paths.iter().any(|p| names_repo(a, p)));
        let hits: Vec<&str> = c
            .keywords
            .iter()
            .map(String::as_str)
            .filter(|k| occurs(&text, k))
            .collect();
        let rare = hits.iter().any(|k| df[k] <= RARE_DF);
        let by_words = hits.len() >= 2 && rare;
        if !in_repo && !by_words {
            continue;
        }
        let score = hits.iter().map(|k| (1.0 + n / df[k] as f64).ln()).sum();
        scored.push((in_repo, score, c, hits));
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.total_cmp(&a.1))
            .then_with(|| b.2.id.cmp(&a.2.id))
    });
    Ok(scored
        .into_iter()
        .take(MAX_RELATED)
        .map(|(in_repo, _, c, hits)| {
            let mut why = Vec::new();
            if in_repo {
                why.push("适用范围含本仓库".to_owned());
            }
            if hits.len() >= 2 {
                let words: Vec<&str> = hits.iter().take(WHY_WORDS).copied().collect();
                why.push(format!("任务里提到 {}", words.join("、")));
            }
            json!({ "id": c.id, "title": c.title, "why": why.join("；") })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin_keywords_match_on_word_boundaries() {
        assert!(occurs("修 ci 里 pwsh 的退出码", "ci"));
        assert!(occurs("(ci)", "ci"));
        assert!(!occurs("a decision", "ci"));
        assert!(!occurs("cis", "ci"));
        // 只有左边界拦得住：结尾的 ci 右边没有字母。
        assert!(!occurs("gucci", "ci"));
        assert!(occurs("github-actions 的 run", "github-actions"));
        // 中文按子串：中文与中文相邻不是边界问题。
        assert!(occurs("连腾讯云服务器", "腾讯云"));
        // 中英混排的关键词：拉丁那一端看边界，中文那一端不看。
        assert!(occurs("要改 rust版本号", "rust版本"));
        assert!(!occurs("trust版本", "rust版本"));
        // 第一个出现不在边界上，后面的在：仍算出现。
        assert!(occurs("decision ci", "ci"));
    }

    #[test]
    fn repository_paths_match_on_component_boundaries() {
        let repo = path_form(r"R:\Repo\Foo");
        for (applies, want) in [
            (r"R:/Repo/Foo（2026-12 状态）", true),
            (r"R:\Repo\Foo", true),
            (r"仓库 R:\Repo\Foo\apps\desktop", true),
            (r"R:\Repo\Foo, R:\Other", true),
            (r"R:\Repo\FooBar", false),
            (r"R:\Repo\Foo.old", false),
            // 前面紧接 `\` 或路径字符：是别的路径的一部分。
            (r"D:\Mirror\R:\Repo\Foo", false),
            (r"XR:\Repo\Foo", false),
            (r"r:\repo\foo-bak", false),
            (r"R:\Repo\Foo+Tools", false),
            (r"R:\Repo\Foo&Tools", false),
            (r"R:\Repo\Foo(old)", false),
            // 空格后面是说明还是名字的一部分分不出来：当说明（已知限制）。
            (r"R:\Repo\Foo (2026-12)", true),
            // 第一处不在边界上、第二处在：算。
            (r"R:\Repo\FooBar; R:\Repo\Foo", true),
        ] {
            assert_eq!(names_repo(&path_form(applies), &repo), want, "{applies}");
        }
        // 只有盘符的绑定说明不了是哪个仓库。
        assert!(!names_repo(&path_form(r"R:\Anything"), &path_form(r"R:\")));
        // 中文目录名：后面接着中文字符就是同一个组件还没完。
        let cn = path_form(r"R:\自动化");
        assert!(!names_repo(&path_form(r"R:\自动化招标文件审核"), &cn));
        assert!(names_repo(&path_form(r"R:\自动化\x"), &cn));
    }

    #[test]
    fn paths_compare_case_and_separator_blind() {
        assert_eq!(path_form(r"R:\Project_All\Foo\"), r"r:\project_all\foo");
        assert_eq!(path_form("R:/Project_All/Foo"), r"r:\project_all\foo");
    }
}
