//! Rust 源码的字符分类与生产代码切取（WI-01 守卫①②首先用；WI-03 守卫③复用，评审 R1-P2-01）。
//!
//! 由用到它的测试用 `#[path]` 引入：`domain/tests/key_guard.rs` 与 `store/tests/sync_exits.rs`、
//! `service/tests/sync_capture.rs`。每个字符分成代码、注释、字符串、字符字面量；`#[cfg(test)]` 的那一项按
//! 代码里的真实括号整段排除。
#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Code,
    Comment,
    Str,
    Char,
}

/// 每个字符属于代码、注释（`//`、可嵌套的 `/* */`）、字符串（含引号与前缀，`b"…"`、`r#"…"#`）还是字符字面量。
/// 生命周期的 `'` 算代码。
pub fn classify(b: &[char]) -> Vec<Kind> {
    let at = |i: usize| b.get(i).copied().unwrap_or('\0');
    let mut kinds = vec![Kind::Code; b.len()];
    let mut i = 0usize;
    while i < b.len() {
        let (c, start) = (b[i], i);
        let kind = if c == '/' && at(i + 1) == '/' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            Kind::Comment
        } else if c == '/' && at(i + 1) == '*' {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            Kind::Comment
        } else if let Some(end) = raw_string_end(b, i) {
            i = end;
            Kind::Str
        } else if c == '"' || (c == 'b' && at(i + 1) == '"') {
            i += if c == 'b' { 2 } else { 1 };
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            Kind::Str
        } else if c == '\'' && at(i + 1) == '\\' {
            i += 3;
            while i < b.len() && b[i] != '\'' {
                i += 1;
            }
            i += 1;
            Kind::Char
        } else if c == '\'' && at(i + 2) == '\'' {
            i += 3;
            Kind::Char
        } else if c.is_alphanumeric() || c == '_' {
            // 整个标识符按代码跳过，`r`、`b` 开头的标识符不会被当成字符串前缀。
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            continue;
        } else {
            i += 1;
            continue;
        };
        let end = i.min(b.len());
        kinds[start..end].fill(kind);
    }
    kinds
}

/// `r"…"`、`r#"…"#`、`br"…"` 从 `i` 开始时返回结尾之后的位置。
pub fn raw_string_end(b: &[char], i: usize) -> Option<usize> {
    let mut j = i;
    if b.get(j) == Some(&'b') {
        j += 1;
    }
    if b.get(j) != Some(&'r') {
        return None;
    }
    j += 1;
    let mut hashes = 0;
    while b.get(j) == Some(&'#') {
        hashes += 1;
        j += 1;
    }
    if b.get(j) != Some(&'"') {
        return None;
    }
    j += 1;
    while j < b.len() {
        if b[j] == '"' && (1..=hashes).all(|k| b.get(j + k) == Some(&'#')) {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(b.len())
}

/// 只留代码的骨架：注释、字符串、字符字面量换成空格（换行保留）。
pub fn skeleton(b: &[char], kinds: &[Kind]) -> Vec<char> {
    b.iter()
        .zip(kinds)
        .map(|(&c, &k)| if k == Kind::Code || c == '\n' { c } else { ' ' })
        .collect()
}

/// `#[cfg(test)]` 的那一项占的字符：从属性起，到骨架里第一个顶层 `;`（`#[cfg(test)] use …;`），或第一个 `{`
/// 配对的 `}`（模块、函数）。括号只数骨架里的，注释、字符串、字符字面量里的不算。
pub fn test_items(b: &[char], kinds: &[Kind]) -> Vec<bool> {
    const ATTR: &str = "#[cfg(test)]";
    let attr: Vec<char> = ATTR.chars().collect();
    let sk = skeleton(b, kinds);
    let mut out = vec![false; b.len()];
    let mut i = 0usize;
    while i + attr.len() <= sk.len() {
        if sk[i..i + attr.len()] != attr[..] {
            i += 1;
            continue;
        }
        let (mut j, mut nest, mut end) = (i + attr.len(), 0i64, sk.len());
        while j < sk.len() {
            match sk[j] {
                '(' | '[' => nest += 1,
                ')' | ']' => nest -= 1,
                ';' if nest == 0 => {
                    end = j + 1;
                    break;
                }
                '{' if nest == 0 => {
                    let mut depth = 0i64;
                    while j < sk.len() {
                        match sk[j] {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    end = (j + 1).min(sk.len());
                    break;
                }
                _ => {}
            }
            j += 1;
        }
        out[i..end].fill(true);
        i = end;
    }
    out
}

/// 生产代码的全文：`#[cfg(test)]` 的那一项换成空白（换行保留，行号与列不变）。
pub fn production_text(text: &str) -> String {
    let b: Vec<char> = text.chars().collect();
    let kinds = classify(&b);
    let excluded = test_items(&b, &kinds);
    b.iter()
        .zip(&excluded)
        .map(|(&c, &x)| if x && c != '\n' { ' ' } else { c })
        .collect()
}
