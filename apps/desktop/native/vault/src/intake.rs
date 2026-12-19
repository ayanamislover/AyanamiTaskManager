//! 存密钥时读出要存的值（`atm secret set`，ATM-D-807）：整个文件、`.env` / `.properties` 里的一个键，或者二进制文件的
//! base64。错误里没有内容；明文只在会清零的缓冲区里。

use crate::secret::{SecretBytes, SecretText};
use serde_json::Value;
use std::io::{self, Read};

/// 来源至多这么大。值本身的上限（`limits::ENV_MAX`）由服务核对；文件里可能还有别的键，所以放宽。
const SOURCE_MAX: u64 = 1024 * 1024;

/// 怎么从来源里取出值。
#[derive(Clone, Copy, Debug)]
pub enum Form<'a> {
    /// 整个内容就是值。
    Whole,
    /// `键=值` 的一行。
    Entry(&'a str),
    /// 二进制内容转成标准 base64。
    Base64,
}

#[derive(Debug)]
pub enum Refusal {
    Io(io::Error),
    TooLarge,
    NotText,
    /// 没有这个键。
    NoEntry(String),
    /// 这一行的引号没有收尾：值跨了多行，只取得到第一行。
    Unclosed(String),
}

pub fn read(source: impl Read, form: Form<'_>) -> Result<SecretText, Refusal> {
    // 一次分配够大：读的过程中不扩容，不留下没清零的旧缓冲区。
    let mut bytes = Vec::with_capacity(SOURCE_MAX as usize + 1);
    let read = source.take(SOURCE_MAX + 1).read_to_end(&mut bytes);
    let bytes = SecretBytes::new(bytes);
    read.map_err(Refusal::Io)?;
    if bytes.len() as u64 > SOURCE_MAX {
        return Err(Refusal::TooLarge);
    }
    if matches!(form, Form::Base64) {
        return Ok(base64(bytes.expose_secret()));
    }
    let text = std::str::from_utf8(bytes.expose_secret()).map_err(|_| Refusal::NotText)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match form {
        Form::Entry(key) => entry(text, key),
        _ => Ok(SecretText::copy_from(whole(text))),
    }
}

/// 已经在手上的文字（环境变量）：同整个文件。
pub fn text(value: &SecretText) -> Result<SecretText, Refusal> {
    read(value.expose_secret().as_bytes(), Form::Whole)
}

/// 放进请求体；发完用 [`crate::plain::scrub_json`] 清零。
pub fn to_json(value: SecretText) -> Value {
    Value::String(value.expose_secret().to_owned())
}

/// 只有一行时去掉行尾换行（编辑器与 `echo` 加的）；多行的（PEM 私钥）原样保留。
fn whole(text: &str) -> &str {
    let line = text
        .strip_suffix('\n')
        .map_or(text, |t| t.strip_suffix('\r').unwrap_or(t));
    if line.contains('\n') { text } else { line }
}

/// `key` 的值（规则同 docs/secrets-vault.md §6.12 的 `.env`）：同名的后者胜出。
fn entry(text: &str, key: &str) -> Result<SecretText, Refusal> {
    let raw = text
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (name, value) = line.split_once('=')?;
            (!line.starts_with('#') && name.trim() == key).then_some(value)
        })
        .next_back()
        .ok_or_else(|| Refusal::NoEntry(key.to_owned()))?;
    let unquoted = raw;
    let raw = raw.trim();
    let quoted = |q: char| {
        let rest = raw.strip_prefix(q)?;
        closing(rest, q).map(|end| &rest[..end])
    };
    if let Some(inner) = quoted('\'') {
        return Ok(SecretText::copy_from(inner));
    }
    if let Some(inner) = quoted('"') {
        let mut value = String::with_capacity(inner.len());
        let mut chars = inner.chars().peekable();
        while let Some(c) = chars.next() {
            let escaped = match (c, chars.peek()) {
                ('\\', Some('n')) => Some('\n'),
                ('\\', Some('r')) => Some('\r'),
                ('\\', Some('t')) => Some('\t'),
                ('\\', Some(&other @ ('\\' | '"'))) => Some(other),
                _ => None,
            };
            if escaped.is_some() {
                chars.next();
            }
            value.push(escaped.unwrap_or(c));
        }
        return Ok(SecretText::new(value));
    }
    if let Some(quote @ ('"' | '\'')) = raw.chars().next()
        && !raw[1..].contains(quote)
    {
        return Err(Refusal::Unclosed(key.to_owned()));
    }
    // 注释是空白后面的 `#`：在去掉首尾空白之前找，`键= # 待填写` 才是空的。
    let end = unquoted
        .char_indices()
        .zip(unquoted.chars().skip(1))
        .find(|((_, before), c)| *c == '#' && before.is_whitespace())
        .map_or(unquoted.len(), |((at, _), _)| at);
    Ok(SecretText::copy_from(unquoted[..end].trim()))
}

/// 收尾引号的位置：后面只能是空白或注释，否则这个引号是值的一部分。双引号里的 `\"` 不算。
fn closing(rest: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in rest.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && quote == '"' {
            escaped = true;
        } else if c == quote {
            let after = rest[at + 1..].trim_start();
            return (after.is_empty() || after.starts_with('#')).then_some(at);
        }
    }
    None
}

fn base64(bytes: &[u8]) -> SecretText {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (0..3).fold(0, |n, i| {
            n << 8 | usize::from(chunk.get(i).copied().unwrap_or(0))
        });
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(ALPHABET[n >> (18 - 6 * i) & 63])
            } else {
                '='
            });
        }
    }
    SecretText::new(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_read_from_env_and_properties_lines() {
        let text = "\u{feff}# K=no\r\nexport K = first\r\nstorePassword=a=b#c\\d\nQ=\"x\\\"y\\nz\" # note\n\
                    S='a\\n\"b' \nO=\"a\"b\nC=v # note\nK=last\nE=\n\
                    T= # later\nH=#lit\nM=\"-----BEGIN\nTAB=v\t# note\n";
        let get = |key| entry(text, key).ok().map(|v| v.expose_secret().to_owned());
        assert_eq!(get("K").as_deref(), Some("last"));
        assert_eq!(get("storePassword").as_deref(), Some("a=b#c\\d"));
        assert_eq!(get("Q").as_deref(), Some("x\"y\nz"));
        assert_eq!(get("S").as_deref(), Some("a\\n\"b"));
        assert_eq!(get("O").as_deref(), Some("\"a\"b"));
        assert_eq!(get("C").as_deref(), Some("v"));
        assert_eq!(get("E").as_deref(), Some(""));
        assert_eq!(get("T").as_deref(), Some(""));
        assert_eq!(get("H").as_deref(), Some("#lit"));
        assert_eq!(get("TAB").as_deref(), Some("v"));
        assert!(matches!(entry(text, "M"), Err(Refusal::Unclosed(_))));
        assert!(matches!(entry(text, "missing"), Err(Refusal::NoEntry(_))));
        assert_eq!(whole("tok\r\n"), "tok");
        assert_eq!(whole("tok"), "tok");
        assert_eq!(whole("-----BEGIN\nx\n"), "-----BEGIN\nx\n");
        for (plain, encoded) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"\xff\xfe\xfd\xfb", "//79+w=="),
        ] {
            assert_eq!(base64(plain).expose_secret(), encoded);
        }
    }
}
