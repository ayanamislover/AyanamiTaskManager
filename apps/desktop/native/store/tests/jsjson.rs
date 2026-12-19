//! `JSON.parse` / `Number::toString` 与 RFC 8785 输出：清单、权威记录与写入指纹都靠它逐字节稳定。

use atm_store::jsjson::{self, Value};

/// JS 的 `Number::toString`：node 生成的数（特殊值、10 的幂、2^53 附近、随机位模式），格式化逐字节一致；
/// 解析 node 的文本得到同一个位模式（-0 输出为 0）。
#[test]
fn numbers_format_and_parse_like_v8() {
    let d: serde_json::Value = serde_json::from_str(include_str!("data/numbers.json")).unwrap();
    let numbers = d["numbers"].as_array().unwrap();
    assert!(numbers.len() >= 4000);
    for pair in numbers {
        let bits = u64::from_str_radix(pair[0].as_str().unwrap(), 16).unwrap();
        let expected = pair[1].as_str().unwrap();
        let x = f64::from_bits(bits);
        assert_eq!(jsjson::number_to_string(x), expected, "{bits:016x}");
        let Ok(Some(Value::Number(y))) = jsjson::parse_value(expected) else {
            panic!("{expected} does not parse as a number");
        };
        assert_eq!(y.to_bits(), if x == 0.0 { 0 } else { bits }, "{expected}");
    }
}

/// 值树与 JCS。键按 UTF-16 码元排序（不是按 UTF-8 字节），数字按 JS 输出，重复键后者覆盖，
/// 落单的代理项与过深的嵌套显式拒绝。
#[test]
fn jcs_sorts_by_utf16_and_prints_numbers_like_js() {
    let v = jsjson::parse_value(
        r#"{"b":1,"a":[1e21,0.1,-0,1.50],"😀":true,"ｚ":null,"a":{"y":"\u0007","x":"é"}}"#,
    )
    .unwrap()
    .unwrap();
    // U+FF5A（ｚ）的 UTF-16 码元 0xFF5A 大于 😀 的高代理 0xD83D；按 UTF-8 字节排则相反。
    assert_eq!(
        jsjson::jcs(&v),
        "{\"a\":{\"x\":\"é\",\"y\":\"\\u0007\"},\"b\":1,\"😀\":true,\"ｚ\":null}"
    );
    let n = jsjson::parse_value("[1e21,0.1,-0,1.50,100,1e-7]")
        .unwrap()
        .unwrap();
    assert_eq!(jsjson::jcs(&n), "[1e+21,0.1,0,1.5,100,1e-7]");
    assert_eq!(
        jsjson::parse_value(r#"["\ud800"]"#),
        Err(jsjson::ValueError::LoneSurrogate)
    );
    assert_eq!(
        jsjson::parse_value(&"[".repeat(jsjson::MAX_DEPTH + 1)),
        Err(jsjson::ValueError::TooDeep)
    );
    assert_eq!(jsjson::parse_value("\u{feff}{}"), Ok(None));
}
