//! 局域网直连的两样输入：主机显示的 20 位码与地址（ADR-021 §2）。
//!
//! 码是 Crockford Base32，18 位随机（90 位）加 2 位校验（10 位），分四组显示。空间 ID、空间密钥、中继令牌都由它经
//! HKDF 派生，标签各不相同：两台电脑拿着同一个码就算得出同样的三样，不需要再搬别的。

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use sha2::{Digest, Sha256};

use crate::Result;
use crate::encoding::{random_bytes, to_base64url, to_hex};
use crate::error::{SyncError, SyncErrorCode as C};
use crate::pairing::normalize_relay_url;

/// 主机监听的默认端口；第一次开启时被占用就往后找。
pub const LAN_PORT: u16 = 8790;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const RANDOM: usize = 18;
const LENGTH: usize = 20;
const SALT: &[u8] = b"atm-lan/v1";

/// 主机的 20 位码。是完整凭据：`Debug` 不打印。
#[derive(Clone, PartialEq, Eq)]
pub struct LanCode([u8; LENGTH]);

/// 由码派生的三样。`secret` 与 `token` 是秘密，不要打印。
#[derive(Clone, PartialEq, Eq)]
pub struct LanSpace {
    pub space_id: String,
    /// 空间密钥，base64url 的 32 字节。
    pub secret: String,
    /// 主机上中继的令牌。
    pub token: String,
}

impl std::fmt::Debug for LanCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LanCode(..)")
    }
}

impl std::fmt::Debug for LanSpace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanSpace")
            .field("space_id", &self.space_id)
            .finish_non_exhaustive()
    }
}

fn check(random: &[u8]) -> [u8; 2] {
    let d = Sha256::new()
        .chain_update(b"atm-lan/check/v1")
        .chain_update(random)
        .finalize();
    let n = (u16::from(d[0]) << 8) | u16::from(d[1]);
    [
        ALPHABET[usize::from(n >> 11)],
        ALPHABET[usize::from((n >> 6) & 31)],
    ]
}

impl LanCode {
    /// 系统随机数取不到时是 `None`。
    pub fn generate() -> Option<LanCode> {
        let raw = random_bytes::<RANDOM>()?;
        let mut out = [0u8; LENGTH];
        for (o, b) in out.iter_mut().zip(raw) {
            *o = ALPHABET[usize::from(b & 31)];
        }
        let sum = check(&out[..RANDOM]);
        out[RANDOM..].copy_from_slice(&sum);
        Some(LanCode(out))
    }

    /// 手输的码：大小写、空格、连字符、全角都不计较，`O` 当 `0`，`I`、`L` 当 `1`。位数或校验不对是 `None`。
    pub fn parse(input: &str) -> Option<LanCode> {
        let mut out = Vec::with_capacity(LENGTH);
        for c in input.chars() {
            let c = match u32::from(c) {
                n @ 0xFF01..=0xFF5E => char::from_u32(n - 0xFEE0)?,
                _ => c,
            };
            if c.is_whitespace() || matches!(c, '-' | '–' | '—' | '_') {
                continue;
            }
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let b = u8::try_from(c).ok().filter(|b| ALPHABET.contains(b))?;
            out.push(b);
        }
        let code: [u8; LENGTH] = out.try_into().ok()?;
        (check(&code[..RANDOM]) == code[RANDOM..]).then_some(LanCode(code))
    }

    /// 显示用：`XXXXX-XXXXX-XXXXX-XXXXX`。
    pub fn display(&self) -> String {
        self.0
            .chunks(5)
            .map(|g| g.iter().map(|b| char::from(*b)).collect::<String>())
            .collect::<Vec<_>>()
            .join("-")
    }

    pub fn derive(&self) -> LanSpace {
        let hk = hkdf::Hkdf::<Sha256>::new(Some(SALT), &self.0[..RANDOM]);
        let mut id = [0u8; 12];
        let (mut secret, mut token) = ([0u8; 32], [0u8; 32]);
        // 都远小于 HKDF-SHA256 的输出上限，不会失败。
        let _ = hk.expand(b"space-id", &mut id);
        let _ = hk.expand(b"space-secret", &mut secret);
        let _ = hk.expand(b"relay-token", &mut token);
        LanSpace {
            space_id: to_hex(&id),
            secret: to_base64url(&secret),
            token: to_base64url(&token),
        }
    }
}

/// 只在自己的网络里才有的地址：回环、私网、链路本地、运营商级 NAT（Tailscale 也用这段）、IPv6 ULA。
pub fn is_lan_ip(ip: IpAddr) -> bool {
    fn v4(a: Ipv4Addr) -> bool {
        let [x, y, ..] = a.octets();
        a.is_loopback()
            || a.is_private()
            || a.is_link_local()
            || (x == 100 && (64..128).contains(&y))
    }
    fn v6(a: Ipv6Addr) -> bool {
        let head = a.segments()[0];
        a.is_loopback() || head & 0xfe00 == 0xfc00 || head & 0xffc0 == 0xfe80
    }
    match ip.to_canonical() {
        IpAddr::V4(a) => v4(a),
        IpAddr::V6(a) => v6(a),
    }
}

/// 只在自己的网络里解析得到的名字：不带点的、`localhost`，以及这几个后缀。
fn is_lan_name(name: &str) -> bool {
    let name = name.trim_end_matches('.');
    !name.contains('.')
        || [".local", ".lan", ".home.arpa", ".internal", ".ts.net"]
            .iter()
            .any(|s| name.ends_with(s))
}

/// 另一台电脑的地址：`192.168.1.20`、`192.168.1.20:8790`、`mac-mini.local` 或完整的 URL → `http://主机:端口`。
/// http 只收局域网里的主机；https 与原来一样。手机的规则（[`normalize_relay_url`]）不变。
pub fn normalize_desk_url(input: &str) -> Result<String> {
    let bad = || SyncError::new(C::RelayUrlInvalid);
    // 中文输入法打出来的句号与冒号。
    let text = input.trim().replace(['。', '．'], ".").replace('：', ":");
    if text.to_ascii_lowercase().starts_with("https://") {
        return normalize_relay_url(&text);
    }
    let text = if text.contains("://") {
        text
    } else if text.parse::<Ipv6Addr>().is_ok() {
        format!("http://[{text}]")
    } else {
        format!("http://{text}")
    };
    let url = url::Url::parse(&text).map_err(|_| bad())?;
    let lan = match url.host() {
        Some(url::Host::Ipv4(a)) => is_lan_ip(a.into()),
        Some(url::Host::Ipv6(a)) => is_lan_ip(a.into()),
        Some(url::Host::Domain(d)) => is_lan_name(d),
        None => false,
    };
    let plain = url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.path() == "/";
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "http" || !lan || !plain || host.is_empty() {
        return Err(bad());
    }
    Ok(format!("http://{host}:{}", url.port().unwrap_or(LAN_PORT)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两台电脑的程序各自派生：这组值变了，新旧版本就连不上了。
    #[test]
    fn the_derivation_is_fixed() {
        let code = LanCode::parse("01234-56789-ABCDE-FGH41").expect("a valid code");
        assert_eq!(code.display(), "01234-56789-ABCDE-FGH41");
        let s = code.derive();
        assert_eq!(s.space_id, "088d6f792766438c56fd9b83");
        assert_eq!(s.secret, "dHn39wRcuE9EJZLq2357P8Ho1k7FFNKWMAi6es_gloc");
        assert_eq!(s.token, "dE2kK7ElzqhmjNvRS1x94LpKTl6eb2I-6CDr6lNRxAI");
    }

    #[test]
    fn typing_it_by_hand_is_forgiving_and_a_slip_is_caught() {
        for _ in 0..50 {
            let code = LanCode::generate().unwrap();
            let shown = code.display();
            assert_eq!(shown.len(), 23);
            assert_eq!(LanCode::parse(&shown), Some(code.clone()));
            let messy = format!(
                "  {} ",
                shown
                    .to_lowercase()
                    .replace('-', " ")
                    .replace('0', "o")
                    .replace('1', "l")
            );
            assert_eq!(LanCode::parse(&messy), Some(code.clone()), "{messy}");
            let wide: String = shown
                .chars()
                .map(|c| char::from_u32(u32::from(c) + 0xFEE0).unwrap())
                .collect();
            assert_eq!(LanCode::parse(&wide), Some(code.clone()), "{wide}");
            assert_eq!(LanCode::parse(&shown[..22]), None, "one short");
            assert_eq!(LanCode::parse(&format!("{shown}0")), None, "one more");
        }
        assert_eq!(LanCode::parse("UUUUU-UUUUU-UUUUU-UUUUU"), None);
        assert_eq!(LanCode::parse(""), None);
        // 错一位、换两位：200 次里几乎都认得出来（10 位校验，漏网约千分之一）。
        let code = LanCode::generate().unwrap();
        let caught = (0..RANDOM)
            .flat_map(|i| (1..12).map(move |d| (i, d)))
            .filter(|(i, d)| {
                let mut c = code.0;
                let at = ALPHABET.iter().position(|a| *a == c[*i]).unwrap();
                c[*i] = ALPHABET[(at + d) % 32];
                LanCode::parse(std::str::from_utf8(&c).unwrap()).is_none()
            })
            .count();
        assert!(caught >= 194, "{caught} of 198");
        let printed = format!("{code:?} {:?}", code.derive());
        assert!(!printed.contains(&code.display()[..5]), "{printed}");
        assert!(!printed.contains(&code.derive().token), "{printed}");
    }

    #[test]
    fn every_part_has_its_own_label() {
        let (a, b) = (
            LanCode::generate().unwrap().derive(),
            LanCode::generate().unwrap().derive(),
        );
        assert!(crate::keys::is_space_id(&a.space_id));
        assert!(crate::crypto::decode_space_secret(&a.secret).is_ok());
        assert_ne!(a.secret, a.token);
        assert_ne!(a.space_id, b.space_id);
        assert_ne!(a.token, b.token);
    }

    #[test]
    fn addresses_a_person_would_type() {
        for (input, want) in [
            ("192.168.1.20", "http://192.168.1.20:8790"),
            (" 192.168.1.20:8800 ", "http://192.168.1.20:8800"),
            ("192。168。1。20：8791", "http://192.168.1.20:8791"),
            ("Mac-Mini.local", "http://mac-mini.local:8790"),
            ("mac-mini", "http://mac-mini:8790"),
            ("mac.tail1234.ts.net", "http://mac.tail1234.ts.net:8790"),
            ("100.101.2.3", "http://100.101.2.3:8790"),
            ("nas.lan", "http://nas.lan:8790"),
            ("http://10.0.0.5:9000/", "http://10.0.0.5:9000"),
            ("http://mac-mini.local", "http://mac-mini.local:8790"),
            ("fd12::20", "http://[fd12::20]:8790"),
            ("[fd12::20]:8791", "http://[fd12::20]:8791"),
            ("127.0.0.1:1", "http://127.0.0.1:1"),
            (
                "https://relay.example.com/x/",
                "https://relay.example.com/x",
            ),
        ] {
            assert_eq!(normalize_desk_url(input).as_deref(), Ok(want), "{input}");
        }
        for input in [
            "",
            "8.8.8.8",
            "100.63.0.1",
            "172.32.0.1",
            "example.com",
            "http://example.com:8790",
            "evil.local.example.com",
            "ftp://192.168.1.20",
            "http://user:pw@192.168.1.20",
            "http://192.168.1.20/path",
            "http://192.168.1.20/?q=1",
            "2001:db8::1",
            "192.168.1.20:99999",
            "两台 电脑",
        ] {
            assert!(normalize_desk_url(input).is_err(), "{input}");
        }
        // 手机的规则没有跟着放宽。
        assert!(normalize_relay_url("http://192.168.1.20:8790").is_err());
        assert!(normalize_relay_url("http://mac-mini.local:8790").is_err());
    }

    #[test]
    fn only_addresses_of_ones_own_network_count_as_local() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.0.9",
            "169.254.3.4",
            "100.64.0.1",
            "100.127.255.255",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.1.5",
        ] {
            assert!(is_lan_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "100.128.0.1",
            "172.15.0.1",
            "192.169.0.1",
            "0.0.0.0",
            "2001:db8::1",
            "::ffff:8.8.8.8",
            "::",
        ] {
            assert!(!is_lan_ip(ip.parse().unwrap()), "{ip}");
        }
    }
}
