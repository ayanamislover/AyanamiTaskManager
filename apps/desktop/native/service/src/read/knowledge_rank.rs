//! 知识搜索放宽（ATM-T-1219）。
//!
//! 严格搜索（每个词都要命中）一条都没有时才走这里：按“命中了几个词、命中在哪个字段”打分排序。
//! Agent 常把问题整句丢进来（「怎么连腾讯云服务器」「CI 为什么 fmt 失败了却还是绿的」），整句或其中某个
//! 词在原文里没有，严格搜索就落空；放宽后命中最多的条目排在前面，回执标 `relaxed: true`。
//!
//! 词的来源：原词，加上中日韩文字连续三个字及以上时切出的相邻两字片段（中文不按空格分词，整句只算一个词）。
//! 打分（每个片段取命中的最高字段，不跨字段累加）：标题 3；摘要、使用场景、别名、标签 2；适用范围、slug、正文 1。
//! 原词的分数翻倍。
//!
//! 只在正文里命中两字片段的条目不算命中：「怎么」「还是」这类片段几乎每篇正文都有，留下它们等于把整个库按
//! 噪声排序。条目至少要在元数据（标题、摘要、使用场景、别名、标签、适用范围、slug）里命中一个片段，或在
//! 正文里命中一个原词。

use super::db;
use super::knowledge::like_pattern;
use crate::write::internal;
use atm_domain::error::DomainError;
use rusqlite::Transaction;
use rusqlite::types::ToSql;
use serde_json::{Map, Value, json};

/// 片段数上限：原词在前、两字片段在后，超出的丢掉。query 最长 500 字，不设上限 SQL 会很长。
pub(crate) const MAX_UNITS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unit {
    pub text: String,
    /// 原词（不是切出来的两字片段）。
    pub whole: bool,
}

/// 不靠空格分词的文字：中日韩统一表意文字（含扩展 A、兼容区）、平假名、片假名、谚文音节。
fn unspaced(c: char) -> bool {
    matches!(c,
        '\u{4E00}'..='\u{9FFF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{3040}'..='\u{30FF}'
        | '\u{AC00}'..='\u{D7AF}')
}

/// 原词加两字片段，不分大小写去重。
pub(crate) fn units(terms: &[String]) -> Vec<Unit> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Unit> = Vec::new();
    for t in terms {
        if seen.insert(t.to_lowercase()) {
            out.push(Unit {
                text: t.clone(),
                whole: true,
            });
        }
    }
    for t in terms {
        let chars: Vec<char> = t.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if !unspaced(chars[i]) {
                i += 1;
                continue;
            }
            let start = i;
            while i < chars.len() && unspaced(chars[i]) {
                i += 1;
            }
            if i - start < 3 {
                continue;
            }
            for w in chars[start..i].windows(2) {
                let bigram: String = w.iter().collect();
                if seen.insert(bigram.to_lowercase()) {
                    out.push(Unit {
                        text: bigram,
                        whole: false,
                    });
                }
            }
        }
    }
    out.truncate(MAX_UNITS);
    out
}

/// 放宽后的一页：命中 metadata（同严格搜索的 search_rows），按分数降序、同分 id 倒序。
pub(crate) fn relaxed_rows(
    tx: &Transaction<'_>,
    tag: Option<&str>,
    include_archived: bool,
    units: &[Unit],
    limit: usize,
    offset: usize,
) -> Result<Vec<Map<String, Value>>, DomainError> {
    if units.is_empty() {
        return Ok(Vec::new());
    }
    let mut values: Vec<(String, Box<dyn ToSql>)> = vec![
        ("@tag".into(), Box::new(tag.map(str::to_owned))),
        ("@archived".into(), Box::new(i64::from(include_archived))),
        ("@limit".into(), Box::new(limit as i64)),
        ("@offset".into(), Box::new(offset as i64)),
    ];
    let has = |field: &str, i: usize| format!("instr(lower({field}), lower(@u{i})) > 0");
    let mut scores = Vec::new();
    let mut gates = Vec::new();
    for (i, u) in units.iter().enumerate() {
        values.push((format!("@u{i}"), Box::new(u.text.clone())));
        values.push((format!("@p{i}"), Box::new(like_pattern(&u.text))));
        let weight = if u.whole { 2 } else { 1 };
        let title = has("f.title", i);
        let middle = ["f.summary", "f.use_when", "f.aliases", "f.tags"]
            .map(|f| has(f, i))
            .join(" OR ");
        let low = [has("f.applies_to", i), has("e.slug", i)].join(" OR ");
        let body = format!("f.body LIKE @p{i} ESCAPE '\\'");
        scores.push(format!(
            "CASE WHEN {title} THEN {} WHEN {middle} THEN {} WHEN {low} OR {body} THEN {weight} ELSE 0 END",
            3 * weight,
            2 * weight
        ));
        gates.push(format!("{title} OR {middle} OR {low}"));
        if u.whole {
            gates.push(body);
        }
    }
    let sql = format!(
        "SELECT version, archived, metadata FROM (
           SELECT e.id AS id, e.version AS version, e.archived AS archived, f.metadata AS metadata,
                  ({}) AS score
           FROM knowledge_fts f JOIN knowledge_entries e ON e.id = f.entry_id
           WHERE (@archived = 1 OR e.archived = 0)
             AND (@tag IS NULL OR EXISTS (SELECT 1 FROM json_each(f.metadata, '$.tags') WHERE value = @tag))
             AND ({})
         )
         ORDER BY score DESC, id DESC LIMIT @limit OFFSET @offset",
        scores.join(" + "),
        gates.join(" OR ")
    );
    let mut st = tx.prepare(&sql).map_err(db)?;
    let named: Vec<(&str, &dyn ToSql)> = values
        .iter()
        .filter(|(name, _)| sql.contains(name.as_str()))
        .map(|(name, v)| (name.as_str(), v.as_ref()))
        .collect();
    let rows = st
        .query_map(named.as_slice(), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(db)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db)?;
    rows.into_iter()
        .map(|(version, archived, metadata)| {
            let Value::Object(mut m) = serde_json::from_str(&metadata).map_err(internal)? else {
                return Err(internal("knowledge metadata is not an object"));
            };
            m.insert("version".into(), json!(version));
            m.insert("archived".into(), json!(archived == 1));
            Ok(m)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(terms: &[&str]) -> Vec<(String, bool)> {
        units(&terms.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>())
            .into_iter()
            .map(|u| (u.text, u.whole))
            .collect()
    }

    #[test]
    fn unspaced_runs_of_three_or_more_add_bigrams() {
        assert_eq!(
            texts(&["怎么连腾讯云"]),
            [
                ("怎么连腾讯云".to_owned(), true),
                ("怎么".to_owned(), false),
                ("么连".to_owned(), false),
                ("连腾".to_owned(), false),
                ("腾讯".to_owned(), false),
                ("讯云".to_owned(), false),
            ]
        );
        // 两个字的词、拉丁词不切；混排时只切中文那一段。
        assert_eq!(
            texts(&["备份", "fmt"]),
            [("备份".to_owned(), true), ("fmt".to_owned(), true)]
        );
        assert_eq!(
            texts(&["Rust版本号"]),
            [
                ("Rust版本号".to_owned(), true),
                ("版本".to_owned(), false),
                ("本号".to_owned(), false),
            ]
        );
    }

    #[test]
    fn units_are_deduplicated_and_capped() {
        // 原词与片段相同时只留原词；不同原词切出的相同片段只留一个。
        assert_eq!(
            texts(&["腾讯", "腾讯云"]),
            [
                ("腾讯".to_owned(), true),
                ("腾讯云".to_owned(), true),
                ("讯云".to_owned(), false),
            ]
        );
        let long: String = (0..60).filter_map(|i| char::from_u32(0x4E00 + i)).collect();
        let u = units(&[long]);
        assert_eq!(u.len(), MAX_UNITS);
        assert!(u[0].whole && u[1..].iter().all(|u| !u.whole));
    }
}
