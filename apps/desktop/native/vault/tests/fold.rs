//! 折行的值（ATM-T-1323，评审 1317 r1 R1-2）：整条值中间插了换行也遮，对不上整条的一个字节也不改。

use atm_vault::fold::{FoldMasker, HOLD_MIN};
use proptest::prelude::*;

/// 按 `chunks` 给的长度一段段喂进去，返回全部输出。
fn mask(values: &[&[u8]], input: &[u8], chunks: &[usize]) -> Vec<u8> {
    let mut masker = FoldMasker::new(FoldMasker::patterns(values).unwrap());
    let mut out = Vec::new();
    let mut rest = input;
    for n in chunks {
        let (now, later) = rest.split_at((*n).min(rest.len()));
        masker.feed(now, &mut |b| out.extend_from_slice(b));
        rest = later;
    }
    masker.feed(rest, &mut |b| out.extend_from_slice(b));
    masker.finish(&mut |b| out.extend_from_slice(b));
    out
}

fn once(value: &str, input: &str) -> String {
    String::from_utf8(mask(&[value.as_bytes()], input.as_bytes(), &[])).unwrap()
}

/// 可复现、各段都不同的一串字符。
fn token(len: usize) -> String {
    let mut x = 88_172_645_463_325_252u64;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            char::from(
                b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789"[(x % 57) as usize],
            )
        })
        .collect()
}

fn fold(value: &str, width: usize, glue: &str) -> String {
    let lines: Vec<&str> = (0..value.len())
        .step_by(width)
        .map(|i| &value[i..(i + width).min(value.len())])
        .collect();
    lines.join(glue)
}

#[test]
fn every_line_of_a_folded_value_is_replaced_and_the_layout_stays() {
    let value = token(60);
    let folded = fold(&value, 25, "\r\n    ");
    assert_eq!(
        once(&value, &format!("error: {folded} (end)\r\n")),
        "error: [REDACTED]\r\n    [REDACTED]\r\n    [REDACTED] (end)\r\n"
    );
}

/// 超过一千字节的令牌、和切成两段都很短的短令牌。
#[test]
fn long_and_short_values_are_covered_alike() {
    for (len, width) in [(4096, 120), (60_000, 80), (26, 13), (24, 23), (12, 6)] {
        let value = token(len);
        let out = once(&value, &fold(&value, width, "\n"));
        assert_eq!(
            out.replace("[REDACTED]", "").trim(),
            "",
            "{len} bytes at {width}"
        );
    }
}

/// 对不上整条的都不改：相同开头的网址、JSON、值的一大段、没折行的整条（那是 `ByteMasker` 的事）。
#[test]
fn anything_but_the_whole_value_passes_through() {
    let url = "https://example.org/private/token-1234567890abcdef";
    let json = "{\"type\": \"service_account\", \"project_id\": \"demo\", \"key\": \"s3cr3t\"}";
    for (value, input) in [
        (
            url,
            "see https://example.org/\nand https://example.org/private/\n  docs\n",
        ),
        (
            json,
            "{\"type\": \"service_account\", \"project_id\": \"other\"}\n",
        ),
        (
            url,
            "https://example.org/private/token-1234567890abcde\nX\n",
        ),
        (
            url,
            "whole: https://example.org/private/token-1234567890abcdef.\n",
        ),
    ] {
        assert_eq!(once(value, input), input);
    }
}

/// 逐行刷新的命令：每行单独读到。对上得够多的行扣住等下一行；太少的先放出，后面接上的照样遮。
#[test]
fn values_arriving_line_by_line_are_still_caught() {
    let value = token(40);
    for first in 1..39 {
        let input = format!("> {}\n  {}\nnext\n", &value[..first], &value[first..]);
        let out = mask(&[value.as_bytes()], input.as_bytes(), &[2 + first + 1]);
        let shown = if first < HOLD_MIN {
            &value[..first]
        } else {
            "[REDACTED]"
        };
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("> {shown}\n  [REDACTED]\nnext\n"),
            "{first}"
        );
    }
}

/// 不含值的最后一行马上放出，不等下一段。
#[test]
fn an_ordinary_last_line_is_not_held_back() {
    let value = token(40);
    let mut masker = FoldMasker::new(FoldMasker::patterns(&[value.as_bytes()]).unwrap());
    let mut out = Vec::new();
    let line = format!("ready {}\n", &value[..HOLD_MIN - 1]);
    masker.feed(line.as_bytes(), &mut |b| out.extend_from_slice(b));
    assert_eq!(String::from_utf8(out).unwrap(), line);
}

proptest! {
    /// 任意宽度、任意缩进、任意分段：值的任何 [`HOLD_MIN`] 个连续字节都不露出来，换行前后的其他输出一字不差。
    #[test]
    fn a_folded_value_never_survives(
        len in 12usize..200, width in 1usize..90, indent in 0usize..6, crlf: bool,
        chunks in proptest::collection::vec(1usize..40, 0..30),
    ) {
        prop_assume!(width < len);
        let value = token(len);
        let glue = format!("{}{}", if crlf { "\r\n" } else { "\n" }, " ".repeat(indent));
        let input = format!("head\n{}\ntail\n", fold(&value, width, &glue));
        let out = String::from_utf8(mask(&[value.as_bytes()], input.as_bytes(), &chunks)).unwrap();
        prop_assert!(out.starts_with("head\n"));
        prop_assert!(out.ends_with("\ntail\n"));
        let joined: String = out.replace("[REDACTED]", "|").split_whitespace().collect();
        for i in 0..=len - HOLD_MIN {
            prop_assert!(!joined.contains(&value[i..i + HOLD_MIN]), "{out}");
        }
    }

    /// 不含整条值的输出逐字节不变，不论怎么分段。
    #[test]
    fn other_output_is_untouched(
        input in proptest::collection::vec(prop_oneof![
            Just("\n".to_owned()), Just("\r\n  ".to_owned()), Just(" ".to_owned()), Just("\t".to_owned()),
            "[A-Za-z0-9 ]{0,12}", (0usize..30, 1usize..30).prop_map(|(from, n)| token(40)[from..(from + n).min(39)].to_owned()),
        ], 0..40),
        chunks in proptest::collection::vec(1usize..50, 0..30),
    ) {
        let value = token(40);
        let input = input.concat();
        let joined: String = input.split_whitespace().collect();
        prop_assume!(!joined.contains(&value));
        let out = mask(&[value.as_bytes()], input.as_bytes(), &chunks);
        prop_assert_eq!(String::from_utf8(out).unwrap(), input);
    }
}
