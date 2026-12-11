//! 规范化 JSON（RFC 8785，JCS；`docs/multi-device-sync.md` §2.6）。参与摘要的 JSON 一律走这里。
//!
//! - 对象键按 UTF-16 码元排序（不是按字节或码点：`😀` 的 `D83D` 排在 `דּ` 的 `FB33` 前面）；
//! - 字符串只转义 `"`、`\` 与 U+0000～U+001F（`\b \t \n \f \r` 用短写，其余 `\u00xx` 小写），其余原样输出，
//!   包括 U+007F 与 U+2028；
//! - 数按 ECMAScript `Number.prototype.toString`：`1.0 → 1`、`-0 → 0`、`1e21 → 1e+21`、`1e-7 → 1e-7`。
//!   `serde_json` 自己的 f64 输出不合要求（`1.0` 会写成 `1.0`），所以这里自己写。
//!
//! 整数：JCS 的数就是 IEEE-754 双精度。`serde_json` 解析出的 i64 / u64 按最近舍入换成 f64 再输出，与 JS 读到
//! 这段文本时得到的数相同（绝对值超过 2^53 的整数因此可能变成相邻的可表示值）。这样 JS 写出的
//! `12345678901234567000` 这类大数读回后规范化，仍得到原文。

use serde_json::{Map, Number, Value};

use crate::Result;
use crate::error::{SyncError, SyncErrorCode as C};

/// `value` 的 JCS 文本（UTF-8 字节）。
pub fn to_vec(value: &Value) -> Result<Vec<u8>> {
    Ok(to_string(value)?.into_bytes())
}

/// `value` 的 JCS 文本。
pub fn to_string(value: &Value) -> Result<String> {
    let mut out = String::new();
    write_value(&mut out, value)?;
    Ok(out)
}

fn write_value(out: &mut String, value: &Value) -> Result<()> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number(n)?),
        Value::String(s) => write_string(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(out, item)?;
            }
            out.push(']');
        }
        Value::Object(map) => write_object(out, map)?,
    }
    Ok(())
}

fn write_object(out: &mut String, map: &Map<String, Value>) -> Result<()> {
    let mut entries: Vec<(&String, &Value)> = map.iter().collect();
    entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    out.push('{');
    for (i, (k, v)) in entries.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_string(out, k);
        out.push(':');
        write_value(out, v)?;
    }
    out.push('}');
    Ok(())
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if u32::from(c) < 0x20 => {
                out.push('\\');
                out.push_str(&format!("u{:04x}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn number(n: &Number) -> Result<String> {
    // `as f64` 是最近舍入（平局取偶），与 JS 解析十进制整数的结果相同。
    let x = if let Some(i) = n.as_i64() {
        i as f64
    } else if let Some(u) = n.as_u64() {
        u as f64
    } else {
        n.as_f64().unwrap_or(f64::NAN)
    };
    format_f64(x)
}

/// ECMAScript `Number.prototype.toString(x)`（ECMA-262 Number::toString，基数 10）。NaN 与 ±∞ 报错。
pub fn format_f64(x: f64) -> Result<String> {
    if !x.is_finite() {
        return Err(SyncError::with(
            C::SchemaInvalid,
            "NaN 或无穷大不能写进 JSON",
        ));
    }
    if x == 0.0 {
        return Ok("0".to_owned());
    }
    if x < 0.0 {
        return Ok(format!("-{}", format_f64(-x)?));
    }
    // Rust 的 `{:e}` 给出位数最少、能精确读回的十进制：`d.ddde±E`，位数 k 与 ES 的相同。但同样是 k 位、
    // 都能读回的候选可能不止一个，ES 要取离 x 最近的（`0x43143ff3c1cb0959`：Rust 的最短写法是
    // 1424953923781206.3，ES 是 .2）。按 k 位精确舍入（就是离 x 最近的 k 位十进制）再写一遍，能读回就用它。
    let shortest = format!("{x:e}");
    let k = shortest
        .split_once('e')
        .map_or(1, |(m, _)| m.chars().filter(char::is_ascii_digit).count());
    let nearest = format!("{x:.*e}", k.saturating_sub(1));
    let sci = if nearest.parse::<f64>().ok() == Some(x) {
        nearest
    } else {
        shortest
    };
    let (mantissa, exp) = sci
        .split_once('e')
        .ok_or_else(|| SyncError::with(C::SchemaInvalid, "数"))?;
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let exp: i32 = exp
        .parse()
        .map_err(|_| SyncError::with(C::SchemaInvalid, "数"))?;
    let k = digits.len() as i32;
    // x = 0.d1d2…dk × 10^n
    let n = exp + 1;
    Ok(if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let sign = if e < 0 { '-' } else { '+' };
        if k == 1 {
            format!("{digits}e{sign}{}", e.abs())
        } else {
            format!("{}.{}e{sign}{}", &digits[..1], &digits[1..], e.abs())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn f(x: f64) -> String {
        format_f64(x).unwrap()
    }

    #[test]
    fn numbers_follow_ecmascript() {
        assert_eq!(f(1.0), "1");
        assert_eq!(f(0.1), "0.1");
        assert_eq!(f(-0.0), "0");
        assert_eq!(f(1e21), "1e+21");
        assert_eq!(f(1e-7), "1e-7");
        assert_eq!(f(123_456_789_012_345_680_000.0), "123456789012345680000");
        assert_eq!(f(1e20), "100000000000000000000");
        assert_eq!(f(0.000_001), "0.000001");
        assert_eq!(f(-1.5e-9), "-1.5e-9");
        assert!(format_f64(f64::NAN).is_err());
        assert!(format_f64(f64::INFINITY).is_err());
        assert!(format_f64(f64::NEG_INFINITY).is_err());
    }

    #[test]
    fn integers_become_the_nearest_double_like_js() {
        assert_eq!(
            to_string(&json!(9_007_199_254_740_992_u64)).unwrap(),
            "9007199254740992"
        );
        assert_eq!(to_string(&json!(-42)).unwrap(), "-42");
        // 2^53 + 1 在 JS 里就是 2^53。
        assert_eq!(
            to_string(&json!(9_007_199_254_740_993_u64)).unwrap(),
            "9007199254740992"
        );
        assert_eq!(to_string(&json!(u64::MAX)).unwrap(), "18446744073709552000");
        assert_eq!(to_string(&json!(i64::MIN)).unwrap(), "-9223372036854776000");
    }

    #[test]
    fn strings_escape_only_what_jcs_requires() {
        let s = "\u{2028}\u{7f}汉😀\"\\\u{8}\u{c}\n\r\t\u{1f}";
        let got = to_string(&Value::from(s)).unwrap();
        let bs = '\\';
        let want =
            format!("\"\u{2028}\u{7f}汉😀{bs}\"{bs}{bs}{bs}b{bs}f{bs}n{bs}r{bs}t{bs}u001f\"");
        assert_eq!(got, want);
    }

    #[test]
    fn lone_surrogates_never_reach_jcs() {
        // Rust 的字符串装不下孤立代理码元：JSON 输入层就拒绝，规范化不会见到它们。
        for text in ["\"BSud800\"", "\"BSudc00\"", "{\"BSud83d\":1}"] {
            let text = text.replace("BS", "\\");
            assert!(serde_json::from_str::<Value>(&text).is_err(), "{text}");
        }
        let pair = "\"BSud83dBSude00\"".replace("BS", "\\");
        let v: Value = serde_json::from_str(&pair).unwrap();
        assert_eq!(to_string(&v).unwrap(), "\"😀\"");
    }

    #[test]
    fn keys_sort_by_utf16_code_units() {
        // U+FB33（一个码元）排在 U+1F600（代理对 D83D DE00）后面：按 UTF-16 码元比较，不按码点。
        let dalet = char::from_u32(0xFB33).unwrap().to_string();
        let mut m = Map::new();
        m.insert(dalet.clone(), json!(3));
        m.insert("😀".into(), json!(5));
        m.insert("b".into(), json!([1.0, {"z": null, "a": true}]));
        m.insert("a".into(), json!({}));
        assert_eq!(
            to_string(&Value::Object(m)).unwrap(),
            format!("{{\"a\":{{}},\"b\":[1,{{\"a\":true,\"z\":null}}],\"😀\":5,\"{dalet}\":3}}")
        );
    }
}
