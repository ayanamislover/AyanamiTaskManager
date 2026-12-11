//! `serde_json` 的 `float_roundtrip`（本 crate 的 Cargo.toml 打开）的兼容性证据。
//!
//! 打开后，解析小数是**正确舍入**：读到的就是离十进制文本最近的双精度数（与 `str::parse::<f64>` 相同）。
//! 关掉时的快速解析在部分输入上会差 1 ULP。所以这个开关只可能改变「旧解析读错了」的那些数，改成文本本来
//! 表示的值；对 ATM 自己写出的文本（serde_json/ryu 与 JS 都写最短可读回的十进制），新的读法一定读回写入时的
//! 原值，「读 → 写」逐字节不变。下面三组用例分别守着：
//!
//! 1. 回执重放（`service/src/write.rs` 读 `receipt_json` 再原样返回）、手机协议读后写回：serde_json 写出的
//!    数，读回位模式相同，再写出逐字节相同；
//! 2. 2.x 由 JS 写出的数（`Number#toString`，即 `jcs::format_f64`）：读回位模式相同；摘要（JCS）重算得到原文；
//! 3. 仓库里已提交的 JSON 夹具：每个数字记号的解析结果等于正确舍入的结果，整份「读 → 写 → 读 → 写」稳定。
//!
//! 允许发生的数值纠正：只有「不是由最短写法产生」的文本（超过 17 位有效数字、或超出 u64 的整数写法）才可能
//! 与旧解析结果不同，差别不超过 1 ULP，新结果是正确舍入值。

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
