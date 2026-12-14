//! 信封 v2（只在机器空间用，§5.1）。
//!
//! 加密与手机协议相同（明文超过 1 KiB 先 raw deflate，AES-256-GCM，12 字节 IV，AAD = 逻辑键），只是钥的 salt
//! 不同（[`DeskKeys`]）。第 0 片在逻辑键本身，是提交点：`{"v":2,"kid","iv","z","n","d","c"}`；第 i 片
//! （1 ≤ i < n）在 `<逻辑键>.<d>.<i>`：`{"v":2,"d","i","c"}`，`d` = 完整密文 SHA-256 的前 16 位 hex。
//! 分片键带 `d`，竞争同一逻辑键的两个写者各写各的分片，不会互相覆盖。
//!
//! **大小**：写入方只看明文（[`Kind`] 决定上限），封装后再核对片数——可变文档一定是 1 片，不可变对象不超过
//! 48 片。§5.1 证明了明文上限蕴含片数上限，所以后一道检查在正确的实现里不会触发；触发就说明证明的前提
//! （deflate 的膨胀上界）不成立，按 OBJECT_TOO_LARGE 拒绝，不写出一个读不全的对象。

use serde_json::{Value, json};

use crate::Result;
use crate::crypto::{
    IV_BYTES, SealedBytes, open_bytes_limited, seal_bytes, seal_bytes_with_iv, sha256_hex,
};
use crate::desk::ids::is_hex_of;
use crate::desk::keys::{DeskKeyKind, classify, shard_key};
use crate::desk::limits::{MAX_PARTS_V2, MUTABLE_MAX_PLAINTEXT, OBJECT_MAX_PLAINTEXT, PART_CHARS};
use crate::desk::names::DeskKeys;
use crate::encoding::{from_base64url, from_utf8_js, js_len, to_base64url};
use crate::envelope::SealedPart;
use crate::error::{SyncError, SyncErrorCode as C};
use crate::schema::{Fields, int_in};

/// 对象的大小类别。
///
/// - `Mutable`：单片、明文不超过 `MUTABLE_MAX_PLAINTEXT`。名册、设备文档、两种清单、领取文档（可变，按修订号
///   CAS），以及代码占位、撤销与迁出标记（CAS 0 的小文档，规格没有单列上限，按更严的单片小文档处理）。
/// - `Immutable`：最多 48 片、明文不超过 `OBJECT_MAX_PLAINTEXT`。批、段、分区（含 B）、两种外置块（CAS 0）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mutable,
    Immutable,
}

impl Kind {
    /// 这种文档该用哪一类。
    pub fn of(kind: &DeskKeyKind) -> Kind {
        match kind {
            DeskKeyKind::Roster
            | DeskKeyKind::Device(_)
            | DeskKeyKind::Code(_)
            | DeskKeyKind::Revoked
            | DeskKeyKind::Moved(_)
            | DeskKeyKind::ProjectManifest(_)
            | DeskKeyKind::Checkpoint(_)
            | DeskKeyKind::Claim(..) => Kind::Mutable,
            DeskKeyKind::Batch(..)
            | DeskKeyKind::Segment(..)
            | DeskKeyKind::Partition(..)
            | DeskKeyKind::RecordBlock(..)
            | DeskKeyKind::PublisherBlock(..)
            | DeskKeyKind::VaultItem(..) => Kind::Immutable,
        }
    }

    /// 从逻辑键判定类别（读取方不信对方自称的类别）。不是这个空间的逻辑键（含分片键）是 KEY_INVALID。
    pub fn of_key(space_id: &str, logical_key: &str) -> Result<Kind> {
        match classify(space_id, logical_key) {
            Some(c) if c.shard.is_none() => Ok(Kind::of(&c.kind)),
            _ => Err(SyncError::with(C::KeyInvalid, "不是机器空间的逻辑键")),
        }
    }

    /// 明文上限（§1）。
    pub fn max_plaintext(self) -> usize {
        match self {
            Kind::Mutable => MUTABLE_MAX_PLAINTEXT,
            Kind::Immutable => OBJECT_MAX_PLAINTEXT,
        }
    }

    /// 封装后的片数上限。
    pub fn max_parts(self) -> usize {
        match self {
            Kind::Mutable => 1,
            Kind::Immutable => MAX_PARTS_V2,
        }
    }
}

/// 第 0 片。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadV2 {
    pub kid: String,
    pub iv: String,
    pub compressed: bool,
    pub parts: usize,
    pub digest: String,
    pub chunk: String,
}

impl HeadV2 {
    pub fn to_json(&self) -> Value {
        json!({
            "v": 2,
            "kid": self.kid,
            "iv": self.iv,
            "z": u8::from(self.compressed),
            "n": self.parts,
            "d": self.digest,
            "c": self.chunk,
        })
    }
}

/// 封装结果：先写 `shards`（CAS 0），**最后**写 `head`（不可变对象 CAS 0；可变文档按修订号 CAS）。
#[derive(Debug, Clone, PartialEq)]
pub struct SealedV2 {
    pub head: SealedPart,
    pub shards: Vec<SealedPart>,
}

/// 检查明文大小（§5.1：整体明文，含外壳与转义），超过上限是 OBJECT_TOO_LARGE。
pub fn check_plaintext(kind: Kind, plaintext: &[u8]) -> Result<()> {
    if plaintext.len() > kind.max_plaintext() {
        return Err(SyncError::with(
            C::ObjectTooLarge,
            format!(
                "明文 {} 字节，上限 {}",
                plaintext.len(),
                kind.max_plaintext()
            ),
        ));
    }
    Ok(())
}

/// 封装一个对象，IV 取系统随机数。
pub fn seal(keys: &DeskKeys, logical_key: &str, plaintext: &[u8], kind: Kind) -> Result<SealedV2> {
    check_plaintext(kind, plaintext)?;
    let sealed = seal_bytes(keys.inner(), logical_key, plaintext)?;
    split(keys, logical_key, sealed, kind)
}

/// 指定 IV 的 [`seal`]：只给向量与测试用，同一把钥绝不能重复用 IV。
pub fn seal_with_iv(
    keys: &DeskKeys,
    logical_key: &str,
    plaintext: &[u8],
    kind: Kind,
    iv: [u8; IV_BYTES],
) -> Result<SealedV2> {
    check_plaintext(kind, plaintext)?;
    let sealed = seal_bytes_with_iv(keys.inner(), logical_key, plaintext, iv)?;
    split(keys, logical_key, sealed, kind)
}

/// 确定的封装（密钥库条目的对象，ATM-D-797）：IV = `HMAC(names, "iv:" + 逻辑键 + ":" + sha256(明文))` 的前 12
/// 字节。同一个逻辑键、同样的明文总是得到同样的对象，所以上传中途断了（限流、断网）再传时分片键不变，已经写上去的
/// 分片不必重写、也不会留下孤儿分片；不同的（逻辑键, 明文）得到不同的 IV。只给内容由逻辑键唯一确定的对象用。
pub fn seal_deterministic(
    keys: &DeskKeys,
    logical_key: &str,
    plaintext: &[u8],
    kind: Kind,
) -> Result<SealedV2> {
    let mac = keys
        .inner()
        .hmac_hex(&format!("iv:{logical_key}:{}", sha256_hex(plaintext)));
    let mut iv = [0u8; IV_BYTES];
    for (i, byte) in iv.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&mac[2 * i..2 * i + 2], 16)
            .map_err(|_| SyncError::with(C::SchemaInvalid, "iv"))?;
    }
    seal_with_iv(keys, logical_key, plaintext, kind, iv)
}

fn split(keys: &DeskKeys, logical_key: &str, sealed: SealedBytes, kind: Kind) -> Result<SealedV2> {
    let text = to_base64url(&sealed.ciphertext);
    let digest = sha256_hex(&sealed.ciphertext)[..16].to_owned();
    let count = text.len().div_ceil(PART_CHARS).max(1);
    if count > kind.max_parts() {
        return Err(SyncError::with(
            C::ObjectTooLarge,
            format!("封装后 {count} 片，上限 {}", kind.max_parts()),
        ));
    }
    // base64url 全是 ASCII，按字节切等于按字符切。
    let slice = |i: usize| {
        text[(i * PART_CHARS).min(text.len())..((i + 1) * PART_CHARS).min(text.len())].to_owned()
    };
    let head = HeadV2 {
        kid: keys.kid().to_owned(),
        iv: to_base64url(&sealed.iv),
        compressed: sealed.compressed,
        parts: count,
        digest: digest.clone(),
        chunk: slice(0),
    };
    let shards = (1..count)
        .map(|i| {
            Ok(SealedPart {
                key: shard_key(logical_key, &digest, i)?,
                data: json!({ "v": 2, "d": digest, "i": i, "c": slice(i) }),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(SealedV2 {
        head: SealedPart {
            key: logical_key.to_owned(),
            data: head.to_json(),
        },
        shards,
    })
}

/// 第 0 片的结构不对是 SCHEMA_INVALID「信封」（v1 的信封也算不对）。多出的字段忽略。
pub fn parse_head(data: &Value) -> Result<HeadV2> {
    head(data).ok_or_else(|| SyncError::with(C::SchemaInvalid, "信封"))
}

fn head(data: &Value) -> Option<HeadV2> {
    let f = Fields::of(data)?;
    int_in(f.get("v")?, 2, 2)?;
    let kid = f.str("kid")?;
    let iv = f.str("iv")?;
    let digest = f.str("d")?;
    let chunk = f.str("c")?;
    let z = int_in(f.get("z")?, 0, 1)?;
    let parts = int_in(f.get("n")?, 1, MAX_PARTS_V2 as i64)?;
    (is_hex_of(kid, 8) && js_len(iv) == 16 && is_hex_of(digest, 16) && js_len(chunk) <= PART_CHARS)
        .then(|| HeadV2 {
            kid: kid.to_owned(),
            iv: iv.to_owned(),
            compressed: z == 1,
            parts: parts as usize,
            digest: digest.to_owned(),
            chunk: chunk.to_owned(),
        })
}

fn shard(data: &Value) -> Option<(String, usize, String)> {
    let f = Fields::of(data)?;
    int_in(f.get("v")?, 2, 2)?;
    let digest = f.str("d")?;
    let chunk = f.str("c")?;
    let index = int_in(f.get("i")?, 1, MAX_PARTS_V2 as i64 - 1)?;
    (is_hex_of(digest, 16) && js_len(chunk) <= PART_CHARS)
        .then(|| (digest.to_owned(), index as usize, chunk.to_owned()))
}

/// 按第 0 片读其余各片（`read_shard` 返回 `None` 表示没有这片）再解密，得到明文字节。`kind` 由调用方按逻辑键
/// 判定（[`Kind::of_key`]，或直接用 [`open_at`]），不看对方写的内容。
///
/// - 片数超过 `kind` 的上限（可变文档不是单片）：OBJECT_TOO_LARGE，一片都不读；
/// - 明文超过 `kind` 的上限：OBJECT_TOO_LARGE（压缩的边解边数，到上限就停，不先解出整份再判断）；
/// - kid 不是这把钥的：KEY_MISMATCH；
/// - 某片读不到、或片里的 `d`、`i` 与第 0 片对不上：OBJECT_INCOMPLETE（写的一方正在更新，稍后重读）；
/// - 各片齐全、拼起来的密文摘要却不符：DECRYPT_FAILED「摘要不符」（篡改或损坏）。
pub fn open(
    keys: &DeskKeys,
    logical_key: &str,
    head: &HeadV2,
    kind: Kind,
    mut read_shard: impl FnMut(&str) -> Result<Option<Value>>,
) -> Result<Vec<u8>> {
    if head.parts > kind.max_parts() {
        return Err(SyncError::with(
            C::ObjectTooLarge,
            format!("{} 片，上限 {}", head.parts, kind.max_parts()),
        ));
    }
    if head.kid != keys.kid() {
        return Err(SyncError::new(C::KeyMismatch));
    }
    let mut text = head.chunk.clone();
    for index in 1..head.parts {
        let Some(raw) = read_shard(&shard_key(logical_key, &head.digest, index)?)? else {
            return Err(SyncError::new(C::ObjectIncomplete));
        };
        let (digest, i, chunk) =
            shard(&raw).ok_or_else(|| SyncError::with(C::SchemaInvalid, "分片"))?;
        if digest != head.digest || i != index {
            return Err(SyncError::new(C::ObjectIncomplete));
        }
        text.push_str(&chunk);
    }
    let (Some(ciphertext), Some(iv)) = (from_base64url(&text), from_base64url(&head.iv)) else {
        return Err(SyncError::with(C::DecryptFailed, "编码"));
    };
    if sha256_hex(&ciphertext)[..16] != head.digest {
        return Err(SyncError::with(C::DecryptFailed, "摘要不符"));
    }
    open_bytes_limited(
        keys.inner(),
        logical_key,
        &SealedBytes {
            iv,
            ciphertext,
            compressed: head.compressed,
        },
        kind.max_plaintext(),
    )
}

/// [`open`]，类别从逻辑键判定。
pub fn open_at(
    keys: &DeskKeys,
    space_id: &str,
    logical_key: &str,
    head: &HeadV2,
    read_shard: impl FnMut(&str) -> Result<Option<Value>>,
) -> Result<Vec<u8>> {
    let kind = Kind::of_key(space_id, logical_key)?;
    open(keys, logical_key, head, kind, read_shard)
}

/// [`open`] 再按 UTF-8 JSON 解析。
pub fn open_json(
    keys: &DeskKeys,
    logical_key: &str,
    head: &HeadV2,
    kind: Kind,
    read_shard: impl FnMut(&str) -> Result<Option<Value>>,
) -> Result<Value> {
    let plain = open(keys, logical_key, head, kind, read_shard)?;
    from_utf8_js(&plain)
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .ok_or_else(|| SyncError::with(C::SchemaInvalid, "明文不是 JSON"))
}

/// 测试与向量用：把一份封装结果当作中继上的文档读回来。
pub fn reader(sealed: &SealedV2) -> impl FnMut(&str) -> Result<Option<Value>> + '_ {
    move |key| {
        Ok(sealed
            .shards
            .iter()
            .chain(std::iter::once(&sealed.head))
            .find(|p| p.key == key)
            .map(|p| p.data.clone()))
    }
}
