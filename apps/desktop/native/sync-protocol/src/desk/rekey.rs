//! B 对象（§5.12）：换钥发起方冻结时的已应用集合，按项目分别存成一组不可变对象 `<D'>/p/<P>/c/<A>`，
//! 明文是 JCS 的 `{"cov":{…同清单 cov…},"k":"B","v":1}`。一组对象按流 ID 升序切分，每个不超过
//! `OBJECT_MAX_PLAINTEXT`，最多 `B_MAX_REFS` 个。
//!
//! **预检**：B 的明文大小可以精确算出（[`b_size`]，与真正序列化的字节数逐字节相同，测试守着）；
//! 超过 `B_MAX_REFS × OBJECT_MAX_PLAINTEXT` 就是 REKEY_BOUNDARY_TOO_LARGE，发起方回滚、什么都不改。
//! **B 只能完整写出，不截断。**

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
fn stream_size(e: &CovEntry) -> usize {
    let mut n = (StreamId::LEN + 2) + 1 + "{\"p\":".len() + digits(e.p) + 1;
    if !e.x.is_empty() {
        n += ",\"x\":[]".len() + e.x.iter().map(|q| digits(*q)).sum::<usize>() + (e.x.len() - 1);
    }
    n
}

/// B 的精确明文字节数（JCS）。
pub fn b_size(cov: &Cov) -> u64 {
    let body: usize = cov.values().map(stream_size).sum();
    (SHELL + body + cov.len().saturating_sub(1)) as u64
}

/// B 的上限：`B_MAX_REFS × OBJECT_MAX_PLAINTEXT` = 1 GiB。
pub const B_MAX_BYTES: u64 = (B_MAX_REFS * OBJECT_MAX_PLAINTEXT) as u64;

/// 冻结事务里的预检。
pub fn check_b_size(cov: &Cov) -> Result<u64> {
    let size = b_size(cov);
    if size > B_MAX_BYTES {
        return Err(SyncError::with(
            C::RekeyBoundaryTooLarge,
            format!("{size} 字节"),
        ));
    }
    Ok(size)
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

/// 按流 ID 升序把 B 切成若干对象，每个不超过 `max`（生产用 `OBJECT_MAX_PLAINTEXT`）。空的 B 没有对象
/// （`rekey.parts` 为空）。对象数超过 `B_MAX_REFS`、或单条流本身就放不进一个对象，是 REKEY_BOUNDARY_TOO_LARGE。
pub fn split_b(cov: &Cov, max: usize) -> Result<Vec<BObject>> {
    check_b_size(cov)?;
    let too_large = || SyncError::new(C::RekeyBoundaryTooLarge);
    let mut groups: Vec<Cov> = Vec::new();
    let mut current = Cov::new();
    let mut size = SHELL;
    for (s, e) in cov {
        let add = stream_size(e) + usize::from(!current.is_empty());
        if SHELL + stream_size(e) > max {
            return Err(too_large());
        }
        if size + add > max {
            groups.push(std::mem::take(&mut current));
            size = SHELL;
            current.insert(*s, e.clone());
            size += stream_size(e);
        } else {
            current.insert(*s, e.clone());
            size += add;
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    if groups.len() > B_MAX_REFS {
        return Err(too_large());
    }
    groups
        .into_iter()
        .map(|g| {
            let plaintext = b_plaintext(&g)?;
            debug_assert_eq!(plaintext.len() as u64, b_size(&g));
            let (Some(first), Some(last)) = (g.keys().next(), g.keys().next_back()) else {
                return Err(too_large());
            };
            Ok(BObject {
                h: sha256_hex(&plaintext),
                first: *first,
                last: *last,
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
