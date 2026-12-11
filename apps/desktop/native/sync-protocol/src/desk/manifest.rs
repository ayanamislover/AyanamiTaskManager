//! 检查点清单 `<D>/p/<P>/cm`（知识库 `<D>/kb/cm`，§5.7）：可变、**单片**、严格 CAS。
//!
//! 这里是格式与两个只看格式的判断（`covered`、`superset`，§6.8、§8.5）；安装判断、发布、流退休属于连接器。
//! 明文超过 `MUTABLE_MAX_PLAINTEXT` 时拒绝发布（CHECKPOINT_MANIFEST_FULL）；超过 `MUTABLE_SOFT_PLAINTEXT`
//! 时 [`Manifest::is_soft_full`] 提示下一次检查点优先做流退休。
//!
//! 同版本下不认识的字段在**每一层**都保留（顶层、`cov` 的每条流、`parts[]`、`policy`、`rekey` 与
//! `rekey.parts[]`），重写时原样带回（§5 开头）。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::Result;
use crate::desk::ids::{StreamId, check_site, is_object_address, is_sha256_hex};
use crate::desk::limits::{
    B_MAX_REFS, MUTABLE_MAX_PLAINTEXT, MUTABLE_SOFT_PLAINTEXT, PARTITION_MAX_PREFIX,
};
use crate::desk::units::{PSEUDO_TYPES, unit_type};
use crate::desk::wire::{Obj, bad, compact, uint, with_rest};
use crate::error::{SyncError, SyncErrorCode as C};
use crate::keys::is_space_id;

/// 一条流的覆盖：前缀 `p` 加例外 `x`（`x` 里的值严格大于 `p`、升序、不重复）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CovEntry {
    pub p: u64,
    pub x: BTreeSet<u64>,
    pub extra: Map<String, Value>,
}

impl CovEntry {
    pub fn prefix(p: u64) -> CovEntry {
        CovEntry {
            p,
            ..CovEntry::default()
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("p".into(), json!(self.p));
        if !self.x.is_empty() {
            m.insert("x".into(), json!(self.x.iter().collect::<Vec<_>>()));
        }
        with_rest(m, &self.extra)
    }
}

/// 覆盖集合。
pub type Cov = BTreeMap<StreamId, CovEntry>;

/// `covered(cov, s, q) = s ∈ cov ∧ (q ≤ cov[s].p ∨ q ∈ cov[s].x)`。不在 `cov` 里的流一律未覆盖。
pub fn covered(cov: &Cov, s: StreamId, q: u64) -> bool {
    cov.get(&s).is_some_and(|e| q <= e.p || e.x.contains(&q))
}

/// §8.5 `superset(new, old, ret)`：`old` 里的每条流要么被 `new` 完整覆盖，要么在 `ret`（这一代退休的）里。
pub fn superset(new: &Cov, old: &Cov, ret: &BTreeSet<StreamId>) -> bool {
    old.iter().all(|(s, o)| {
        ret.contains(s)
            || new
                .get(s)
                .is_some_and(|n| n.p >= o.p && o.x.iter().all(|q| covered(new, *s, *q)))
    })
}

pub(crate) fn parse_cov(map: &Map<String, Value>) -> Result<Cov> {
    let mut cov = Cov::new();
    for (s, entry) in map {
        let mut o = Obj::of(entry, "cov")?;
        let p = o.uint("p")?;
        let mut x = BTreeSet::new();
        if let Some(raw) = o.opt("x") {
            let mut prev = p;
            for q in raw.as_array().ok_or_else(|| bad("cov.x"))? {
                let q = uint(q).ok_or_else(|| bad("cov.x"))?;
                if q <= prev {
                    return Err(bad("cov.x 要严格大于 p、升序、不重复"));
                }
                prev = q;
                x.insert(q);
            }
        }
        let extra = o.rest();
        cov.insert(StreamId::parse(s)?, CovEntry { p, x, extra });
    }
    Ok(cov)
}

pub(crate) fn cov_json(cov: &Cov) -> Value {
    let m: Map<String, Value> = cov
        .iter()
        .map(|(s, e)| (s.to_string(), e.to_json()))
        .collect();
    Value::Object(m)
}

/// 分区引用（§5.10）：`t` 单元类型或伪类型，`pre` hex 前缀，`a` 地址，`h` 明文 SHA-256，`n` 条目数，`b` 明文字节数，
/// `o` 它引用的全部外置块地址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartRef {
    pub t: String,
    pub pre: String,
    pub a: String,
    pub h: String,
    pub n: u64,
    pub b: u64,
    pub o: Vec<String>,
    pub extra: Map<String, Value>,
}

/// 分区的类型：§4 的单元代码或 `$conf`、`$vers`、`$hev`。
pub fn is_partition_type(t: &str) -> bool {
    unit_type(t).is_some() || PSEUDO_TYPES.contains(&t)
}

/// 分区前缀：0～`PARTITION_MAX_PREFIX` 位小写 hex。
pub fn is_partition_prefix(pre: &str) -> bool {
    pre.len() <= PARTITION_MAX_PREFIX
        && pre
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl PartRef {
    fn parse(value: &Value) -> Result<PartRef> {
        let mut o = Obj::of(value, "cm.parts[]")?;
        let o_list = o
            .array("o")?
            .iter()
            .map(|a| {
                a.as_str()
                    .filter(|a| is_object_address(a))
                    .map(str::to_owned)
                    .ok_or_else(|| bad("cm.parts[].o"))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(PartRef {
            t: o.pat("t", is_partition_type)?,
            pre: o.pat("pre", is_partition_prefix)?,
            a: o.pat("a", is_object_address)?,
            h: o.pat("h", is_sha256_hex)?,
            n: o.uint("n")?,
            b: o.uint("b")?,
            o: o_list,
            extra: o.rest(),
        })
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("t".into(), json!(self.t));
        m.insert("pre".into(), json!(self.pre));
        m.insert("a".into(), json!(self.a));
        m.insert("h".into(), json!(self.h));
        m.insert("n".into(), json!(self.n));
        m.insert("b".into(), json!(self.b));
        m.insert("o".into(), json!(self.o));
        with_rest(m, &self.extra)
    }
}

/// 按 `(t, pre)` 排序且两两不重叠（同一 `t` 里一个前缀不得是另一个的前缀）。
pub fn parts_well_formed(parts: &[PartRef]) -> bool {
    parts
        .windows(2)
        .all(|w| (&w[0].t, &w[0].pre) < (&w[1].t, &w[1].pre))
        && parts.iter().enumerate().all(|(i, a)| {
            parts[i + 1..]
                .iter()
                .all(|b| a.t != b.t || !(b.pre.starts_with(&a.pre) || a.pre.starts_with(&b.pre)))
        })
}

/// 范围策略与策略世代（ADR §8，N6）。知识库的清单没有。
#[derive(Debug, Clone, PartialEq)]
pub struct Policy {
    pub generation: u64,
    pub records: bool,
    pub sessions: bool,
    pub extra: Map<String, Value>,
}

/// B 对象的一个引用（§5.12）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BRef {
    pub a: String,
    pub h: String,
    pub first: StreamId,
    pub last: StreamId,
    pub extra: Map<String, Value>,
}

/// 换钥后新空间清单里的 `rekey`（§5.12）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RekeyRef {
    pub from: String,
    pub revoked: u16,
    pub parts: Vec<BRef>,
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub generation: u64,
    /// 最近一次从 `cov` 删掉流的那一代，`0 ≤ rg ≤ gen`（`generation` 即线上的 `gen`）。
    pub rg: u64,
    pub level: u32,
    pub by: u16,
    pub at: String,
    pub cov: Cov,
    pub parts: Vec<PartRef>,
    /// 项目有，知识库没有。
    pub policy: Option<Policy>,
    /// 历史清理水位（Unix 毫秒，线上字段名 `T`）。
    pub t_floor: u64,
    /// 各编号段已用的最大 `n`：site → 计数器名 → n。
    pub max_no: BTreeMap<u16, BTreeMap<String, u64>>,
    pub rekey: Option<RekeyRef>,
    pub extra: Map<String, Value>,
}

impl Manifest {
    /// `kb` 为真时是知识库的清单（不许有 `policy`），否则是项目的（必须有）。
    pub fn parse(value: &Value, kb: bool) -> Result<Manifest> {
        let mut o = Obj::doc(value, "cm")?;
        let generation = o.uint("gen")?;
        let rg = o.uint("rg")?;
        let level = u32::try_from(o.uint("level")?).map_err(|_| bad("cm.level"))?;
        let by = check_site(o.uint("by")?)?;
        let at = o.text("at", 1, 64)?;
        let cov = parse_cov(o.object("cov")?)?;
        let parts = o
            .array("parts")?
            .iter()
            .map(PartRef::parse)
            .collect::<Result<Vec<_>>>()?;
        let policy = o.opt("policy").map(parse_policy).transpose()?;
        let t_floor = o.uint("T")?;
        let mut max_no = BTreeMap::new();
        for (site, counters) in o.object("maxNo")? {
            let canonical =
                site == "0" || (!site.starts_with('0') && site.bytes().all(|b| b.is_ascii_digit()));
            let site = site
                .parse::<u64>()
                .ok()
                .filter(|_| canonical)
                .ok_or_else(|| bad("cm.maxNo"))?;
            let mut per = BTreeMap::new();
            for (name, n) in counters.as_object().ok_or_else(|| bad("cm.maxNo"))? {
                per.insert(name.clone(), uint(n).ok_or_else(|| bad("cm.maxNo"))?);
            }
            max_no.insert(check_site(site)?, per);
        }
        let rekey = match o.get("rekey")? {
            Value::Null => None,
            v => Some(parse_rekey(v)?),
        };
        let m = Manifest {
            generation,
            rg,
            level,
            by,
            at,
            cov,
            parts,
            policy,
            t_floor,
            max_no,
            rekey,
            extra: o.rest(),
        };
        if m.rg > m.generation
            || level < 1
            || !parts_well_formed(&m.parts)
            || m.policy.is_some() == kb
        {
            return Err(bad("cm"));
        }
        Ok(m)
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("v".into(), json!(1));
        m.insert("k".into(), json!("cm"));
        m.insert("gen".into(), json!(self.generation));
        m.insert("rg".into(), json!(self.rg));
        m.insert("level".into(), json!(self.level));
        m.insert("by".into(), json!(self.by));
        m.insert("at".into(), json!(self.at));
        m.insert("cov".into(), cov_json(&self.cov));
        m.insert(
            "parts".into(),
            Value::Array(self.parts.iter().map(PartRef::to_json).collect()),
        );
        if let Some(p) = &self.policy {
            let mut pm = Map::new();
            pm.insert("gen".into(), json!(p.generation));
            pm.insert("records".into(), json!(p.records));
            pm.insert("sessions".into(), json!(p.sessions));
            m.insert("policy".into(), with_rest(pm, &p.extra));
        }
        m.insert("T".into(), json!(self.t_floor));
        let max_no: Map<String, Value> = self
            .max_no
            .iter()
            .map(|(s, c)| (s.to_string(), json!(c)))
            .collect();
        m.insert("maxNo".into(), Value::Object(max_no));
        m.insert(
            "rekey".into(),
            self.rekey.as_ref().map_or(Value::Null, rekey_json),
        );
        with_rest(m, &self.extra)
    }

    /// 明文。超过 `MUTABLE_MAX_PLAINTEXT` 是 CHECKPOINT_MANIFEST_FULL（不发布这一代；本机写入不受影响）。
    pub fn to_plaintext(&self) -> Result<Vec<u8>> {
        if self.rg > self.generation || !parts_well_formed(&self.parts) {
            return Err(bad("cm"));
        }
        let bytes = compact(&self.to_json())?;
        if bytes.len() > MUTABLE_MAX_PLAINTEXT {
            return Err(SyncError::with(
                C::CheckpointManifestFull,
                format!("{} 字节", bytes.len()),
            ));
        }
        Ok(bytes)
    }

    /// 明文超过 `MUTABLE_SOFT_PLAINTEXT`：下一次检查点优先做流退休（§6.9）。
    pub fn is_soft_full(plaintext: &[u8]) -> bool {
        plaintext.len() > MUTABLE_SOFT_PLAINTEXT
    }
}

fn parse_policy(v: &Value) -> Result<Policy> {
    let mut o = Obj::of(v, "cm.policy")?;
    Ok(Policy {
        generation: o.uint("gen")?,
        records: o.bool("records")?,
        sessions: o.bool("sessions")?,
        extra: o.rest(),
    })
}

fn parse_rekey(v: &Value) -> Result<RekeyRef> {
    let mut o = Obj::of(v, "cm.rekey")?;
    let from = o.pat("from", is_space_id)?;
    let revoked = check_site(o.uint("revoked")?)?;
    let raw = o.array("parts")?;
    if raw.len() > B_MAX_REFS {
        return Err(bad("cm.rekey.parts"));
    }
    let parts = raw
        .iter()
        .map(|p| {
            let mut po = Obj::of(p, "cm.rekey.parts[]")?;
            Ok(BRef {
                a: po.pat("a", is_object_address)?,
                h: po.pat("h", is_sha256_hex)?,
                first: StreamId::parse(po.str("first")?)?,
                last: StreamId::parse(po.str("last")?)?,
                extra: po.rest(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let ordered =
        parts.iter().all(|p| p.first <= p.last) && parts.windows(2).all(|w| w[0].last < w[1].first);
    if !ordered {
        return Err(bad("cm.rekey.parts"));
    }
    Ok(RekeyRef {
        from,
        revoked,
        parts,
        extra: o.rest(),
    })
}

fn rekey_json(r: &RekeyRef) -> Value {
    let parts: Vec<Value> = r
        .parts
        .iter()
        .map(|p| {
            let mut m = Map::new();
            m.insert("a".into(), json!(p.a));
            m.insert("h".into(), json!(p.h));
            m.insert("first".into(), json!(p.first.to_string()));
            m.insert("last".into(), json!(p.last.to_string()));
            with_rest(m, &p.extra)
        })
        .collect();
    let mut m = Map::new();
    m.insert("from".into(), json!(r.from));
    m.insert("revoked".into(), json!(r.revoked));
    m.insert("parts".into(), Value::Array(parts));
    with_rest(m, &r.extra)
}
