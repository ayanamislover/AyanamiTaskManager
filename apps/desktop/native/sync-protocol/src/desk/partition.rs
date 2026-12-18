//! 检查点分区 `<D>/p/<P>/c/<A>`（§5.10）：不可变，地址随机，内容由清单里的 `h`（明文 SHA-256）校验。
//!
//! - 一个分区只装一种东西：`t` 是单元类型（L → `heads`，M → `acts`，A → `rows`）或伪类型 `$conf` / `$vers` /
//!   `$hev`（对应 `conf` / `vers` / `hev`）。只写这一个数组；读取时其余数组缺省或为空都可以。
//! - 记录键：`heads` / `acts` / `rows` 用 `unit_key`，`$vers` 用 `unit_key + "#" + rev`，`$conf` 用冲突 ID，
//!   `$hev` 用事件 ID。分区里的记录按记录键排序。
//! - 外置：`heads` 的大镜像写 `o` + `h`（`v` 为 `null`），`rows` 的大事实写 `o` + `h`（没有 `a`），`$hev` 的大载荷在
//!   事件 `e` 里写 `payload: null` + `po` + `ph`。分区里的 `o` / `po` 一律是 `x/<A>` 块的 32 位 hex 地址，
//!   不引用事务记录的 `o/` 块（§6.8）；[`Partition::block_refs`] 汇总它们写进清单的 `parts[].o`。
//! - 明文用 JCS：同样的内容一定得到同样的字节与 `h`，发布时才能按 `h` 判断「与 base 同一分区相同 → 沿用」。
//! - 划分（[`plan`]）：从 `pre = ""` 开始，明文超过 `PARTITION_TARGET_BYTES` 就按「记录键的 SHA-256 hex」的下一位
//!   拆成子分区（没有记录的子分区不写），递归；`pre` 到 `PARTITION_MAX_PREFIX` 位仍超过目标就保持一个分区，
//!   只要求不超过 `OBJECT_MAX_PLAINTEXT`，超过是 CHECKPOINT_PARTITION_FULL。
//!   「小于目标 1/8 且 16 个兄弟都在时合并回父分区」要看上一代的划分，属于发布者（WI-07）。

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::Result;
use crate::crypto::sha256_hex;
use crate::desk::ids::is_object_address;
use crate::desk::limits::{OBJECT_MAX_PLAINTEXT, PARTITION_MAX_PREFIX, PARTITION_TARGET_BYTES};
use crate::desk::manifest::{PartRef, is_partition_prefix, is_partition_type};
use crate::desk::units::{Merge, unit_key, unit_type};
use crate::desk::wire::{Obj, bad};
use crate::encoding::to_hex;
use crate::error::{SyncError, SyncErrorCode as C};
use crate::jcs;

const ARRAYS: [&str; 6] = ["heads", "acts", "rows", "conf", "vers", "hev"];

/// 分区类型 `t` 对应的数组名。
pub fn array_for(t: &str) -> Option<&'static str> {
    Some(match t {
        "$conf" => "conf",
        "$vers" => "vers",
        "$hev" => "hev",
        _ => match unit_type(t)?.0 {
            Merge::L => "heads",
            Merge::M => "acts",
            Merge::A => "rows",
        },
    })
}

/// 一条记录的键（§5.10 R1-P1-10）。
pub fn record_key(t: &str, entry: &Value) -> Result<String> {
    let field = |k: &str| {
        entry
            .get(k)
            .and_then(Value::as_str)
            .ok_or_else(|| bad(format!("分区记录.{k}")))
    };
    match t {
        "$conf" => field("cid").map(str::to_owned),
        "$hev" => field("id").map(str::to_owned),
        "$vers" => Ok(format!("{}#{}", field("u")?, field("r")?)),
        _ => unit_key(t, entry.get("id").ok_or_else(|| bad("分区记录.id"))?),
    }
}

/// 分区记录键的 SHA-256 hex（拆分用）。
pub fn key_hash(key: &str) -> String {
    to_hex(&Sha256::digest(key.as_bytes()))
}

/// 解密后的分区。
#[derive(Debug, Clone, PartialEq)]
pub struct Partition {
    pub t: String,
    pub pre: String,
    /// `t` 对应数组里的记录。
    pub entries: Vec<Value>,
}

impl Partition {
    /// 解析并核对：每条记录的键都落在 `pre` 下、互不重复；其余数组缺省或为空。
    pub fn parse(value: &Value) -> Result<Partition> {
        let mut o = Obj::doc(value, "c")?;
        let t = o.pat("t", is_partition_type)?;
        let pre = o.pat("pre", is_partition_prefix)?;
        let mine = array_for(&t).ok_or_else(|| bad("c.t"))?;
        let mut entries = Vec::new();
        for name in ARRAYS {
            let Some(v) = o.opt(name) else { continue };
            let xs = v.as_array().ok_or_else(|| bad(format!("c.{name}")))?;
            if name == mine {
                entries = xs.clone();
            } else if !xs.is_empty() {
                return Err(bad(format!("分区 {t} 不能装 {name}")));
            }
        }
        let mut seen = BTreeSet::new();
        for e in &entries {
            if !e.is_object() {
                return Err(bad("分区记录"));
            }
            let key = record_key(&t, e)?;
            if !key_hash(&key).starts_with(&pre) || !seen.insert(key) {
                return Err(bad("分区记录键"));
            }
        }
        Ok(Partition { t, pre, entries })
    }

    /// JCS 明文。
    pub fn to_plaintext(&self) -> Result<Vec<u8>> {
        let name = array_for(&self.t).ok_or_else(|| bad("c.t"))?;
        let mut m = Map::new();
        m.insert("v".into(), json!(1));
        m.insert("k".into(), json!("c"));
        m.insert("t".into(), json!(self.t));
        m.insert("pre".into(), json!(self.pre));
        m.insert(name.into(), Value::Array(self.entries.clone()));
        jcs::to_vec(&Value::Object(m))
    }

    /// 这个分区引用的全部外置块地址（`heads[].o` 与 `hev[].e.po`），排序去重。
    pub fn block_refs(&self) -> Result<Vec<String>> {
        let mut out = BTreeSet::new();
        for e in &self.entries {
            let refs = match self.t.as_str() {
                "$hev" => e.get("e").and_then(|ev| ev.get("po")),
                _ => e.get("o"),
            };
            match refs {
                None | Some(Value::Null) => {}
                Some(Value::Array(xs)) => {
                    for a in xs {
                        let a = a
                            .as_str()
                            .filter(|a| is_object_address(a))
                            .ok_or_else(|| bad("分区块地址"))?;
                        out.insert(a.to_owned());
                    }
                }
                Some(_) => return Err(bad("分区块地址")),
            }
        }
        Ok(out.into_iter().collect())
    }
}

/// 划分好、待写出的一个分区。`a` 由调用方写出时取新地址（[`crate::desk::ids::new_object_address`]）。
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub partition: Partition,
    pub plaintext: Vec<u8>,
    /// 明文 SHA-256。
    pub h: String,
    pub o: Vec<String>,
}

impl Planned {
    /// 清单里的引用。
    pub fn part_ref(&self, a: &str) -> PartRef {
        PartRef {
            t: self.partition.t.clone(),
            pre: self.partition.pre.clone(),
            a: a.to_owned(),
            h: self.h.clone(),
            n: self.partition.entries.len() as u64,
            b: self.plaintext.len() as u64,
            o: self.o.clone(),
            extra: Map::new(),
        }
    }
}

/// 把类型 `t` 的全部记录划分成分区（按 `pre` 排序）。记录键重复是 SCHEMA_INVALID。
pub fn plan(t: &str, entries: Vec<Value>) -> Result<Vec<Planned>> {
    plan_with_target(t, entries, PARTITION_TARGET_BYTES, OBJECT_MAX_PLAINTEXT)
}

/// [`plan`]，目标与上限可调（测试用小数字验证拆分与出口）。
pub fn plan_with_target(
    t: &str,
    entries: Vec<Value>,
    target: usize,
    max: usize,
) -> Result<Vec<Planned>> {
    if array_for(t).is_none() {
        return Err(bad("c.t"));
    }
    let mut keyed = Vec::with_capacity(entries.len());
    for e in entries {
        let key = record_key(t, &e)?;
        keyed.push((key_hash(&key), key, e));
    }
    keyed.sort_by(|a, b| a.1.cmp(&b.1));
    if keyed.windows(2).any(|w| w[0].1 == w[1].1) {
        return Err(bad("分区记录键重复"));
    }
    let mut out = Vec::new();
    split(t, String::new(), keyed, target, max, &mut out)?;
    out.sort_by(|a, b| a.partition.pre.cmp(&b.partition.pre));
    Ok(out)
}

type Keyed = (String, String, Value);

fn split(
    t: &str,
    pre: String,
    keyed: Vec<Keyed>,
    target: usize,
    max: usize,
    out: &mut Vec<Planned>,
) -> Result<()> {
    let partition = Partition {
        t: t.to_owned(),
        pre: pre.clone(),
        entries: keyed.iter().map(|k| k.2.clone()).collect(),
    };
    let plaintext = partition.to_plaintext()?;
    if plaintext.len() > target && pre.len() < PARTITION_MAX_PREFIX {
        let mut children: Vec<Vec<Keyed>> = (0..16).map(|_| Vec::new()).collect();
        for k in keyed {
            let digit = k.0.as_bytes()[pre.len()];
            let idx = (digit as char).to_digit(16).unwrap_or(0) as usize;
            children[idx].push(k);
        }
        for (i, child) in children.into_iter().enumerate() {
            if !child.is_empty() {
                split(t, format!("{pre}{i:x}"), child, target, max, out)?;
            }
        }
        return Ok(());
    }
    if plaintext.len() > max {
        return Err(SyncError::with(
            C::CheckpointPartitionFull,
            format!("{t} 前缀 {pre} 的分区 {} 字节", plaintext.len()),
        ));
    }
    let o = partition.block_refs()?;
    out.push(Planned {
        h: sha256_hex(&plaintext),
        o,
        partition,
        plaintext,
    });
    Ok(())
}
