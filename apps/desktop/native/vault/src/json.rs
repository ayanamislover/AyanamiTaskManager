//! 会清零的 JSON 解析（ADR-020 §2.3「专用类型、离开作用域清零」；评审 r2 P1-03）。
//!
//! serde_json 有两处明文会留在抹不到的内存里：带转义的字符串先解进解析器内部的临时缓冲（scratch），释放时不清零；
//! 解析到一半失败时，已经解出的字符串和半成品容器由它直接丢弃。带明文的 JSON（keyring、条目明文、界面写入的请求体、
//! 渲染端消息）改用这里：
//!
//! - 字符串先扫一遍（校验转义、算出解码后的字节数），再写进按这个数分配的 `String`：不经临时缓冲，写的过程中不扩容；
//! - 解析中的对象与数组由会清零的 [`Doc`] 持有：任何一步失败，已经解出的字符串都被抹掉；重复的键被替换下来的值
//!   同样抹掉；
//! - 成功时交出的 [`Doc`] 离开作用域时抹掉全部字符串（[`scrub_json`]）。
//!
//! 语法与 serde_json 一致（RFC 8259；嵌套深度上限同为 128；孤立的代理项是错误）。数字的文本交给 serde_json 转成
//! `Number`：数字不是需要清零的内容，这样数值语义也和 serde_json 逐一相同。

use std::ops::{Deref, DerefMut};

use serde_json::{Map, Number, Value};
use zeroize::Zeroizing;

use crate::plain::scrub_json;

/// 嵌套深度上限（与 serde_json 的递归上限相同：第 128 层报错）。
pub const DEPTH_MAX: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Syntax,
    TooDeep,
    /// 严格模式（[`parse_strict`]）下同一个对象里出现重复的键。
    DuplicateKey,
}

/// 解析结果，或解析中的半成品：离开作用域时抹掉全部字符串（对象的键不算，键不是需要保护的内容）。
#[derive(Default)]
pub struct Doc(Value);

impl Doc {
    /// 交出整个值（之后这里是 `null`）。交出去的值由接手的一方负责清零。
    pub fn take(&mut self) -> Value {
        std::mem::take(&mut self.0)
    }
}

impl Deref for Doc {
    type Target = Value;
    fn deref(&self) -> &Value {
        &self.0
    }
}

impl DerefMut for Doc {
    fn deref_mut(&mut self) -> &mut Value {
        &mut self.0
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        scrub_json(&mut self.0);
    }
}

impl std::fmt::Debug for Doc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Doc(..)")
    }
}

/// 宽松模式：重复的键取后一个（与 serde_json 解析成 `Value` 相同），被替换下来的值抹掉。
pub fn parse(text: &[u8]) -> Result<Doc, Error> {
    Parser::new(text, false).document()
}

/// 严格模式：重复的键是错误（与 serde 派生的结构体相同）。
pub fn parse_strict(text: &[u8]) -> Result<Doc, Error> {
    Parser::new(text, true).document()
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    strict: bool,
    depth: usize,
}

fn hex4(s: &[u8], at: usize) -> Result<u32, Error> {
    let digits = s.get(at..at + 4).ok_or(Error::Syntax)?;
    let mut n = 0u32;
    for &d in digits {
        let v = match d {
            b'0'..=b'9' => d - b'0',
            b'a'..=b'f' => d - b'a' + 10,
            b'A'..=b'F' => d - b'A' + 10,
            _ => return Err(Error::Syntax),
        };
        n = n << 4 | u32::from(v);
    }
    Ok(n)
}

/// `s[at]` 是 `\u` 转义的反斜杠：解出一个字符（代理对算一个），返回它与转义占的字节数。
fn unicode(s: &[u8], at: usize) -> Result<(char, usize), Error> {
    let hi = hex4(s, at + 2)?;
    match hi {
        0xD800..=0xDBFF => {
            if s.get(at + 6) != Some(&b'\\') || s.get(at + 7) != Some(&b'u') {
                return Err(Error::Syntax);
            }
            let lo = hex4(s, at + 8)?;
            if !(0xDC00..=0xDFFF).contains(&lo) {
                return Err(Error::Syntax);
            }
            let c = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
            Ok((char::from_u32(c).ok_or(Error::Syntax)?, 12))
        }
        0xDC00..=0xDFFF => Err(Error::Syntax),
        _ => Ok((char::from_u32(hi).ok_or(Error::Syntax)?, 6)),
    }
}

fn simple_escape(b: u8) -> Option<char> {
    Some(match b {
        b'"' => '"',
        b'\\' => '\\',
        b'/' => '/',
        b'b' => '\u{8}',
        b'f' => '\u{c}',
        b'n' => '\n',
        b'r' => '\r',
        b't' => '\t',
        _ => return None,
    })
}

/// 整份输入已经是合法 UTF-8，引号与反斜杠都是 ASCII，所以两者之间的每一段也是。
fn run(s: &[u8]) -> Result<&str, Error> {
    std::str::from_utf8(s).map_err(|_| Error::Syntax)
}

impl<'a> Parser<'a> {
    fn new(s: &'a [u8], strict: bool) -> Self {
        Self {
            s,
            i: 0,
            strict,
            depth: 0,
        }
    }

    fn document(mut self) -> Result<Doc, Error> {
        std::str::from_utf8(self.s).map_err(|_| Error::Syntax)?;
        let doc = Doc(self.value()?);
        self.ws();
        if self.i != self.s.len() {
            // 尾部有多余的内容：已解出的整份随 doc 析构抹掉。
            return Err(Error::Syntax);
        }
        Ok(doc)
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Result<Value, Error> {
        self.ws();
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => self.string().map(Value::String),
            Some(b't') => self.literal(b"true", Value::Bool(true)),
            Some(b'f') => self.literal(b"false", Value::Bool(false)),
            Some(b'n') => self.literal(b"null", Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(Error::Syntax),
        }
    }

    fn enter(&mut self) -> Result<(), Error> {
        self.depth += 1;
        if self.depth >= DEPTH_MAX {
            return Err(Error::TooDeep);
        }
        self.i += 1;
        Ok(())
    }

    fn object(&mut self) -> Result<Value, Error> {
        self.enter()?;
        let mut out = Doc(Value::Object(Map::new()));
        self.ws();
        if !self.eat(b'}') {
            loop {
                self.ws();
                if self.peek() != Some(b'"') {
                    return Err(Error::Syntax);
                }
                let key = self.string()?;
                self.ws();
                if !self.eat(b':') {
                    return Err(Error::Syntax);
                }
                let value = self.value()?;
                let Value::Object(map) = &mut out.0 else {
                    unreachable!("the object under construction")
                };
                if let Some(mut old) = map.insert(key, value) {
                    scrub_json(&mut old);
                    if self.strict {
                        return Err(Error::DuplicateKey);
                    }
                }
                self.ws();
                if self.eat(b',') {
                    continue;
                }
                if self.eat(b'}') {
                    break;
                }
                return Err(Error::Syntax);
            }
        }
        self.depth -= 1;
        Ok(out.take())
    }

    fn array(&mut self) -> Result<Value, Error> {
        self.enter()?;
        let mut out = Doc(Value::Array(Vec::new()));
        self.ws();
        if !self.eat(b']') {
            loop {
                let value = self.value()?;
                let Value::Array(items) = &mut out.0 else {
                    unreachable!("the array under construction")
                };
                items.push(value);
                self.ws();
                if self.eat(b',') {
                    continue;
                }
                if self.eat(b']') {
                    break;
                }
                return Err(Error::Syntax);
            }
        }
        self.depth -= 1;
        Ok(out.take())
    }

    /// `self.i` 在开头的引号上。第一遍只校验、数字节；第二遍写进正好这么大的缓冲区。
    fn string(&mut self) -> Result<String, Error> {
        let s = self.s;
        let start = self.i + 1;
        let mut i = start;
        let mut len = 0usize;
        let mut escaped = false;
        loop {
            match s.get(i) {
                None => return Err(Error::Syntax),
                Some(b'"') => break,
                Some(b'\\') => {
                    escaped = true;
                    match s.get(i + 1) {
                        Some(&b) if simple_escape(b).is_some() => {
                            len += 1;
                            i += 2;
                        }
                        Some(b'u') => {
                            let (c, n) = unicode(s, i)?;
                            len += c.len_utf8();
                            i += n;
                        }
                        _ => return Err(Error::Syntax),
                    }
                }
                Some(0x00..=0x1f) => return Err(Error::Syntax),
                Some(_) => {
                    len += 1;
                    i += 1;
                }
            }
        }
        let end = i;
        // 第二遍在第一遍校验过的输入上不会失败；万一失败，已写的部分随 Zeroizing 抹掉。
        let mut out = Zeroizing::new(String::with_capacity(len));
        if escaped {
            let mut j = start;
            let mut from = start;
            while j < end {
                if s[j] != b'\\' {
                    j += 1;
                    continue;
                }
                out.push_str(run(&s[from..j])?);
                if s[j + 1] == b'u' {
                    let (c, n) = unicode(s, j)?;
                    out.push(c);
                    j += n;
                } else {
                    out.push(simple_escape(s[j + 1]).ok_or(Error::Syntax)?);
                    j += 2;
                }
                from = j;
            }
            out.push_str(run(&s[from..end])?);
        } else {
            out.push_str(run(&s[start..end])?);
        }
        debug_assert_eq!(out.len(), len);
        self.i = end + 1;
        Ok(std::mem::take(&mut *out))
    }

    fn literal(&mut self, word: &[u8], value: Value) -> Result<Value, Error> {
        if self.s.get(self.i..self.i + word.len()) != Some(word) {
            return Err(Error::Syntax);
        }
        self.i += word.len();
        Ok(value)
    }

    fn digits(&mut self) -> usize {
        let from = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        self.i - from
    }

    fn number(&mut self) -> Result<Value, Error> {
        let from = self.i;
        self.eat(b'-');
        match self.peek() {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(Error::Syntax),
        }
        if self.eat(b'.') && self.digits() == 0 {
            return Err(Error::Syntax);
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if self.digits() == 0 {
                return Err(Error::Syntax);
            }
        }
        let text = run(&self.s[from..self.i])?;
        serde_json::from_str::<Number>(text)
            .map(Value::Number)
            .map_err(|_| Error::Syntax)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plain::observe;

    const VALID: &[&str] = &[
        r#"{"a":1,"b":[true,false,null],"c":{"d":"e"}}"#,
        r#"  [ 1 , -0 , 0.5 , -1.25e-3 , 1E+2 , 18446744073709551615 , -9223372036854775808 , 1e308 ]  "#,
        r#""plain""#,
        r#""esc \" \\ \/ \b \f \n \r \t \u0000 \u001f \u00e9 \u4e2d \ud83d\ude00 é 中""#,
        r#"{"":"","k":"","dup":1,"dup":2}"#,
        r#"[[],{},[{}],{"x":[]}]"#,
        "123456789012345678901234567890",
        "0",
        "{\"\\u0041\":\"key escaped\"}",
    ];

    const INVALID: &[&str] = &[
        "",
        " ",
        "[1,]",
        "{\"a\":1,}",
        "01",
        "1.",
        ".5",
        "1e",
        "-",
        "+1",
        "\"unterminated",
        "\"ctrl \u{1} char\"",
        r#""bad \x escape""#,
        r#""\u12""#,
        r#""\ud800""#,
        r#""\ud800\u0041""#,
        r#""\udc00""#,
        "[1] 2",
        "{\"a\" 1}",
        "{1:2}",
        "tru",
        "nul",
        "[",
        "{",
        "1e400",
        "NaN",
    ];

    #[test]
    fn it_reads_what_serde_json_reads_and_refuses_what_it_refuses() {
        for text in VALID {
            let ours = parse(text.as_bytes()).unwrap_or_else(|e| panic!("{text}: {e:?}"));
            let theirs: Value = serde_json::from_str(text).unwrap();
            assert_eq!(*ours, theirs, "{text}");
        }
        for text in INVALID {
            assert!(serde_json::from_str::<Value>(text).is_err(), "{text}");
            assert!(parse(text.as_bytes()).is_err(), "{text}");
        }
        assert!(parse(b"\"\xff\"").is_err());
        let deep_ok = format!("{}{}", "[".repeat(DEPTH_MAX - 1), "]".repeat(DEPTH_MAX - 1));
        let deep_bad = format!("{}{}", "[".repeat(DEPTH_MAX), "]".repeat(DEPTH_MAX));
        assert!(serde_json::from_str::<Value>(&deep_ok).is_ok());
        assert!(parse(deep_ok.as_bytes()).is_ok());
        assert!(serde_json::from_str::<Value>(&deep_bad).is_err());
        assert_eq!(parse(deep_bad.as_bytes()).unwrap_err(), Error::TooDeep);
        assert_eq!(
            parse_strict(br#"{"dup":1,"dup":2}"#).unwrap_err(),
            Error::DuplicateKey
        );
        assert!(parse_strict(br#"{"a":{"b":1},"b":{"a":1}}"#).is_ok());
    }

    #[test]
    fn decoded_strings_are_exactly_sized() {
        let doc = parse(r#"["abc","a\nb\u00e9\ud83d\ude00",""]"#.as_bytes()).unwrap();
        for item in doc.as_array().unwrap() {
            let Value::String(s) = item else {
                unreachable!()
            };
            assert_eq!(s.capacity(), s.len(), "{s:?}");
        }
    }

    fn all_zero(seen: &[Vec<u8>]) -> bool {
        seen.iter().all(|b| b.iter().all(|&x| x == 0))
    }

    /// 成功、严格模式拒绝重复键、语法错误、中途超深：解出过的字符串都在释放前被抹成全零（观察的是那块分配本身）。
    #[test]
    fn every_path_scrubs_the_strings_it_decoded() {
        const A: &str = "SENTINEL-A-0123456789";
        const B: &str = "SENTINEL-B-with-escape\n-0123";
        let cases: Vec<(String, bool)> = vec![
            (
                format!(r#"{{"a":"{A}","b":["{}"]}}"#, B.replace('\n', "\\n")),
                true,
            ),
            (
                format!(r#"{{"a":"{A}","a":"{}"}}"#, B.replace('\n', "\\n")),
                false,
            ),
            (
                format!(r#"{{"a":"{A}","b":["{}", 1,"#, B.replace('\n', "\\n")),
                false,
            ),
            (
                format!(
                    r#"{{"a":"{A}","b":["{}"]}} trailing"#,
                    B.replace('\n', "\\n")
                ),
                false,
            ),
            (
                format!(
                    r#"{{"a":"{A}","b":["{}",{}"#,
                    B.replace('\n', "\\n"),
                    "[".repeat(DEPTH_MAX)
                ),
                false,
            ),
        ];
        for (text, ok) in cases {
            observe::start();
            let result = parse_strict(text.as_bytes());
            assert_eq!(result.is_ok(), ok, "{text}");
            drop(result);
            let seen = observe::finish();
            let mut sizes: Vec<usize> = seen.iter().map(Vec::len).collect();
            sizes.sort_unstable();
            assert!(
                sizes.contains(&A.len()) && sizes.contains(&B.len()),
                "{text}: {sizes:?}"
            );
            assert!(all_zero(&seen), "{text}");
        }
    }
}
