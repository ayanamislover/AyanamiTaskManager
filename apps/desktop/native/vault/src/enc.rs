//! 编码片段 `enc(v)`（规格 §6.9；遮罩 §6.8 与写入防线共用）：值的 base64 在三种对齐下与前后未知字节无关的那一段
//! （标准与 URL 安全两种写法）、小写与大写 hex、百分号编码。去重；与原文相同的去掉。

/// `enc(v)`，按生成顺序（向量 §9.9）。
pub fn enc(v: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut push = |piece: Vec<u8>| {
        if !piece.is_empty() && piece != v && !out.contains(&piece) {
            out.push(piece);
        }
    };
    for a in 0..3usize {
        let mut padded = vec![0u8; a];
        padded.extend_from_slice(v);
        let mut s = base64_std(&padded);
        while s.last() == Some(&b'=') {
            s.pop();
        }
        let skip = [0usize, 2, 3][a].min(s.len());
        let mut s = s.split_off(skip);
        if !(a + v.len()).is_multiple_of(3) {
            s.pop();
        }
        let url: Vec<u8> = s
            .iter()
            .map(|&c| match c {
                b'+' => b'-',
                b'/' => b'_',
                c => c,
            })
            .collect();
        push(s);
        push(url);
    }
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    const UPPER: &[u8; 16] = b"0123456789ABCDEF";
    for table in [LOWER, UPPER] {
        push(
            v.iter()
                .flat_map(|b| [table[usize::from(b >> 4)], table[usize::from(b & 15)]])
                .collect(),
        );
    }
    let mut pct = Vec::with_capacity(v.len() * 3);
    for &b in v {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            pct.push(b);
        } else {
            pct.extend_from_slice(&[b'%', UPPER[usize::from(b >> 4)], UPPER[usize::from(b & 15)]]);
        }
    }
    push(pct);
    out
}

fn base64_std(bytes: &[u8]) -> Vec<u8> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut b = [0u8; 3];
        b[..chunk.len()].copy_from_slice(chunk);
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize]);
            } else {
                out.push(b'=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spec_example_matches() {
        let got: Vec<String> = enc("sk-t€st/+?é".as_bytes())
            .into_iter()
            .map(|p| String::from_utf8(p).unwrap())
            .collect();
        assert_eq!(
            got,
            [
                "c2stdOKCrHN0Lys/w6",
                "c2stdOKCrHN0Lys_w6",
                "NrLXTigqxzdC8rP8Op",
                "zay104oKsc3QvKz/Dq",
                "zay104oKsc3QvKz_Dq",
                "736b2d74e282ac73742f2b3fc3a9",
                "736B2D74E282AC73742F2B3FC3A9",
                "sk-t%E2%82%ACst%2F%2B%3F%C3%A9",
            ]
        );
    }
}
