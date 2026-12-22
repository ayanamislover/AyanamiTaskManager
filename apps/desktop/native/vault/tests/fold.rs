//! 命令输出的遮罩（ATM-T-1323；评审 1317 r1 R1-2、r2 R2-1、R2-2、R2-4）：整条值原样出现、或者中间插了换行都遮，
//! 对不上整条的一个字节也不改；怎么分段到达都一样。

use atm_vault::fold::{FoldMasker, HOLD_MIN, Values};
use proptest::prelude::*;

/// 按 `chunks` 给的长度一段段喂进去，返回全部输出。
fn mask(values: &[&str], input: &str, chunks: &[usize]) -> String {
    let values: Vec<&[u8]> = values.iter().map(|v| v.as_bytes()).collect();
    let mut masker = FoldMasker::new(Values::new(&values).unwrap());
    let mut out = Vec::new();
    let mut rest = input.as_bytes();
    for n in chunks {
        let (now, later) = rest.split_at((*n).min(rest.len()));
        masker.feed(now, &mut |b| out.extend_from_slice(b));
        rest = later;
    }
    masker.feed(rest, &mut |b| out.extend_from_slice(b));
    masker.finish(&mut |b| out.extend_from_slice(b));
    String::from_utf8(out).unwrap()
}

/// 每一行单独读到。
fn by_line(values: &[&str], input: &str) -> String {
    let lines: Vec<usize> = input.split_inclusive('\n').map(str::len).collect();
    mask(values, input, &lines)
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
        mask(&[&value], &format!("error: {folded} (end)\r\n"), &[]),
        "error: [REDACTED]\r\n    [REDACTED]\r\n    [REDACTED] (end)\r\n"
    );
}

/// 超过一千字节的令牌、和切成两段都很短的短令牌。
#[test]
fn long_and_short_values_are_covered_alike() {
    for (len, width) in [(4096, 120), (60_000, 80), (26, 13), (24, 23), (12, 6)] {
        let value = token(len);
        let out = mask(&[&value], &fold(&value, width, "\n"), &[]);
        assert_eq!(
            out.replace("[REDACTED]", "").trim(),
            "",
            "{len} bytes at {width}"
        );
    }
}

/// R2-1：值自己带空格或制表符，折行正好落在那里——空格还在换行前、跑到换行后、或者没了。
#[test]
fn values_with_their_own_blanks_are_found_when_folded_there() {
    let value = "Server=db.local;\tPassword=correct horse battery";
    for folded in [
        "Server=db.local;\tPassword=correct \r\n    horse battery",
        "Server=db.local;\tPassword=correct\r\n     horse battery",
        "Server=db.local;\tPassword=correct\r\nhorse battery",
        "Server=db.local;\r\n\tPassword=correct horse battery",
    ] {
        let input = format!("> {folded}\r\ndone\r\n");
        for out in [mask(&[value], &input, &[]), by_line(&[value], &input)] {
            let shown: String = out.replace("[REDACTED]", "").split_whitespace().collect();
            assert_eq!(shown, ">done", "{folded:?} -> {out:?}");
        }
    }
}

/// R2-2：值的开头和结尾相同，连着打印两行：每一行都是整条，照原样遮，不因为扣着尾巴而拆散。
#[test]
fn a_value_that_repeats_itself_is_masked_on_every_line() {
    let value = "ABCDEFGHABCDEFGH";
    let input = format!("{value}\r\n{value}\r\nnext\r\n");
    for out in [mask(&[value], &input, &[]), by_line(&[value], &input)] {
        assert!(!out.contains("ABCD"), "{out:?}");
        assert!(out.ends_with("\r\nnext\r\n"), "{out:?}");
        assert_eq!(out.matches("\r\n").count(), 3, "{out:?}");
    }
}

/// 对不上整条的都不改：相同开头的网址、JSON、值的一大段。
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
        // 同一行里只是空白不同，不算折行。
        ("correct horse battery", "correct  horse  battery\n"),
    ] {
        assert_eq!(mask(&[value], input, &[]), input);
        assert_eq!(by_line(&[value], input), input);
    }
    assert_eq!(
        mask(&[url], &format!("whole: {url}.\n"), &[]),
        "whole: [REDACTED].\n"
    );
}

/// 逐行刷新的命令：对上得够多的行扣住等下一行；太少的先放出，后面接上的照样遮。
#[test]
fn values_arriving_line_by_line_are_still_caught() {
    let value = token(40);
    for first in 1..39 {
        let input = format!("> {}\n  {}\nnext\n", &value[..first], &value[first..]);
        let shown = if first < HOLD_MIN {
            &value[..first]
        } else {
            "[REDACTED]"
        };
        assert_eq!(
            by_line(&[&value], &input),
            format!("> {shown}\n  [REDACTED]\nnext\n"),
            "{first}"
        );
    }
}

/// 先放出的几个字节里不能有另一条值。
#[test]
fn a_released_line_never_carries_another_value() {
    let long = token(40);
    let short = &long[1..7];
    let out = by_line(&[&long, short], &format!("{}\nrest\n", &long[..7]));
    assert!(!out.contains(short), "{out:?}");
}

/// 不含值的最后一行马上放出；扣着一段之后不管来多少空行，也不会一直攒着。
#[test]
fn output_is_not_held_back_forever() {
    let value = token(40);
    let mut masker = FoldMasker::new(Values::new(&[value.as_bytes()]).unwrap());
    let mut out = Vec::new();
    let mut fed = format!("ready {}\n", &value[..HOLD_MIN - 1]).into_bytes();
    masker.feed(&fed, &mut |b| out.extend_from_slice(b));
    assert_eq!(out, fed);
    for piece in [&value.as_bytes()[..20], &[b'\n'; 4096]] {
        masker.feed(piece, &mut |b| out.extend_from_slice(b));
        fed.extend_from_slice(piece);
    }
    assert_eq!(out, fed);
}

proptest! {
    /// 任意宽度、任意缩进、任意分段，值里可以有空格，折行处的空格可以留着也可以没了：值的任何 [`HOLD_MIN`] 个
    /// 连续字节都不露出来，前后的其他输出一字不差。
    #[test]
    fn a_folded_value_never_survives(
        len in 12usize..200, width in 1usize..90, indent in 0usize..6, crlf: bool, eat: bool,
        blanks in proptest::collection::vec(1usize..199, 0..6),
        chunks in proptest::collection::vec(1usize..40, 0..30),
    ) {
        let mut value = token(len).into_bytes();
        for i in blanks {
            // 两头不放空格，去掉空格后仍够长。
            if i + 1 < len && len > 24 { value[i] = b' '; }
        }
        let value = String::from_utf8(value).unwrap();
        let width = 1 + width % (len - 1);
        let glue = format!("{}{}", if crlf { "\r\n" } else { "\n" }, " ".repeat(indent));
        let mut folded = fold(&value, width, &glue);
        if eat { folded = folded.replace(&format!(" {glue}"), &glue); }
        let input = format!("head\n{folded}\ntail\n");
        let out = mask(&[&value], &input, &chunks);
        prop_assert!(out.starts_with("head\n"));
        prop_assert!(out.ends_with("\ntail\n"), "{out:?}");
        let shown: String = out.replace("[REDACTED]", "|").split_whitespace().collect();
        let bare: String = value.split_whitespace().collect();
        for i in 0..=bare.len() - HOLD_MIN {
            prop_assert!(!shown.contains(&bare[i..i + HOLD_MIN]), "{out}");
        }
    }

    /// 不含整条值的输出逐字节不变，不论怎么分段。
    #[test]
    fn other_output_is_untouched(
        input in proptest::collection::vec(prop_oneof![
            Just("\n".to_owned()), Just("\r\n  ".to_owned()), Just(" ".to_owned()), Just("\t".to_owned()),
            "[A-Za-z0-9 ]{0,12}",
            (0usize..30, 1usize..30).prop_map(|(from, n)| token(40)[from..(from + n).min(39)].to_owned()),
        ], 0..40),
        chunks in proptest::collection::vec(1usize..50, 0..30),
    ) {
        let value = token(40);
        let input = input.concat();
        let joined: String = input.split_whitespace().collect();
        prop_assume!(!joined.contains(&value));
        prop_assert_eq!(mask(&[&value], &input, &chunks), input);
    }

    /// 小字母表压重叠：几条互为前后缀的值混在普通字节里（没有换行），结果与「凡是落在某条命中里的字节都遮掉」
    /// 逐字节相同，不论怎么分段。连着的几段遮罩当成一段比。
    #[test]
    fn covers_exactly_the_bytes_inside_a_whole_value(
        values in proptest::collection::vec("[ab]{6,9}", 1..4),
        input in "[abc]{0,80}",
        chunks in proptest::collection::vec(1usize..12, 0..40),
    ) {
        let mut inside = vec![false; input.len()];
        for v in &values {
            for i in 0..input.len().saturating_sub(v.len() - 1) {
                if input[i..].starts_with(v.as_str()) { inside[i..i + v.len()].fill(true); }
            }
        }
        let mut expected = String::new();
        for (i, c) in input.chars().enumerate() {
            if !inside[i] { expected.push(c); }
            else if i == 0 || !inside[i - 1] { expected.push('#'); }
        }
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let mut got = mask(&values, &input, &chunks).replace("[REDACTED]", "#");
        while got.contains("##") { got = got.replace("##", "#"); }
        prop_assert_eq!(got, expected);
    }
}
