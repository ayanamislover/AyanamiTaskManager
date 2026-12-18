//! `serde_json` 的 `float_roundtrip`（本 crate 的 Cargo.toml 打开）的兼容性证据。
//!
//! 打开后，解析小数是**正确舍入**：读到的就是离十进制文本最近的双精度数（与 `str::parse::<f64>` 相同）。
//! 关掉时的快速解析在部分输入上读到的不是正确舍入值——**包括 serde_json 自己写出的最短写法**（锁定版本
//! serde_json 1.0.151 的回归用例 `tests/test.rs` 的 `test_roundtrip_f64`：`97.45365320034685` 旧解析读成
//! `97.45365320034684`，见下面的 [`old_parser_regressions_now_read_back_exactly`]）。
//!
//! 兼容性结论：打开后恢复正确舍入；包括最短格式在内，部分文本的解析结果可能与旧解析器不同。正确舍入能恢复
//! 序列化时的原数值，但**不保证**与旧版读取、重写或摘要的结果一致：旧版读错过、又重写或参与过摘要的数，
//! 打开后会得到不同的值或文本。这里不承诺「只有某类文本受影响」，也不给统一的误差上界。
//!
//! 下面的用例证明的是打开特性之后的性质（不是新旧解析器行为相同）：
//!
//! 1. 回执重放（`service/src/write.rs` 读 `receipt_json` 再原样返回）、手机协议读后写回：serde_json 写出的
//!    数，读回位模式相同，再写出逐字节相同；
//! 2. 按 JS `Number#toString` 写法写出的数：文本由本项目的 `jcs::format_f64` 生成（它与 Node 的一致性另由
//!    `tests/vectors/desk/jcs.json` 的 Node 随机向量核对），读回位模式相同，JCS 重算得到原文；
//! 3. 仓库里已提交的 JSON 夹具：每个数字记号的解析结果等于正确舍入的结果，整份「读 → 写 → 读 → 写」稳定；
//!    另核对 Node 独立写出的 4000 个随机数逐个读回原值；
//! 4. serde_json 自带的旧解析器回归样本：记下旧解析结果，确认现在读回原值。

use atm_sync_protocol::jcs;
use serde_json::Value;

/// 固定种子的 xorshift64*，不加依赖。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn finite(&mut self) -> f64 {
        loop {
            let x = f64::from_bits(self.next());
            if x.is_finite() {
                return x;
            }
        }
    }

    /// 偏向「短十进制」的数：最容易出现两个同样短的候选。
    fn decimal(&mut self) -> f64 {
        let digits = 1 + self.next() % 17;
        let mantissa = self.next() % 10u64.pow(digits.min(15) as u32);
        let exp = (self.next() % 80) as i32 - 40;
        format!("{mantissa}e{exp}").parse().unwrap()
    }
}

#[test]
fn serde_written_numbers_read_back_bit_exact_and_rewrite_byte_identical() {
    let mut rng = Rng(0x5eed_0001);
    for i in 0..100_000 {
        let x = if i % 2 == 0 {
            rng.finite()
        } else {
            rng.decimal()
        };
        let text = serde_json::to_string(&x).unwrap();
        let back: f64 = serde_json::from_str(&text).unwrap();
        assert_eq!(back.to_bits(), x.to_bits(), "{text}");
        assert_eq!(
            text.parse::<f64>().unwrap().to_bits(),
            x.to_bits(),
            "{text}"
        );
        // 回执重放：存的文本 → Value → 再写出。
        let receipt = format!("{{\"progress\":{text},\"n\":[{text}]}}");
        let replayed =
            serde_json::to_string(&serde_json::from_str::<Value>(&receipt).unwrap()).unwrap();
        assert_eq!(replayed, receipt);
    }
}

#[test]
fn js_written_numbers_read_back_bit_exact_and_digest_text_is_stable() {
    let mut rng = Rng(0x5eed_0002);
    for i in 0..100_000 {
        let x = if i % 2 == 0 {
            rng.finite()
        } else {
            rng.decimal()
        };
        let text = jcs::format_f64(x).unwrap();
        let back: f64 = serde_json::from_str(&text).unwrap();
        assert_eq!(back.to_bits(), x.to_bits(), "{text}");
        let v: Value = serde_json::from_str(&format!("[{text}]")).unwrap();
        assert_eq!(jcs::to_string(&v).unwrap(), format!("[{text}]"));
    }
}

/// serde_json 1.0.151 `tests/test.rs` `test_roundtrip_f64` 里的样本：(serde_json 写出的最短文本, 旧解析器读到的值)。
/// 旧值取自该用例的注释，本构建里没有旧解析器可跑；这里断言新解析读回原值、且与旧值不同（说明这些最短文本
/// 打开特性前后读到的数确实不一样，兼容性结论见模块说明）。
const OLD_PARSER_REGRESSIONS: [(f64, &str); 5] = [
    (51.248_178_375_505_404, "51.24817837550541"),
    (-93.311_370_376_880_33, "-93.31137037688032"),
    (-36.573_994_842_753_436, "-36.57399484275344"),
    (52.314_008_204_106_244, "52.31400820410624"),
    (97.453_653_200_346_85, "97.45365320034684"),
];

#[test]
fn old_parser_regressions_now_read_back_exactly() {
    for (x, old) in OLD_PARSER_REGRESSIONS {
        let text = serde_json::to_string(&x).unwrap();
        let back: f64 = serde_json::from_str(&text).unwrap();
        assert_eq!(back.to_bits(), x.to_bits(), "{text}");
        let old: f64 = old.parse().unwrap();
        assert_ne!(old.to_bits(), x.to_bits(), "{text}");
    }
}

/// JSON 文本里字符串以外的数字记号。
fn number_tokens(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let (mut out, mut i, mut in_str) = (Vec::new(), 0, false);
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            match b {
                b'\\' => i += 1,
                b'"' => in_str = false,
                _ => {}
            }
            i += 1;
        } else if b == b'"' {
            in_str = true;
            i += 1;
        } else if b == b'-' || b.is_ascii_digit() {
            let start = i;
            while i < bytes.len()
                && matches!(bytes[i], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
            {
                i += 1;
            }
            out.push(&text[start..i]);
        } else {
            i += 1;
        }
    }
    out
}

#[test]
fn committed_fixtures_parse_to_correctly_rounded_values() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
    let files = [
        "sync-protocol/tests/data/sync-vectors.json",
        "sync-protocol/tests/data/rust-sealed.json",
        "sync-protocol/tests/vectors/desk/jcs.json",
        "sync/tests/data/secret-vectors.json",
        "service/tests/data/fp-vectors.json",
        "service/tests/data/agenttask-vectors.json",
        "service/tests/data/knowledge-v1-vectors.json",
        "ui-bridge/tests/data/ui-error-vectors.json",
        "ui-bridge/tests/data/ui-timeline-vectors.json",
    ];
    let mut tokens = 0;
    for f in files {
        let text =
            std::fs::read_to_string(format!("{root}/{f}")).unwrap_or_else(|e| panic!("{f}: {e}"));
        for tok in number_tokens(&text) {
            let Ok(want) = tok.parse::<f64>() else {
                continue;
            };
            let got: f64 = serde_json::from_str(tok).unwrap_or_else(|e| panic!("{f}: {tok}: {e}"));
            assert_eq!(got.to_bits(), want.to_bits(), "{f}: {tok}");
            tokens += 1;
        }
        let once = serde_json::to_string(&serde_json::from_str::<Value>(&text).unwrap()).unwrap();
        let twice = serde_json::to_string(&serde_json::from_str::<Value>(&once).unwrap()).unwrap();
        assert_eq!(once, twice, "{f}");
    }
    assert!(tokens > 400, "{tokens}");
    // Node 写出的 4000 个随机数（tests/vectors/desk/jcs.json 的 random，"位模式:文本"）。
    let jcs_vectors: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{root}/sync-protocol/tests/vectors/desk/jcs.json"))
            .unwrap(),
    )
    .unwrap();
    let random = jcs_vectors["random"].as_array().unwrap();
    assert!(random.len() > 3_500);
    for r in random {
        let (bits, text) = r.as_str().unwrap().split_once(':').unwrap();
        let got: f64 = serde_json::from_str(text).unwrap();
        // JS 把 -0 写成 "0"：按数值比较（其余位模式也因此逐位相同）。
        assert_eq!(
            got,
            f64::from_bits(u64::from_str_radix(bits, 16).unwrap()),
            "{text}"
        );
    }
}
