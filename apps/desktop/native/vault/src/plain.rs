//! 明文的编码工具（ADR-020 §2.3；评审 r1 P1-02、P1-03）：明文只写进**一次分配、大小正好**的缓冲区。
//!
//! 普通的 `Vec` 边写边扩容时，扩容前的旧分配会被释放而不清零，最后包装成 [`SecretBytes`] 也抹不到它们。这里的
//! 写法一律两遍：第一遍只数字节（[`Count`]），第二遍写进按这个数分配的缓冲区，写的过程中不会再扩容。
//! 解码同理：base64url 解码的输出长度由输入长度算出，直接写进会清零的缓冲区，中途失败也随它清零。

use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

use crate::secret::SecretBytes;

/// 写入目标：数字节，或者真的写。
pub trait Sink {
    fn put(&mut self, bytes: &[u8]);
}

/// 只数字节。
#[derive(Default)]
pub struct Count(pub usize);

impl Sink for Count {
    fn put(&mut self, bytes: &[u8]) {
        self.0 += bytes.len();
    }
}

impl Sink for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) {
        debug_assert!(
            self.len() + bytes.len() <= self.capacity(),
            "a sized plaintext buffer must not grow"
        );
        self.extend_from_slice(bytes);
    }
}

/// 两遍写：先数，再写进正好这么大的会清零的缓冲区。
pub fn sized(write: impl Fn(&mut dyn Sink)) -> SecretBytes {
    let mut count = Count::default();
    write(&mut count);
    let mut out = Vec::with_capacity(count.0);
    write(&mut out);
    debug_assert_eq!(out.len(), count.0);
    SecretBytes::new(out)
}

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// 不补位的 base64url（与 `atm_sync_protocol::encoding::to_base64url` 同一写法），逐组写进 `out`，不经中间 `String`。
pub fn b64url_write(out: &mut dyn Sink, bytes: &[u8]) {
    for chunk in bytes.chunks(3) {
        let mut b = [0u8; 3];
        b[..chunk.len()].copy_from_slice(chunk);
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let mut group = [0u8; 4];
        for (i, g) in group.iter_mut().enumerate().take(chunk.len() + 1) {
            *g = B64URL[((n >> (18 - 6 * i)) & 63) as usize];
        }
        out.put(&group[..=chunk.len()]);
        b.zeroize();
    }
}

/// base64url 解码进会清零的缓冲区（只认 `[A-Za-z0-9_-]`；长度除以 4 余 1 的不是 base64）。中途失败，已写的部分随
/// 缓冲区清零。
pub fn b64url_decode_secret(text: &str) -> Option<SecretBytes> {
    if text.len() % 4 == 1 {
        return None;
    }
    let value = |c: u8| -> Option<u32> {
        Some(u32::from(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        }))
    };
    let mut out = Zeroizing::new(Vec::with_capacity(text.len() * 3 / 4));
    for chunk in text.as_bytes().chunks(4) {
        let mut acc = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            acc |= value(*c)? << (18 - 6 * i);
        }
        let mut bytes = acc.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
        bytes.zeroize();
        acc.zeroize();
    }
    Some(SecretBytes::new(std::mem::take(&mut *out)))
}

/// JCS 的字符串写法（RFC 8785 / 同步规格 §2.6）：只转义 `"`、`\` 与 U+0000～U+001F。
pub fn jcs_string(out: &mut dyn Sink, s: &str) {
    out.put(b"\"");
    let mut run = 0;
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        let escape: Option<&[u8]> = match b {
            b'"' => Some(b"\\\""),
            b'\\' => Some(b"\\\\"),
            0x08 => Some(b"\\b"),
            b'\t' => Some(b"\\t"),
            b'\n' => Some(b"\\n"),
            0x0c => Some(b"\\f"),
            b'\r' => Some(b"\\r"),
            _ => None,
        };
        if escape.is_none() && b >= 0x20 {
            continue;
        }
        out.put(&bytes[run..i]);
        match escape {
            Some(e) => out.put(e),
            None => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                out.put(&[
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    HEX[usize::from(b >> 4)],
                    HEX[usize::from(b & 15)],
                ]);
            }
        }
        run = i + 1;
    }
    out.put(&bytes[run..]);
    out.put(b"\"");
}

/// JCS 的 JSON 值（RFC 8785）：对象键按 UTF-16 码元排序，字符串按 [`jcs_string`]。整数照十进制写；非整数的数
/// 交给同步协议的 JCS 实现（数字本身不是需要清零的内容）。
pub fn jcs_value(out: &mut dyn Sink, value: &Value) {
    match value {
        Value::Null => out.put(b"null"),
        Value::Bool(true) => out.put(b"true"),
        Value::Bool(false) => out.put(b"false"),
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => out.put(i.to_string().as_bytes()),
            (None, Some(u)) => out.put(u.to_string().as_bytes()),
            _ => {
                let text =
                    atm_sync_protocol::jcs::to_string(value).unwrap_or_else(|_| "null".into());
                out.put(text.as_bytes());
            }
        },
        Value::String(s) => jcs_string(out, s),
        Value::Array(items) => {
            out.put(b"[");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.put(b",");
                }
                jcs_value(out, item);
            }
            out.put(b"]");
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.put(b"{");
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.put(b",");
                }
                jcs_string(out, key);
                out.put(b":");
                jcs_value(out, &map[key.as_str()]);
            }
            out.put(b"}");
        }
    }
}

/// 抹掉 JSON 值里全部字符串（含对象的值，不含键）的内容，连同未用的容量。
pub fn scrub_json(value: &mut Value) {
    match value {
        Value::String(s) => {
            s.zeroize();
            #[cfg(any(test, feature = "observe"))]
            observe::record(s);
        }
        Value::Array(items) => items.iter_mut().for_each(scrub_json),
        Value::Object(map) => map.values_mut().for_each(scrub_json),
        _ => {}
    }
}

/// 测试用的观察点（评审 r2 P2-02）：在这个线程上记下每个被 [`scrub_json`] 抹过的字符串，抹完之后、释放之前，
/// 它整块分配里的字节。用例据此确认内存真的被写成了零，而不只是「析构跑过」。只在本 crate 的测试与
/// `observe` 特性（其他 crate 的测试打开）下存在；没调 [`observe::start`] 的线程什么都不记。
#[cfg(any(test, feature = "observe"))]
pub mod observe {
    use std::cell::RefCell;

    thread_local! {
        static SEEN: RefCell<Option<Vec<Vec<u8>>>> = const { RefCell::new(None) };
    }

    /// 开始在这个线程上记录（清掉之前的）。
    pub fn start() {
        SEEN.with(|seen| *seen.borrow_mut() = Some(Vec::new()));
    }

    /// 停止记录，交出记下的内容：每个字符串一项，长度是它的容量。
    pub fn finish() -> Vec<Vec<u8>> {
        SEEN.with(|seen| seen.borrow_mut().take().unwrap_or_default())
    }

    pub(crate) fn record(s: &String) {
        SEEN.with(|seen| {
            if let Some(out) = seen.borrow_mut().as_mut() {
                // SAFETY: 字符串还活着，`[as_ptr, as_ptr + capacity)` 是它自己的分配；zeroize 把整块容量都写过，
                // 每个字节都已初始化。
                let bytes = unsafe { std::slice::from_raw_parts(s.as_ptr(), s.capacity()) };
                out.push(bytes.to_vec());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sized_buffers_are_exact_and_match_the_reference_encoders() {
        for n in [0usize, 1, 2, 3, 4, 5, 31, 32, 33, 1000] {
            let bytes: Vec<u8> = (0..n).map(|i| (i * 37 % 256) as u8).collect();
            let out = sized(|s| b64url_write(s, &bytes));
            assert_eq!(out.capacity(), out.len(), "{n}");
            assert_eq!(
                out.expose_secret(),
                atm_sync_protocol::encoding::to_base64url(&bytes).as_bytes()
            );
            let back =
                b64url_decode_secret(std::str::from_utf8(out.expose_secret()).unwrap()).unwrap();
            assert_eq!(back.expose_secret(), &bytes[..]);
            assert_eq!(back.capacity(), back.len(), "{n}");
        }
        assert!(b64url_decode_secret("A").is_none());
        assert!(b64url_decode_secret("AA=A").is_none());
        let doc =
            json!({"b": [1, "x\n\u{1}\"\\", null, true], "a": {"é": 2.5, "Z": -3}, "": false});
        let out = sized(|s| jcs_value(s, &doc));
        assert_eq!(out.capacity(), out.len());
        assert_eq!(
            std::str::from_utf8(out.expose_secret()).unwrap(),
            atm_sync_protocol::jcs::to_string(&doc).unwrap()
        );
    }

    #[test]
    fn scrubbing_clears_every_string_value() {
        let mut doc =
            json!({"k": "secret-one", "a": ["secret-two", {"x": "secret-three"}], "n": 1});
        scrub_json(&mut doc);
        assert!(!doc.to_string().contains("secret"), "{doc}");
    }
}
