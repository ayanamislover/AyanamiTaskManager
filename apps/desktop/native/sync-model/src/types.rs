//! §8.1 的类型。
//!
//! ```text
//! Rev   = (hlc: u64, site: u16, digest: [u8; 32])                      // 全序，§2.5
//! Unit  = (t: UnitType, id: Json)
//! Ver   = { unit, rev, base, cr, body: Img(Map<Col, Value>) | Del }    // L
//! Act   = { unit, cols: Map<Col, Value> }                              // M
//! Fact  = { unit, r: Rev, row: Map<Col, Value> }                       // A
//! Tx    = { stream: (site, inc), q, hlc, ltx, ops, ev: [EventId] }
//! Raw   = { heads, acts, facts, events }
//! Cov   = Map<Stream, (p, x)>
//! ```

use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// 一行的列值。
pub type Mirror = Map<String, Value>;

/// 版本号：字段顺序即比较顺序（hlc、site、digest），与 §2.5 的三元组数值序相同。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rev {
    pub hlc: u64,
    pub site: u16,
    pub digest: [u8; 32],
}

/// 单元：类型代码与身份。身份存成 JSON 文本（字符串或纯字符串数组的紧凑写法），好排序、好做键。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Unit {
    pub t: String,
    pub id: String,
}

impl Unit {
    pub fn new(t: &str, id: &Value) -> Unit {
        Unit {
            t: t.to_owned(),
            id: id.to_string(),
        }
    }

    /// 单列主键的单元。
    pub fn of(t: &str, id: &str) -> Unit {
        Unit::new(t, &Value::String(id.to_owned()))
    }

    /// 身份的 JSON 值。
    pub fn id_value(&self) -> Value {
        serde_json::from_str(&self.id).unwrap_or(Value::Null)
    }

    /// 单列主键时的字符串身份。
    pub fn id_str(&self) -> Option<String> {
        self.id_value().as_str().map(str::to_owned)
    }

    /// 单元键 `t|id`（§2.7）。
    pub fn key(&self) -> String {
        format!("{}|{}", self.t, self.id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Img(Mirror),
    Del,
}

/// L 单元的一个版本。
#[derive(Clone, Debug, PartialEq)]
pub struct Ver {
    pub unit: Unit,
    pub rev: Rev,
    pub base: Option<Rev>,
    pub cr: Option<Rev>,
    pub body: Body,
}

impl Ver {
    pub fn mirror(&self) -> Option<&Mirror> {
        match &self.body {
            Body::Img(m) => Some(m),
            Body::Del => None,
        }
    }
}

/// M 单元（活动时间）的一次写入：非空的列。
#[derive(Clone, Debug, PartialEq)]
pub struct Act {
    pub unit: Unit,
    pub cols: Mirror,
}

/// A 单元的事实：创建它的 rev 与整行，之后不变。
#[derive(Clone, Debug, PartialEq)]
pub struct Fact {
    pub unit: Unit,
    pub r: Rev,
    pub row: Mirror,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Ver(Ver),
    Act(Act),
    Fact(Fact),
}

impl Op {
    pub fn unit(&self) -> &Unit {
        match self {
            Op::Ver(v) => &v.unit,
            Op::Act(a) => &a.unit,
            Op::Fact(f) => &f.unit,
        }
    }
}

/// 流 = （机器号, 化身）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Stream {
    pub site: u16,
    pub inc: u64,
}

/// 一个事务记录（只属于一个项目）。
#[derive(Clone, Debug, PartialEq)]
pub struct Tx {
    pub stream: Stream,
    pub q: u64,
    pub hlc: u64,
    pub ltx: String,
    pub ops: Vec<Op>,
    /// 事件 ID（写入方首次提交时的 ULID，§6.2）。
    pub ev: Vec<String>,
}

impl Tx {
    pub fn key(&self) -> (Stream, u64) {
        (self.stream, self.q)
    }
}

/// 原始状态。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Raw {
    pub heads: BTreeMap<Unit, Ver>,
    pub acts: BTreeMap<Unit, Mirror>,
    pub facts: BTreeMap<Unit, Fact>,
    pub events: BTreeSet<String>,
}

/// 合并方式（§4「合并」列，模型里独立写一遍）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    L,
    M,
    A,
}

/// 单元类型的合并方式与是否可编号。不认识的类型 `None`。
pub fn kind(t: &str) -> Option<(Kind, bool)> {
    Some(match t {
        "obj" | "ms" | "wic" | "blk" | "rec" | "rrn" | "rsn" => (Kind::L, true),
        "prj" | "wis" | "ck" | "rel" | "agt" | "ses" | "sesx" | "ho" | "pup" | "kb" => {
            (Kind::L, false)
        }
        "wia" => (Kind::M, false),
        "pu" | "rr" | "rs" | "ack" | "ali" => (Kind::A, false),
        _ => return None,
    })
}

/// 覆盖向量的一项：前缀 `p` 与例外 `x`。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CovEntry {
    pub p: u64,
    pub x: BTreeSet<u64>,
}

pub type Cov = BTreeMap<Stream, CovEntry>;
