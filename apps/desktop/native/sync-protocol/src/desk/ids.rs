//! 标识的线上写法（§2.1～§2.5、§2.9）：HLC、机器号、化身、流 ID、rev、本机事务 ID、对象地址。
//!
//! 全部定宽、小写 hex（流 ID 的机器号是 4 位十进制），所以**字符串字典序就是数值序**：rev 与流 ID 可以直接
//! 按字符串比较，这里的 `Ord` 与字符串比较的结果相同（测试守着）。解析一律严格：长度、字符集、取值范围
//! 有一处不对就是 SCHEMA_INVALID。

use std::fmt;

use crate::Result;
use crate::desk::limits::{MAX_Q, MAX_SITE};
use crate::encoding::{random_bytes, to_hex};
use crate::error::{SyncError, SyncErrorCode as C};

fn bad(what: &str) -> SyncError {
    SyncError::with(C::SchemaInvalid, what)
}

fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn hex_u64(s: &str, len: usize, what: &str) -> Result<u64> {
    if !is_lower_hex(s, len) {
        return Err(bad(what));
    }
    u64::from_str_radix(s, 16).map_err(|_| bad(what))
}

/// 64 位 HLC：高 48 位是 Unix 毫秒，低 16 位是计数（§2.3）。线上是 16 位小写 hex。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hlc(pub u64);

impl Hlc {
    pub fn from_parts(ms: u64, counter: u16) -> Option<Hlc> {
        (ms < 1 << 48).then_some(Hlc((ms << 16) | u64::from(counter)))
    }

    pub fn physical_ms(self) -> u64 {
        self.0 >> 16
    }

    pub fn parse(s: &str) -> Result<Hlc> {
        hex_u64(s, 16, "hlc").map(Hlc)
    }
}

impl fmt::Display for Hlc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

/// 机器号 0～`MAX_SITE`（§2.1）。
pub fn check_site(site: u64) -> Result<u16> {
    u16::try_from(site)
        .ok()
        .filter(|s| *s <= MAX_SITE)
        .ok_or_else(|| bad("site"))
}

/// 化身：64 位随机数，16 位小写 hex（§2.2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Inc(pub u64);

impl Inc {
    /// 系统随机数取不到时 `None`，不退回弱随机。
    pub fn random() -> Option<Inc> {
        random_bytes::<8>().map(|b| Inc(u64::from_be_bytes(b)))
    }

    pub fn parse(s: &str) -> Result<Inc> {
        hex_u64(s, 16, "inc").map(Inc)
    }
}

impl fmt::Display for Inc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

/// 流 ID `"{site:04}.{inc}"`，例 `0001.9f3c2a7b10e4d5c6`，21 个字符（§2.2）。字段顺序即比较顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StreamId {
    pub site: u16,
    pub inc: Inc,
}

impl StreamId {
    pub const LEN: usize = 21;

    pub fn parse(s: &str) -> Result<StreamId> {
        let (site, inc) = s.split_once('.').ok_or_else(|| bad("stream"))?;
        if site.len() != 4 || !site.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad("stream"));
        }
        let site = check_site(site.parse().map_err(|_| bad("stream"))?)?;
        Ok(StreamId {
            site,
            inc: Inc::parse(inc).map_err(|_| bad("stream"))?,
        })
    }
}

impl fmt::Display for StreamId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}.{}", self.site, self.inc)
    }
}

/// 流序号 1～`MAX_Q`。
pub fn check_q(q: u64) -> Result<u64> {
    (1..=MAX_Q)
        .contains(&q)
        .then_some(q)
        .ok_or_else(|| bad("q"))
}

/// 文档键里的 `q0`：16 位十进制补零（`MAX_Q` 正好 16 位）。
pub fn q_key(q: u64) -> String {
    format!("{q:016}")
}

/// 文档键里的 `q0` 反解。
pub fn parse_q_key(s: &str) -> Result<u64> {
    if s.len() != 16 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad("q"));
    }
    check_q(s.parse().map_err(|_| bad("q"))?)
}

/// 版本号 `rev = (hlc, site, digest)`，线上 `<hlc 16 hex>.<site 8 hex>.<digest 64 hex>`，共 90 个字符（§2.5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rev {
    pub hlc: Hlc,
    pub site: u16,
    pub digest: [u8; 32],
}

impl Rev {
    pub const LEN: usize = 90;

    pub fn parse(s: &str) -> Result<Rev> {
        let mut it = s.splitn(3, '.');
        let (Some(h), Some(site), Some(d)) = (it.next(), it.next(), it.next()) else {
            return Err(bad("rev"));
        };
        let hlc = Hlc::parse(h).map_err(|_| bad("rev"))?;
        let site = check_site(hex_u64(site, 8, "rev")?)?;
        if !is_lower_hex(d, 64) {
            return Err(bad("rev"));
        }
        let mut digest = [0u8; 32];
        for (i, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&d[i * 2..i * 2 + 2], 16).map_err(|_| bad("rev"))?;
        }
        Ok(Rev { hlc, site, digest })
    }
}

impl fmt::Display for Rev {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:08x}.{}", self.hlc, self.site, to_hex(&self.digest))
    }
}

/// 本机事务 ID：16 个随机字节的 hex（§3.1 `sync_outbox.ltx`）。
pub fn new_ltx() -> Option<String> {
    random_bytes::<16>().map(|b| to_hex(&b))
}

pub fn is_ltx(s: &str) -> bool {
    is_lower_hex(s, 32)
}

/// 对象地址 `A`：每写一个新对象取 16 个系统随机字节的 hex，**不由内容决定**（§2.9）。
pub fn new_object_address() -> Option<String> {
    random_bytes::<16>().map(|b| to_hex(&b))
}

pub fn is_object_address(s: &str) -> bool {
    is_lower_hex(s, 32)
}

/// 64 位小写 hex 的 SHA-256（分区与块的 `h`、单元摘要）。
pub fn is_sha256_hex(s: &str) -> bool {
    is_lower_hex(s, 64)
}

/// 定宽小写 hex。
pub(crate) fn is_hex_of(s: &str, len: usize) -> bool {
    is_lower_hex(s, len)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rev(hlc: u64, site: u16) -> Rev {
        Rev {
            hlc: Hlc(hlc),
            site,
            digest: [0xab; 32],
        }
    }

    #[test]
    fn revs_order_numerically_and_as_strings() {
        // §10.5：S10 与 S2；hlc 计数进位。
        let pairs = [
            (rev(1, 2), rev(1, 10)),
            (rev(0xffff, 9_999), rev(0x1_0000, 0)),
        ];
        for (lo, hi) in pairs {
            assert!(lo < hi);
            assert!(lo.to_string() < hi.to_string());
            assert_eq!(Rev::parse(&hi.to_string()).unwrap(), hi);
        }
        let s = rev(0x0193_f5c2_a1b2_0000, 10).to_string();
        assert_eq!(s.len(), Rev::LEN);
        assert!(s.starts_with("0193f5c2a1b20000.0000000a."));
    }

    #[test]
    fn rev_parsing_is_strict() {
        let good = rev(5, 1).to_string();
        assert!(Rev::parse(&good.to_uppercase()).is_err());
        assert!(Rev::parse(&good[1..]).is_err());
        assert!(Rev::parse(&format!("{good}0")).is_err());
        let big_site = format!("{}.{:08x}.{}", Hlc(5), 10_000, "ab".repeat(32));
        assert!(Rev::parse(&big_site).is_err());
    }

    #[test]
    fn stream_ids_are_fixed_width() {
        let s = StreamId {
            site: 1,
            inc: Inc(0x9f3c_2a7b_10e4_d5c6),
        };
        assert_eq!(s.to_string(), "0001.9f3c2a7b10e4d5c6");
        assert_eq!(StreamId::parse("0001.9f3c2a7b10e4d5c6").unwrap(), s);
        for bad in [
            "1.9f3c2a7b10e4d5c6",
            "0001.9F3C2A7B10E4D5C6",
            "0001-9f3c2a7b10e4d5c6",
            "+001.9f3c2a7b10e4d5c6",
        ] {
            assert!(StreamId::parse(bad).is_err(), "{bad}");
        }
        let a = StreamId {
            site: 2,
            inc: Inc(u64::MAX),
        };
        let b = StreamId {
            site: 10,
            inc: Inc(0),
        };
        assert!(a < b && a.to_string() < b.to_string());
    }

    #[test]
    fn q_keys_are_sixteen_digits() {
        assert_eq!(q_key(46), "0000000000000046");
        assert_eq!(q_key(MAX_Q), "9007199254740991");
        assert_eq!(parse_q_key("9007199254740991").unwrap(), MAX_Q);
        assert!(parse_q_key("9007199254740992").is_err());
        assert!(parse_q_key("0000000000000000").is_err());
        assert!(parse_q_key("46").is_err());
    }

    #[test]
    fn hlc_parts() {
        let h = Hlc::from_parts(0x0193_f5c2_a1b2, 7).unwrap();
        assert_eq!(h.to_string(), "0193f5c2a1b20007");
        assert_eq!(h.physical_ms(), 0x0193_f5c2_a1b2);
        assert!(Hlc::from_parts(1 << 48, 0).is_none());
        assert!(Hlc::parse("0193F5C2A1B20007").is_err());
    }
}
