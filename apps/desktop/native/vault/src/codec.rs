//! 编码（规格 §2.2、§2.5）：长度前缀 `lp`、Crockford base32 `b32c`；base64url 与 hex 沿用同步协议的实现。

pub use atm_sync_protocol::encoding::{from_base64url, to_base64url, to_hex};

/// `lp` 的一个字段（§2.2）：字符串取 UTF-8；整数取十进制 ASCII（无前导零、无符号）；字节串原样。
#[derive(Clone, Copy, Debug)]
pub enum Field<'a> {
    Str(&'a str),
    Uint(u64),
    Bytes(&'a [u8]),
}

/// `lp(f1, …, fn) = u32be(len(f1)) ‖ f1 ‖ …`。空字段编码为 `00000000`，不省略。
pub fn lp(fields: &[Field<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for field in fields {
        let number;
        let bytes: &[u8] = match field {
            Field::Str(s) => s.as_bytes(),
            Field::Bytes(b) => b,
            Field::Uint(n) => {
                number = n.to_string();
                number.as_bytes()
            }
        };
        let len = u32::try_from(bytes.len()).expect("lp field longer than u32::MAX");
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

const B32C: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// `b32c`（§2.5）：字节流从高位起每 5 位一个字符，末尾不足 5 位补 0 位；大写、不加补位。
pub fn b32c_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity((bytes.len() * 8).div_ceil(5));
    let (mut acc, mut bits) = (0u32, 0u32);
    for &b in bytes {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(B32C[((acc >> bits) & 31) as usize]));
        }
        acc &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(char::from(B32C[((acc << (5 - bits)) & 31) as usize]));
    }
    out
}

/// 解码（§2.5）：先转大写，`O` 当 `0`、`I` `L` 当 `1`，去掉 `-` 与空白，然后要求正好 `len` 字节；
/// 补的位必须是 0。不合要求为 `None`。
pub fn b32c_decode(text: &str, len: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(len);
    let (mut acc, mut bits, mut chars) = (0u32, 0u32, 0usize);
    for c in text.chars() {
        if c == '-' || c.is_whitespace() {
            continue;
        }
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        };
        let v = B32C.iter().position(|&x| char::from(x) == c)? as u32;
        acc = (acc << 5) | v;
        bits += 5;
        chars += 1;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
        acc &= (1 << bits) - 1;
    }
    (chars == (len * 8).div_ceil(5) && out.len() == len && acc == 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lp_writes_lengths_and_decimal_integers() {
        assert_eq!(
            to_hex(&lp(&[Field::Str(""), Field::Uint(0)])),
            "000000000000000130"
        );
        assert_eq!(to_hex(&lp(&[Field::Uint(1234)])), "0000000431323334");
        assert_eq!(to_hex(&lp(&[Field::Bytes(&[0xab])])), "00000001ab");
    }

    #[test]
    fn b32c_round_trips_and_normalizes() {
        for n in 0..40usize {
            let bytes: Vec<u8> = (0..n as u8).map(|i| i.wrapping_mul(37)).collect();
            let text = b32c_encode(&bytes);
            assert_eq!(b32c_decode(&text, n).as_deref(), Some(&bytes[..]), "{n}");
            let messy = text.to_lowercase().replace('0', "o").replace('1', "l");
            assert_eq!(b32c_decode(&messy, n).as_deref(), Some(&bytes[..]), "{n}");
        }
        assert_eq!(b32c_encode(&[0xff]), "ZW");
        assert_eq!(b32c_decode("ZW", 1), Some(vec![0xff]));
        assert_eq!(b32c_decode("ZX", 1), None, "padding bits must be zero");
        assert_eq!(b32c_decode("ZW0", 1), None, "length must be exact");
        assert_eq!(b32c_decode("ZU", 1), None, "U is not in the alphabet");
    }
}
