//! 同步单元的类型代码与合并方式（§4 表的「代码」「合并」两列）、单元键与摘要（§2.6、§2.7）。

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::Result;
use crate::encoding::to_hex;
use crate::error::{SyncError, SyncErrorCode as C};
use crate::jcs;

/// L = 取 rev 较大的整个镜像；M = 每列取最大；A = 只增集合（§4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    L,
    M,
    A,
}

/// §4 的全部单元：`(代码, 合并方式, 可编号)`。可编号的 L 单元在 op 与分区里带 `cr`（§2.5、§6.7）。
pub const UNIT_TYPES: &[(&str, Merge, bool)] = &[
    ("prj", Merge::L, false),
    ("obj", Merge::L, true),
    ("ms", Merge::L, true),
    ("wic", Merge::L, true),
    ("wis", Merge::L, false),
    ("wia", Merge::M, false),
    ("ck", Merge::L, false),
    ("rel", Merge::L, false),
    ("blk", Merge::L, true),
    ("pu", Merge::A, false),
    ("rr", Merge::A, false),
    ("rrn", Merge::L, true),
    ("rs", Merge::A, false),
    ("rsn", Merge::L, true),
    ("rec", Merge::L, true),
    ("agt", Merge::L, false),
    ("ses", Merge::L, false),
    ("sesx", Merge::L, false),
    ("ho", Merge::L, false),
    ("pup", Merge::L, false),
    ("kb", Merge::L, false),
    ("ack", Merge::A, false),
    ("ali", Merge::A, false),
];

/// 分区的伪类型（§5.10）。
pub const PSEUDO_TYPES: &[&str] = &["$conf", "$vers", "$hev"];

/// 单元类型的合并方式与是否可编号；不认识的代码 `None`。
pub fn unit_type(t: &str) -> Option<(Merge, bool)> {
    UNIT_TYPES
        .iter()
        .find(|(code, _, _)| *code == t)
        .map(|(_, m, n)| (*m, *n))
}

/// 单元身份：字符串（单列主键、知识 slug）或纯字符串数组（自然键，§2.7）。
pub fn check_unit_id(id: &Value) -> Result<()> {
    let ok = match id {
        Value::String(s) => !s.is_empty(),
        Value::Array(xs) => !xs.is_empty() && xs.iter().all(Value::is_string),
        _ => false,
    };
    ok.then_some(())
        .ok_or_else(|| SyncError::with(C::SchemaInvalid, "单元身份"))
}

/// 单元键 `t + "|" + JCS(id)`，例 `wis|"01J…"`、`rel|["01A…","01B…","BLOCKS"]`（§2.7）。
pub fn unit_key(t: &str, id: &Value) -> Result<String> {
    check_unit_id(id)?;
    Ok(format!("{t}|{}", jcs::to_string(id)?))
}

/// 单元摘要 `SHA-256(JCS({"t", "id", "d", "v"}))`，`mirror` 为 `None` 表示删除（`d = 1`、`v = null`）。
/// 不含 `base`、`cr`、`hlc`、`site`（§2.6）。
pub fn unit_digest(t: &str, id: &Value, mirror: Option<&Value>) -> Result<[u8; 32]> {
    check_unit_id(id)?;
    let doc = json!({
        "t": t,
        "id": id,
        "d": u8::from(mirror.is_none()),
        "v": mirror.cloned().unwrap_or(Value::Null),
    });
    Ok(Sha256::digest(jcs::to_vec(&doc)?).into())
}

/// 检查项内容摘要（评审绑定，§2.6）：64 位小写 hex。
pub fn ck_digest(evidence_required: i64, kind: &str, title: &str, weight: f64) -> Result<String> {
    let weight = serde_json::Number::from_f64(weight)
        .ok_or_else(|| SyncError::with(C::SchemaInvalid, "weight"))?;
    let doc = json!({
        "evidence_required": evidence_required,
        "kind": kind,
        "title": title,
        "weight": weight,
    });
    Ok(to_hex(&Sha256::digest(jcs::to_vec(&doc)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_is_unique_and_short() {
        for (i, (a, _, _)) in UNIT_TYPES.iter().enumerate() {
            assert!(!UNIT_TYPES[i + 1..].iter().any(|(b, _, _)| a == b), "{a}");
            assert!(a.len() <= 4 && a.bytes().all(|b| b.is_ascii_lowercase()));
        }
        assert_eq!(unit_type("wia"), Some((Merge::M, false)));
        assert_eq!(unit_type("rrn"), Some((Merge::L, true)));
        assert_eq!(unit_type("$conf"), None);
    }

    #[test]
    fn unit_keys() {
        assert_eq!(unit_key("wis", &json!("01J")).unwrap(), "wis|\"01J\"");
        assert_eq!(
            unit_key("rel", &json!(["01A", "01B", "BLOCKS"])).unwrap(),
            "rel|[\"01A\",\"01B\",\"BLOCKS\"]"
        );
        assert!(unit_key("wis", &json!(1)).is_err());
        assert!(unit_key("wis", &json!([])).is_err());
        assert!(unit_key("wis", &json!("")).is_err());
    }
}
