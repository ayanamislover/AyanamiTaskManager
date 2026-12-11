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
//! **资源预算**（评审 r3 P2-02）：每个调用方按自己的格式给出 [`Limits`]（整份输入、嵌套深度、单个字符串、单个
//! 数字的文本、值的个数）。超出时报 [`Error::TooLarge`] / [`Error::TooDeep`]，已经解出的部分同样在释放前抹掉；字符串
//! 在分配之前就按预算判，不会先分配再拒绝。
//!
//! **与 serde_json 的关系**（评审 r3 P2-01，按实际覆盖收窄）：在预算之内，「合法 / 不合法」的判定与解析出的值和
//! serde_json 1.x 解析成 `Value` 相同。依据是两类测试：手选的边界样例（转义、代理对、控制字符、数字边界、尾随内容、
//! 深度），以及与 serde_json 对照的差分属性测试（随机生成的合法文档及其各种写法、随机字节、对合法文档的随机变异与
//! 截断，见本文件的 `differential` 测试）。没有逐条证明等价；预算本身是有意的差别（serde_json 只限深度）。
//! 数字的文本交给 serde_json 转成 `Number`：数字不是需要清零的内容，数值语义因此与 serde_json 相同，但转换时可能经过
//! serde_json 自己的临时缓冲。「不经临时缓冲」只针对这里自己解码的字符串。
//!
//! 清零的保证限于正常返回与错误返回：`panic = "abort"`、内存耗尽、进程被结束时析构不会运行；解码时的少量标量
//! 临时量与寄存器也不在逐字节清零之内。

use std::ops::{Deref, DerefMut};

use serde_json::{Map, Number, Value};
use zeroize::Zeroizing;

use crate::plain::scrub_json;

/// 嵌套深度上限的默认值（与 serde_json 的递归上限相同：第 128 层报错）。
pub const DEPTH_MAX: usize = 128;

/// 资源预算。每一项都是「超过就报错」的上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// 整份输入的字节数。
    pub input: usize,
    /// 嵌套深度：进入第 `depth` 层对象或数组时报错（`DEPTH_MAX` 时与 serde_json 相同，最多 127 层）。
    pub depth: usize,
    /// 单个字符串（含对象的键）解码后的字节数。
    pub string: usize,
    /// 单个数字的文本长度（字节）。
    pub number: usize,
    /// 值的个数：对象、数组、字符串、数字、`true` / `false` / `null` 各算一个，键不算。
    pub nodes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Syntax,
    TooDeep,
    /// 超出 [`Limits`] 的输入、字符串、数字或值个数预算。
    TooLarge,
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
pub fn parse(text: &[u8], limits: &Limits) -> Result<Doc, Error> {
    Parser::new(text, false, limits).document()
}

/// 严格模式：同一个对象里重复的键是错误（本批两个调用方都是固定字段的对象，与它们原来的 serde 派生结构体一致）。
pub fn parse_strict(text: &[u8], limits: &Limits) -> Result<Doc, Error> {
    Parser::new(text, true, limits).document()
}

struct Parser<'a> {
    limits: Limits,
    nodes: usize,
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
    fn new(s: &'a [u8], strict: bool, limits: &Limits) -> Self {
        Self {
            limits: *limits,
            nodes: 0,
            s,
            i: 0,
            strict,
            depth: 0,
        }
    }

    fn document(mut self) -> Result<Doc, Error> {
        if self.s.len() > self.limits.input {
            return Err(Error::TooLarge);
        }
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
        self.nodes += 1;
        if self.nodes > self.limits.nodes {
            return Err(Error::TooLarge);
        }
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
        if self.depth >= self.limits.depth {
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
        // 预算在分配之前判：超出时什么都没分配，已经解出的其他部分随调用链上的 Doc 抹掉。
        if len > self.limits.string {
            return Err(Error::TooLarge);
        }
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
        if self.i - from > self.limits.number {
            return Err(Error::TooLarge);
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

    /// 只限深度（与 serde_json 一样），其余不限：对照 serde_json 时用。
    pub(super) const ANY: Limits = Limits {
        input: usize::MAX,
        depth: DEPTH_MAX,
        string: usize::MAX,
        number: usize::MAX,
        nodes: usize::MAX,
    };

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
            let ours = parse(text.as_bytes(), &ANY).unwrap_or_else(|e| panic!("{text}: {e:?}"));
            let theirs: Value = serde_json::from_str(text).unwrap();
            assert_eq!(*ours, theirs, "{text}");
        }
        for text in INVALID {
            assert!(serde_json::from_str::<Value>(text).is_err(), "{text}");
            assert!(parse(text.as_bytes(), &ANY).is_err(), "{text}");
        }
        assert!(parse(b"\"\xff\"", &ANY).is_err());
        let deep_ok = format!("{}{}", "[".repeat(DEPTH_MAX - 1), "]".repeat(DEPTH_MAX - 1));
        let deep_bad = format!("{}{}", "[".repeat(DEPTH_MAX), "]".repeat(DEPTH_MAX));
        assert!(serde_json::from_str::<Value>(&deep_ok).is_ok());
        assert!(parse(deep_ok.as_bytes(), &ANY).is_ok());
        assert!(serde_json::from_str::<Value>(&deep_bad).is_err());
        assert_eq!(
            parse(deep_bad.as_bytes(), &ANY).unwrap_err(),
            Error::TooDeep
        );
        assert_eq!(
            parse_strict(br#"{"dup":1,"dup":2}"#, &ANY).unwrap_err(),
            Error::DuplicateKey
        );
        assert!(parse_strict(br#"{"a":{"b":1},"b":{"a":1}}"#, &ANY).is_ok());
    }

    #[test]
    fn decoded_strings_are_exactly_sized() {
        let doc = parse(r#"["abc","a\nb\u00e9\ud83d\ude00",""]"#.as_bytes(), &ANY).unwrap();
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
            let result = parse_strict(text.as_bytes(), &ANY);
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

    /// 评审 r3 P2-02：每一项预算正好够时通过，超一点报 `TooLarge` / `TooDeep`；超限前已经解出的字符串在释放前
    /// 被写成全零（观察那块内存本身）。
    #[test]
    fn every_budget_is_enforced_and_partial_results_are_scrubbed() {
        const SECRET: &str = "BUDGET-SENTINEL-0123456789";
        let text = format!(r#"{{"a":"{SECRET}","b":[12345,true,"xy"]}}"#);
        let fits = Limits {
            input: text.len(),
            depth: 3,
            string: SECRET.len(),
            number: 5,
            nodes: 6,
        };
        assert!(parse(text.as_bytes(), &fits).is_ok());
        for (name, over, expected) in [
            (
                "input",
                Limits {
                    input: text.len() - 1,
                    ..fits
                },
                Error::TooLarge,
            ),
            ("depth", Limits { depth: 2, ..fits }, Error::TooDeep),
            ("number", Limits { number: 4, ..fits }, Error::TooLarge),
            ("nodes", Limits { nodes: 5, ..fits }, Error::TooLarge),
            (
                "string",
                Limits {
                    string: SECRET.len() - 1,
                    ..fits
                },
                Error::TooLarge,
            ),
        ] {
            observe::start();
            assert_eq!(
                parse(text.as_bytes(), &over).unwrap_err(),
                expected,
                "{name}"
            );
            let seen = observe::finish();
            assert!(seen.iter().all(|b| b.iter().all(|&x| x == 0)), "{name}");
            // 秘密字符串在数字、深度、个数超限之前就解出来了：它必须在被抹的那一批里。
            if matches!(name, "depth" | "number" | "nodes") {
                assert!(seen.iter().any(|b| b.len() == SECRET.len()), "{name}");
            }
        }
        // 字符串预算对键同样生效。
        let key = r#"{"0123456789":1}"#;
        assert_eq!(
            parse(key.as_bytes(), &Limits { string: 9, ..ANY }).unwrap_err(),
            Error::TooLarge
        );
    }

    /// 与 serde_json 对照的差分属性测试（评审 r3 P2-01）。判定（合法 / 不合法）与解析出的值必须相同，且任何
    /// 输入都不 panic；出错时被抹的内存必须全零。预算放开（[`ANY`]），只比语法。
    mod differential {
        use super::*;
        use proptest::prelude::*;

        /// 对照：serde_json 的判定与值；我们的判定与值；我们出错时抹过的内存全零。
        fn same_as_serde(text: &[u8]) -> Result<(), TestCaseError> {
            let theirs = serde_json::from_slice::<Value>(text);
            observe::start();
            let ours = parse(text, &ANY);
            let ours_value = ours.as_ref().ok().map(|d| (**d).clone());
            let ok = ours.is_ok();
            drop(ours);
            let seen = observe::finish();
            prop_assert_eq!(
                ok,
                theirs.is_ok(),
                "verdicts differ on {:?}",
                String::from_utf8_lossy(text)
            );
            if let (Some(a), Ok(b)) = (ours_value, theirs) {
                prop_assert_eq!(a, b, "values differ on {:?}", String::from_utf8_lossy(text));
            }
            prop_assert!(seen.iter().all(|b| b.iter().all(|&x| x == 0)));
            Ok(())
        }

        fn leaf() -> impl Strategy<Value = Value> {
            prop_oneof![
                Just(Value::Null),
                any::<bool>().prop_map(Value::Bool),
                any::<i64>().prop_map(Value::from),
                any::<u64>().prop_map(Value::from),
                any::<f64>()
                    .prop_filter("finite", |f| f.is_finite())
                    .prop_map(Value::from),
                any::<String>().prop_map(Value::String),
                "[\\u{0}-\\u{1f}\"\\\\/a-z\\u{7f}-\\u{10ffff}]{0,12}".prop_map(Value::String),
            ]
        }

        fn document() -> impl Strategy<Value = Value> {
            leaf().prop_recursive(6, 64, 8, |inner| {
                prop_oneof![
                    prop::collection::vec(inner.clone(), 0..8).prop_map(Value::Array),
                    prop::collection::vec(("[a-c\\u{0}-\\u{3}é\"]{0,3}", inner), 0..8)
                        .prop_map(|pairs| Value::Object(pairs.into_iter().collect())),
                ]
            })
        }

        /// 同一个值的另一种写法：随机空白、把字符随机写成 `\uXXXX`（含代理对）、把 `/` 写成 `\/`。
        /// 同一个值的另一种写法：随机空白、把字符随机写成 `\uXXXX`（含代理对）、把 `/` 写成 `\/`。
        /// `noisy` 时在各处以低概率注入一处语法错误：不认的空白（换页、竖线制表、不换行空格、BOM）、尾随逗号、
        /// 多余或缺少的逗号与冒号、不带引号的键、不认的转义、孤立代理项、裸控制字符、`+` 号与多余的小数点、
        /// 写错的字面量。多数时候整份只有一两处错误，用来对照「哪些错误被拒绝」。
        fn rewrite(value: &Value, ws: &mut dyn Iterator<Item = u8>, out: &mut String, noisy: bool) {
            // 1/24 的概率注入一处错误；返回错误的种类（0..8）。
            let fault = |ws: &mut dyn Iterator<Item = u8>| -> Option<u8> {
                let b = ws.next().unwrap_or(1);
                (noisy && b.is_multiple_of(24)).then(|| ws.next().unwrap_or(0) % 8)
            };
            let space = |out: &mut String, ws: &mut dyn Iterator<Item = u8>, f: Option<u8>| {
                for _ in 0..ws.next().unwrap_or(0) % 3 {
                    out.push([' ', '\n', '\r', '\t'][usize::from(ws.next().unwrap_or(0) % 4)]);
                }
                if let Some(k) = f {
                    out.push(['\u{c}', '\u{b}', '\u{a0}', '\u{feff}'][usize::from(k % 4)]);
                }
            };
            let string =
                |s: &str, out: &mut String, ws: &mut dyn Iterator<Item = u8>, f: Option<u8>| {
                    out.push('"');
                    for c in s.chars() {
                        let pick = ws.next().unwrap_or(0) % 4;
                        match c {
                            '"' => out.push_str("\\\""),
                            '\\' => out.push_str("\\\\"),
                            '/' if pick == 0 => out.push_str("\\/"),
                            c if (c as u32) < 0x20 || pick == 1 => {
                                let mut units = [0u16; 2];
                                for u in c.encode_utf16(&mut units) {
                                    out.push_str(&format!("\\u{u:04X}"));
                                }
                            }
                            c => out.push(c),
                        }
                    }
                    if let Some(k) = f {
                        out.push_str(
                            [
                                "\\'", "\\x41", "\\U0041", "\u{1}", "\\ud800", "\\udc00x", "\\u12",
                                "\\",
                            ][usize::from(k)],
                        );
                    }
                    out.push('"');
                };
            let f = fault(ws);
            space(out, ws, f.filter(|k| *k < 2));
            match value {
                Value::Array(items) => {
                    out.push('[');
                    for (i, item) in items.iter().enumerate() {
                        if i > 0 {
                            match fault(ws) {
                                Some(0 | 1) => out.push_str(",,"),
                                Some(2 | 3) => {}
                                _ => out.push(','),
                            }
                        }
                        rewrite(item, ws, out, noisy);
                    }
                    if fault(ws).is_some() {
                        out.push(',');
                    }
                    space(out, ws, None);
                    out.push(']');
                }
                Value::Object(map) => {
                    out.push('{');
                    for (i, (k, v)) in map.iter().enumerate() {
                        if i > 0 {
                            match fault(ws) {
                                Some(0 | 1) => out.push_str(",,"),
                                Some(2 | 3) => {}
                                _ => out.push(','),
                            }
                        }
                        space(out, ws, None);
                        match fault(ws) {
                            Some(0 | 1) if k.chars().all(char::is_alphanumeric) => out.push_str(k),
                            other => string(k, out, ws, other.filter(|k| *k >= 2)),
                        }
                        space(out, ws, None);
                        match fault(ws) {
                            Some(0 | 1) => {}
                            Some(2 | 3) => out.push_str("::"),
                            _ => out.push(':'),
                        }
                        rewrite(v, ws, out, noisy);
                    }
                    if fault(ws).is_some() {
                        out.push(',');
                    }
                    space(out, ws, None);
                    out.push('}');
                }
                Value::String(s) => {
                    let f = fault(ws);
                    string(s, out, ws, f)
                }
                Value::Number(n) => match fault(ws) {
                    Some(0 | 1) => out.push_str(&format!("+{n}")),
                    Some(2 | 3) => out.push_str(&format!("{n}.")),
                    Some(4) => out.push_str(&format!("0{n}")),
                    _ => out.push_str(&n.to_string()),
                },
                Value::Bool(b) => match fault(ws) {
                    Some(_) => out.push_str(if *b { "True" } else { "fals" }),
                    None => out.push_str(&b.to_string()),
                },
                Value::Null => match fault(ws) {
                    Some(_) => out.push_str("nul"),
                    None => out.push_str("null"),
                },
            }
            space(out, ws, None);
        }

        /// 偏向 JSON 记号的随机片段（含不完整的转义、代理项、非法 UTF-8、BOM、控制字符）。
        fn fragment() -> impl Strategy<Value = Vec<u8>> {
            prop_oneof![
                prop::sample::select(vec![
                    "{", "}", "[", "]", ",", ":", "\"", "\\", "\\u", "\\ud83d", "\\ude00",
                    "\\u00e9", "\\n", "\\x", "0", "1", "9", "-", "+", ".", "e", "E", "00", "true",
                    "false", "null", "tru", "nul", " ", "\n", "\t", "\r", "a", "é", "中", "\u{1}",
                    "\u{feff}", "\"k\"", "\"k\":", "1e400", "NaN", "Infinity", "//", "/*", "01",
                    "-01", "\u{c}", "\u{a0}",
                ])
                .prop_map(|s| s.as_bytes().to_vec()),
                any::<u8>().prop_map(|b| vec![b]),
                Just(vec![0xc3]),
                Just(vec![0xed, 0xa0, 0x80]),
            ]
        }

        /// 对一份文本做一处随机编辑：删一个字节、插入一个片段、换一个字节、截断。
        fn mutate(text: &str, at: usize, op: u8, insert: &[u8]) -> Vec<u8> {
            let mut bytes = text.as_bytes().to_vec();
            let at = if bytes.is_empty() {
                0
            } else {
                at % (bytes.len() + 1)
            };
            match op % 4 {
                0 if at < bytes.len() => {
                    bytes.remove(at);
                }
                1 => {
                    bytes.splice(at..at, insert.iter().copied());
                }
                2 if at < bytes.len() => bytes[at] = insert.first().copied().unwrap_or(0),
                _ => bytes.truncate(at),
            }
            bytes
        }

        proptest! {
            #![proptest_config(ProptestConfig { cases: 1000, failure_persistence: None, ..ProptestConfig::default() })]

            #[test]
            fn generated_documents_in_any_spelling(value in document(), noise in prop::collection::vec(any::<u8>(), 0..256)) {
                same_as_serde(serde_json::to_string(&value).unwrap().as_bytes())?;
                same_as_serde(serde_json::to_string_pretty(&value).unwrap().as_bytes())?;
                let mut text = String::new();
                rewrite(&value, &mut noise.iter().copied().cycle(), &mut text, false);
                same_as_serde(text.as_bytes())?;
                // 生成的对象没有重复键：严格模式与宽松模式一致。
                prop_assert_eq!(parse_strict(text.as_bytes(), &ANY).is_ok(), parse(text.as_bytes(), &ANY).is_ok());
                let mut noisy = String::new();
                rewrite(&value, &mut noise.iter().copied().cycle(), &mut noisy, true);
                same_as_serde(noisy.as_bytes())?;
            }

            #[test]
            fn random_token_soup(parts in prop::collection::vec(fragment(), 0..24)) {
                same_as_serde(&parts.concat())?;
            }

            #[test]
            fn random_bytes(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
                same_as_serde(&bytes)?;
            }

            #[test]
            fn edits_and_truncations_of_valid_documents(
                value in document(),
                edits in prop::collection::vec((any::<usize>(), any::<u8>(), fragment()), 1..4),
            ) {
                let text = serde_json::to_string(&value).unwrap();
                let mut bytes = text.into_bytes();
                for (at, op, insert) in edits {
                    bytes = mutate(&String::from_utf8_lossy(&bytes), at, op, &insert);
                }
                same_as_serde(&bytes)?;
                // 每一个截断位置（覆盖所有转义被截断的地方）。
                let text = serde_json::to_string(&value).unwrap();
                for cut in 0..text.len().min(200) {
                    same_as_serde(&text.as_bytes()[..cut])?;
                }
            }

            #[test]
            fn long_and_odd_numbers(
                sign in prop::bool::ANY,
                int in prop_oneof![4 => "(0|[1-9][0-9]{0,400})", 1 => "0[0-9]{1,3}", 1 => "[0-9]{0,1}"],
                frac in prop::option::of("[0-9]{1,60}"),
                exp in prop::option::of(("[eE]", "[+-]?", "[0-9]{1,5}")),
                junk in prop::option::of("[0-9.eE+-]{1,3}"),
            ) {
                let mut text = String::new();
                if sign { text.push('-'); }
                text.push_str(&int);
                if let Some(f) = frac { text.push('.'); text.push_str(&f); }
                if let Some((e, s, d)) = exp { text.push_str(&e); text.push_str(&s); text.push_str(&d); }
                same_as_serde(text.as_bytes())?;
                if let Some(j) = junk { text.push_str(&j); same_as_serde(text.as_bytes())?; }
            }

            #[test]
            fn mixed_container_depth(shape in prop::collection::vec(prop::bool::ANY, 120..136)) {
                let mut text = String::new();
                for &object in &shape { text.push_str(if object { r#"{"k":"# } else { "[" }); }
                text.push('1');
                for &object in shape.iter().rev() { text.push(if object { '}' } else { ']' }); }
                same_as_serde(text.as_bytes())?;
            }

            /// 严格模式：键解码后重复（含写法不同、转义后相同的键）才报错，与生成时已知的键集合对照。
            #[test]
            fn strict_mode_refuses_exactly_the_duplicate_keys(
                keys in prop::collection::vec(prop::sample::select(vec!["a", "b", "\u{e9}", "\u{1}"]), 0..6),
                escape in prop::collection::vec(prop::bool::ANY, 6),
            ) {
                let mut text = String::from("{");
                for (i, k) in keys.iter().enumerate() {
                    if i > 0 { text.push(','); }
                    if escape[i] {
                        text.push('"');
                        for c in k.chars() { text.push_str(&format!("\\u{:04x}", c as u32)); }
                        text.push('"');
                    } else {
                        text.push_str(&serde_json::to_string(k).unwrap());
                    }
                    text.push_str(&format!(":\"v{i}\""));
                }
                text.push('}');
                let unique = keys.iter().collect::<std::collections::BTreeSet<_>>().len() == keys.len();
                observe::start();
                let strict = parse_strict(text.as_bytes(), &ANY);
                prop_assert_eq!(strict.is_ok(), unique, "{}", text);
                drop(strict);
                let seen = observe::finish();
                prop_assert!(seen.iter().all(|b| b.iter().all(|&x| x == 0)));
                same_as_serde(text.as_bytes())?;
            }
        }
    }
}
