//! B 对象（§5.12）：换钥发起方冻结时的已应用集合，按项目分别存成一组不可变对象 `<D'>/p/<P>/c/<A>`，
//! 明文是 JCS 的 `{"cov":{…同清单 cov…},"k":"B","v":1}`。一组对象按流 ID 升序切分，每个不超过
//! `OBJECT_MAX_PLAINTEXT`，最多 `B_MAX_REFS` 个。
//!
//! **预检**：冻结事务里调用 [`check_b`]。它按与 [`split_b`] 完全相同的规则排出分包方案（每条流的字节数可以精确算出，
//! 与真正序列化的字节数逐字节相同，测试守着），同时检查总大小（`B_MAX_REFS × OBJECT_MAX_PLAINTEXT`）、
//! 单条流放不放得进一个对象、对象数是否超过 `B_MAX_REFS`。三者任一不满足都是 REKEY_BOUNDARY_TOO_LARGE，
//! 发起方回滚、什么都不改；**预检成功就保证随后用同一份数据 `split_b` 一定成功**。B 只能完整写出，不截断。

use serde_json::{Map, Value, json};

use crate::Result;
use crate::crypto::sha256_hex;
use crate::desk::ids::StreamId;
use crate::desk::limits::{B_MAX_REFS, OBJECT_MAX_PLAINTEXT};
use crate::desk::manifest::{Cov, CovEntry, cov_json, parse_cov};
use crate::desk::wire::Obj;
use crate::error::{SyncError, SyncErrorCode as C};
use crate::jcs;

/// `{"cov":{},"k":"B","v":1}` 的长度。
const SHELL: usize = 24;

fn digits(n: u64) -> usize {
    n.checked_ilog10().map_or(1, |d| d as usize + 1)
}

/// 一条流在 B 里的字节数：`"<流 ID>":{"p":N}` 或 `"<流 ID>":{"p":N,"x":[a,b]}`（不含分隔的逗号）。
/// 带着读进来的未知字段时按 JCS 实算。
fn stream_size(e: &CovEntry) -> Result<usize> {
    let key = (StreamId::LEN + 2) + 1;
    if !e.extra.is_empty() {
        return Ok(key + jcs::to_vec(&e.to_json())?.len());
    }
    let mut n = key + "{\"p\":".len() + digits(e.p) + 1;
    if !e.x.is_empty() {
        n += ",\"x\":[]".len() + e.x.iter().map(|q| digits(*q)).sum::<usize>() + (e.x.len() - 1);
    }
    Ok(n)
}

/// B 的精确明文字节数（JCS，整份放在一个对象里时）。
pub fn b_size(cov: &Cov) -> Result<u64> {
    let mut body = 0usize;
    for e in cov.values() {
        body += stream_size(e)?;
    }
    Ok((SHELL + body + cov.len().saturating_sub(1)) as u64)
}

/// B 的上限：`B_MAX_REFS × OBJECT_MAX_PLAINTEXT` = 1 GiB。
pub const B_MAX_BYTES: u64 = (B_MAX_REFS * OBJECT_MAX_PLAINTEXT) as u64;

/// 分包方案里的一个对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BSlice {
    pub first: StreamId,
    pub last: StreamId,
    pub streams: usize,
    /// 这个对象的明文字节数。
    pub bytes: usize,
}

/// 分包方案：B 的总大小与各对象。空的 B 没有对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BLayout {
    pub total: u64,
    pub objects: Vec<BSlice>,
}

fn too_large(detail: String) -> SyncError {
    SyncError::with(C::RekeyBoundaryTooLarge, detail)
}

/// 按流 ID 升序、每个对象不超过 `max` 排出分包方案（生产用 [`check_b`]，`max = OBJECT_MAX_PLAINTEXT`）。
pub fn plan_b(cov: &Cov, max: usize) -> Result<BLayout> {
    let total = b_size(cov)?;
    if total > B_MAX_BYTES {
        return Err(too_large(format!("B 共 {total} 字节")));
    }
    let mut objects: Vec<BSlice> = Vec::new();
    for (s, e) in cov {
        let size = stream_size(e)?;
        if SHELL + size > max {
            return Err(too_large(format!("流 {s} 放不进一个对象")));
        }
        match objects.last_mut() {
            Some(last) if last.bytes + 1 + size <= max => {
                last.last = *s;
                last.streams += 1;
                last.bytes += 1 + size;
            }
            _ => objects.push(BSlice {
                first: *s,
                last: *s,
                streams: 1,
                bytes: SHELL + size,
            }),
        }
        if objects.len() > B_MAX_REFS {
            return Err(too_large(format!("超过 {B_MAX_REFS} 个对象")));
        }
    }
    Ok(BLayout { total, objects })
}

/// 冻结事务里的预检（见模块说明）。成功就保证 `split_b(cov, OBJECT_MAX_PLAINTEXT)` 成功。
pub fn check_b(cov: &Cov) -> Result<BLayout> {
    plan_b(cov, OBJECT_MAX_PLAINTEXT)
}

/// 一个 B 对象的 JCS 明文。
pub fn b_plaintext(cov: &Cov) -> Result<Vec<u8>> {
    jcs::to_vec(&json!({ "cov": cov_json(cov), "k": "B", "v": 1 }))
}

/// 切好的一个 B 对象：明文、SHA-256、首尾流 ID（清单 `rekey.parts[]` 的 `a` 以外的字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BObject {
    pub plaintext: Vec<u8>,
    pub h: String,
    pub first: StreamId,
    pub last: StreamId,
}

/// 按 [`plan_b`] 的方案把 B 切成对象。失败条件与 `plan_b` 相同。
pub fn split_b(cov: &Cov, max: usize) -> Result<Vec<BObject>> {
    let layout = plan_b(cov, max)?;
    let mut entries = cov.iter();
    layout
        .objects
        .iter()
        .map(|slice| {
            let group: Cov = entries
                .by_ref()
                .take(slice.streams)
                .map(|(s, e)| (*s, e.clone()))
                .collect();
            let plaintext = b_plaintext(&group)?;
            if plaintext.len() != slice.bytes {
                return Err(too_large("分包方案与序列化结果不符".into()));
            }
            Ok(BObject {
                h: sha256_hex(&plaintext),
                first: slice.first,
                last: slice.last,
                plaintext,
            })
        })
        .collect()
}

/// 解析一个 B 对象。
pub fn parse_b(value: &Value) -> Result<Cov> {
    let mut o = Obj::doc(value, "B")?;
    let cov: &Map<String, Value> = o.object("cov")?;
    parse_cov(cov)
}
