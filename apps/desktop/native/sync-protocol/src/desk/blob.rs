//! 大镜像与大事件载荷的外置块（§5.11）。
//!
//! 镜像（或事件 `payload`）的 JCS 文本超过 `LARGE_MIRROR_BYTES` 时外置：UTF-8 字节按 `CHUNK_RAW_MAX` 切块，每块
//! 一个不可变对象，明文是 JCS 的 `{"c":"<该块字节的 base64url>","i":<块序号>,"k":"o","v":1}`。`i` 是这一块在
//! 这份镜像（或载荷）里的序号，从 0 起；读取方按序拼接、校验整份文本的 SHA-256（`h` / `ph`）后再解析。
//! `CHUNK_RAW_MAX` 字节编码后正好 4,194,048 个字符，加外壳约 30 字节，整体不超过 `OBJECT_MAX_PLAINTEXT`。

use serde_json::{Value, json};

use crate::Result;
use crate::crypto::sha256_hex;
use crate::desk::limits::{CHUNK_RAW_MAX, LARGE_MIRROR_BYTES, OBJECT_MAX_PLAINTEXT};
use crate::desk::wire::{Obj, bad};
use crate::encoding::{from_base64url, to_base64url};
use crate::error::{SyncError, SyncErrorCode as C};
use crate::jcs;

/// JCS 文本这么长时要外置。
pub fn needs_external(jcs_len: usize) -> bool {
    jcs_len > LARGE_MIRROR_BYTES
}

/// 块数 = ⌈字节数 / `CHUNK_RAW_MAX`⌉（空文本也算一块）。
pub fn chunk_count(len: usize) -> usize {
    len.div_ceil(CHUNK_RAW_MAX).max(1)
}

/// 切好的块：各块的 JCS 明文，与整份文本的 SHA-256（写进 op 的 `h` 或事件的 `ph`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunks {
    pub plaintexts: Vec<Vec<u8>>,
    pub h: String,
}

/// 把一份 JCS 文本切块。
pub fn split(text: &[u8]) -> Result<Chunks> {
    let pieces: Vec<&[u8]> = if text.is_empty() {
        vec![text]
    } else {
        text.chunks(CHUNK_RAW_MAX).collect()
    };
    let plaintexts = pieces
        .into_iter()
        .enumerate()
        .map(|(i, piece)| {
            let bytes =
                jcs::to_vec(&json!({ "c": to_base64url(piece), "i": i, "k": "o", "v": 1 }))?;
            if bytes.len() > OBJECT_MAX_PLAINTEXT {
                return Err(SyncError::new(C::ObjectTooLarge));
            }
            Ok(bytes)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Chunks {
        plaintexts,
        h: sha256_hex(text),
    })
}

/// 解析一块：返回 `(i, 原始字节)`。
pub fn parse_chunk(value: &Value) -> Result<(u64, Vec<u8>)> {
    let mut o = Obj::doc(value, "o")?;
    let i = o.uint("i")?;
    let raw = from_base64url(o.str("c")?).ok_or_else(|| bad("o.c"))?;
    if raw.len() > CHUNK_RAW_MAX {
        return Err(bad("o.c"));
    }
    Ok((i, raw))
}

/// 按序拼接各块（第 `i` 个必须是 `i` 号块）并校验整份文本的 SHA-256；不符是 DECRYPT_FAILED「摘要不符」。
pub fn assemble(chunks: &[Value], h: &str) -> Result<Vec<u8>> {
    let mut text = Vec::new();
    for (expect, chunk) in chunks.iter().enumerate() {
        let (i, raw) = parse_chunk(chunk)?;
        if i != expect as u64 {
            return Err(bad("块序号"));
        }
        text.extend_from_slice(&raw);
    }
    if chunks.is_empty() || sha256_hex(&text) != h {
        return Err(SyncError::with(C::DecryptFailed, "摘要不符"));
    }
    Ok(text)
}
