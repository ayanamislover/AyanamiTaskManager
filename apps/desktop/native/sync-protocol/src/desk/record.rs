//! 事务记录与批、段（§5.8、§5.9）。
//!
//! - 一条记录只属于一个项目（或知识库），序列化后不超过 `RECORD_MAX`；拆分在 flush 时决定（WI-03），这里只核对。
//! - op 的形状由单元的合并方式决定：**L** 有 `r`、`b`（可编号的另有 `cr`），镜像在 `v`，或删除 `d: 1`，或大镜像
//!   `o` + `h`；**M** 只有 `m`；**A** 有 `r`，事实整行在 `a`，或外置为 `o` + `h`（与 L 的大镜像同一写法，
//!   `a` 与 `o`/`h` 互斥）。补发的 op 另带 `fw: 1`。
//! - 批 `b/<stream>/<q0>` 与段 `g/<stream>/<q0>-<q1>` 不可变（CAS 0），`txs` 是同一条流里 `q` 连续的一段，
//!   整体明文不超过 `OBJECT_MAX_PLAINTEXT`。[`pack`] 逐条加入、按序列化后的实际字节数判断，放不下就另起一个。
//!
//! 事务记录里大镜像块的引用 `o` 是**块序号 `k` 的数组**：块的地址 `o/<stream>/<q0>-<k>` 由所属记录的
//! `(stream, q)` 与 `k` 决定（§2.8、§5.11），不另写地址。事件的 `po` 同理。`k` 在整条记录内按出现顺序
//! （先 op、后事件）跨镜像与事件载荷连续分配，从 0 起（[`BlockNumbers`]）；它与块明文里的 `i`
//! （一份镜像或载荷内从 0 起的序号，`blob`）不是一回事。

use serde_json::{Map, Value, json};

use crate::Result;
use crate::desk::ids::{Hlc, Rev, StreamId, check_q, is_ltx, is_sha256_hex};
use crate::desk::limits::{OBJECT_MAX_PLAINTEXT, RECORD_MAX};
use crate::desk::units::{Merge, check_unit_id, unit_type};
use crate::desk::wire::{Obj, bad, compact, uint, with_rest};
use crate::error::{SyncError, SyncErrorCode as C};

/// L op 的正文。
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    /// 内联镜像（对象）。
    Mirror(Map<String, Value>),
    /// 删除（墓碑，`d: 1`）。
    Deleted,
    /// 外置的大镜像：块序号与整份 JCS 文本的 SHA-256。
    External { blocks: Vec<u32>, h: String },
}

/// A op 的正文：整行内联在 `a`，或外置（块序号与整行 JCS 文本的 SHA-256）。
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Inline(Map<String, Value>),
    External { blocks: Vec<u32>, h: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum OpKind {
    L {
        r: Rev,
        b: Option<Rev>,
        cr: Option<Rev>,
        body: Body,
    },
    M {
        m: Map<String, Value>,
    },
    A {
        r: Rev,
        row: Row,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Op {
    pub t: String,
    pub id: Value,
    pub kind: OpKind,
    /// 补发（§6.1.4）；不进摘要。
    pub fw: bool,
    pub extra: Map<String, Value>,
}

fn blocks_of(v: &Value) -> Result<Vec<u32>> {
    let xs = v
        .as_array()
        .filter(|xs| !xs.is_empty())
        .ok_or_else(|| bad("o"))?;
    xs.iter()
        .map(|k| {
            uint(k)
                .and_then(|k| u32::try_from(k).ok())
                .ok_or_else(|| bad("o"))
        })
        .collect()
}

impl Op {
    pub fn parse(value: &Value) -> Result<Op> {
        let mut o = Obj::of(value, "op")?;
        let t = o.str("t")?.to_owned();
        let (merge, numbered) = unit_type(&t).ok_or_else(|| bad(format!("op.t {t}")))?;
        let id = o.get("id")?.clone();
        check_unit_id(&id)?;
        let kind = match merge {
            Merge::L => {
                let r = o.rev("r")?;
                let b = o.rev_or_null("b")?;
                let cr = match o.opt("cr") {
                    None => None,
                    Some(_) => Some(o.rev("cr")?),
                };
                if cr.is_some() != numbered {
                    return Err(bad(format!("op.cr {t}")));
                }
                let (v, d, ext, h) = (o.opt("v"), o.opt("d"), o.opt("o"), o.opt("h"));
                let body = match (v, d, ext, h) {
                    (Some(Value::Object(m)), None, None, None) => Body::Mirror(m.clone()),
                    (None, Some(d), None, None) if uint(d) == Some(1) => Body::Deleted,
                    (None, None, Some(ext), Some(Value::String(h))) if is_sha256_hex(h) => {
                        Body::External {
                            blocks: blocks_of(ext)?,
                            h: h.clone(),
                        }
                    }
                    _ => return Err(bad(format!("op 正文 {t}"))),
                };
                OpKind::L { r, b, cr, body }
            }
            Merge::M => OpKind::M {
                m: o.object("m")?.clone(),
            },
            Merge::A => {
                let r = o.rev("r")?;
                let row = match (o.opt("a"), o.opt("o"), o.opt("h")) {
                    (Some(Value::Object(a)), None, None) => Row::Inline(a.clone()),
                    (None, Some(ext), Some(Value::String(h))) if is_sha256_hex(h) => {
                        Row::External {
                            blocks: blocks_of(ext)?,
                            h: h.clone(),
                        }
                    }
                    _ => return Err(bad(format!("op 正文 {t}"))),
                };
                OpKind::A { r, row }
            }
        };
        let fw = match o.opt("fw") {
            None => false,
            Some(v) if uint(v) == Some(1) => true,
            Some(_) => return Err(bad("op.fw")),
        };
        Ok(Op {
            t,
            id,
            kind,
            fw,
            extra: o.rest(),
        })
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("t".into(), json!(self.t));
        m.insert("id".into(), self.id.clone());
        match &self.kind {
            OpKind::L { r, b, cr, body } => {
                m.insert("r".into(), json!(r.to_string()));
                m.insert("b".into(), b.map_or(Value::Null, |b| json!(b.to_string())));
                if let Some(cr) = cr {
                    m.insert("cr".into(), json!(cr.to_string()));
                }
                match body {
                    Body::Mirror(v) => {
                        m.insert("v".into(), Value::Object(v.clone()));
                    }
                    Body::Deleted => {
                        m.insert("d".into(), json!(1));
                    }
                    Body::External { blocks, h } => {
                        m.insert("o".into(), json!(blocks));
                        m.insert("h".into(), json!(h));
                    }
                }
            }
            OpKind::M { m: cols } => {
                m.insert("m".into(), Value::Object(cols.clone()));
            }
            OpKind::A { r, row } => {
                m.insert("r".into(), json!(r.to_string()));
                match row {
                    Row::Inline(a) => {
                        m.insert("a".into(), Value::Object(a.clone()));
                    }
                    Row::External { blocks, h } => {
                        m.insert("o".into(), json!(blocks));
                        m.insert("h".into(), json!(h));
                    }
                }
            }
        }
        if self.fw {
            m.insert("fw".into(), json!(1));
        }
        with_rest(m, &self.extra)
    }
}

/// 一条记录里外置块的序号 `k`：镜像与事件载荷按写进记录的顺序连续编号，从 0 起。
#[derive(Debug, Default)]
pub struct BlockNumbers {
    next: u32,
}

impl BlockNumbers {
    /// 给一份切成 `chunks` 块的镜像或载荷分配序号。
    pub fn take(&mut self, chunks: usize) -> Result<Vec<u32>> {
        let n = u32::try_from(chunks).map_err(|_| bad("块数"))?;
        let end = self.next.checked_add(n).ok_or_else(|| bad("块数"))?;
        let out = (self.next..end).collect();
        self.next = end;
        Ok(out)
    }
}

/// 事件：`events` 行的线上形状。只核对 `id`、`type` 与外置载荷的写法（`payload: null` + `po` + `ph`），其余原样。
fn check_event(ev: &Value) -> Result<()> {
    let mut o = Obj::of(ev, "ev")?;
    o.text("id", 1, 128)?;
    o.text("type", 1, 128)?;
    match (o.get("payload")?, o.opt("po"), o.opt("ph")) {
        (Value::Null, Some(po), Some(Value::String(ph))) if is_sha256_hex(ph) => {
            blocks_of(po).map(|_| ())
        }
        (_, None, None) => Ok(()),
        _ => Err(bad("ev 的外置载荷")),
    }
}

/// 一条事务记录。
#[derive(Debug, Clone, PartialEq)]
pub struct TxRecord {
    pub q: u64,
    pub hlc: Hlc,
    pub ltx: String,
    pub part: u32,
    pub parts: u32,
    pub ops: Vec<Op>,
    pub ev: Vec<Value>,
    pub crit: Vec<String>,
    /// 写入方写这个事务时的空间协议等级。
    pub pv: u32,
    pub extra: Map<String, Value>,
}

impl TxRecord {
    pub fn parse(value: &Value) -> Result<TxRecord> {
        let mut o = Obj::of(value, "tx")?;
        let q = check_q(o.uint("q")?)?;
        let hlc = Hlc::parse(o.str("hlc")?)?;
        let ltx = o.pat("ltx", is_ltx)?;
        let part = u32::try_from(o.uint("part")?).map_err(|_| bad("tx.part"))?;
        let parts = u32::try_from(o.uint("parts")?).map_err(|_| bad("tx.parts"))?;
        if part >= parts {
            return Err(bad("tx.part"));
        }
        let ops = o
            .array("ops")?
            .iter()
            .map(Op::parse)
            .collect::<Result<Vec<_>>>()?;
        let ev = o.array("ev")?.clone();
        ev.iter().try_for_each(check_event)?;
        let crit = o
            .array("crit")?
            .iter()
            .map(|c| {
                c.as_str()
                    .filter(|c| !c.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| bad("tx.crit"))
            })
            .collect::<Result<Vec<_>>>()?;
        let pv = u32::try_from(o.uint("pv")?)
            .ok()
            .filter(|pv| *pv >= 1)
            .ok_or_else(|| bad("tx.pv"))?;
        Ok(TxRecord {
            q,
            hlc,
            ltx,
            part,
            parts,
            ops,
            ev,
            crit,
            pv,
            extra: o.rest(),
        })
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("q".into(), json!(self.q));
        m.insert("hlc".into(), json!(self.hlc.to_string()));
        m.insert("ltx".into(), json!(self.ltx));
        m.insert("part".into(), json!(self.part));
        m.insert("parts".into(), json!(self.parts));
        m.insert(
            "ops".into(),
            Value::Array(self.ops.iter().map(Op::to_json).collect()),
        );
        m.insert("ev".into(), Value::Array(self.ev.clone()));
        m.insert("crit".into(), json!(self.crit));
        m.insert("pv".into(), json!(self.pv));
        with_rest(m, &self.extra)
    }

    /// 序列化后的字节；超过 `RECORD_MAX` 是 OBJECT_TOO_LARGE（flush 应该已经拆开了）。
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let bytes = compact(&self.to_json())?;
        if bytes.len() > RECORD_MAX {
            return Err(SyncError::with(C::ObjectTooLarge, "事务记录"));
        }
        Ok(bytes)
    }
}

/// 批（`b`）或段（`g`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    Batch,
    Segment,
}

impl LogKind {
    fn code(self) -> &'static str {
        match self {
            LogKind::Batch => "b",
            LogKind::Segment => "g",
        }
    }
}

/// 一个批或段。
#[derive(Debug, Clone, PartialEq)]
pub struct Log {
    pub kind: LogKind,
    pub stream: StreamId,
    pub from: u64,
    pub to: u64,
    pub txs: Vec<TxRecord>,
    pub extra: Map<String, Value>,
}

impl Log {
    /// `kind` 是这个键上应有的种类（`b/` 下的读成批，`g/` 下的读成段）。
    pub fn parse(value: &Value, kind: LogKind) -> Result<Log> {
        let mut o = Obj::doc(value, kind.code())?;
        let stream = StreamId::parse(o.str("s")?)?;
        let from = check_q(o.uint("from")?)?;
        let to = check_q(o.uint("to")?)?;
        let txs = o
            .array("txs")?
            .iter()
            .map(TxRecord::parse)
            .collect::<Result<Vec<_>>>()?;
        let contiguous = !txs.is_empty()
            && txs.first().map(|t| t.q) == Some(from)
            && txs.last().map(|t| t.q) == Some(to)
            && txs.windows(2).all(|w| w[1].q == w[0].q + 1);
        if !contiguous {
            return Err(bad("txs 要覆盖 from..to 且 q 连续"));
        }
        Ok(Log {
            kind,
            stream,
            from,
            to,
            txs,
            extra: o.rest(),
        })
    }

    fn shell(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("v".into(), json!(1));
        m.insert("k".into(), json!(self.kind.code()));
        m.insert("s".into(), json!(self.stream.to_string()));
        m.insert("from".into(), json!(self.from));
        m.insert("to".into(), json!(self.to));
        m
    }

    pub fn to_json(&self) -> Value {
        let mut m = self.shell();
        m.insert(
            "txs".into(),
            Value::Array(self.txs.iter().map(TxRecord::to_json).collect()),
        );
        with_rest(m, &self.extra)
    }

    /// 明文；超过 `OBJECT_MAX_PLAINTEXT` 是 OBJECT_TOO_LARGE。
    pub fn to_plaintext(&self) -> Result<Vec<u8>> {
        let bytes = compact(&self.to_json())?;
        if bytes.len() > OBJECT_MAX_PLAINTEXT {
            return Err(SyncError::new(C::ObjectTooLarge));
        }
        Ok(bytes)
    }
}

/// 把同一条流里 `q` 连续的记录按顺序装进批或段：逐条加入，按序列化后的整体字节数判断，超过
/// `min(target, OBJECT_MAX_PLAINTEXT)` 就另起一个（批的 `target` 用 `OBJECT_MAX_PLAINTEXT`，段用
/// `SEGMENT_TARGET_BYTES`）。一条记录不超过 `RECORD_MAX`，外壳不超过 200 字节，所以单条总能装下。
pub fn pack(
    kind: LogKind,
    stream: StreamId,
    records: Vec<TxRecord>,
    target: usize,
) -> Result<Vec<(Log, Vec<u8>)>> {
    if records.windows(2).any(|w| w[1].q != w[0].q + 1) {
        return Err(bad("记录的 q 不连续"));
    }
    let limit = target.min(OBJECT_MAX_PLAINTEXT);
    let mut out = Vec::new();
    let mut current: Vec<(TxRecord, usize)> = Vec::new();
    let mut body = 0usize;
    for rec in records {
        let len = rec.to_bytes()?.len();
        let candidate = shell_len(
            kind,
            stream,
            current.first().map_or(rec.q, |r| r.0.q),
            rec.q,
        )? + body
            + len
            + current.len(); // 逗号
        if !current.is_empty() && candidate > limit {
            out.push(finish(kind, stream, std::mem::take(&mut current))?);
            body = 0;
        }
        body += len;
        current.push((rec, len));
    }
    if !current.is_empty() {
        out.push(finish(kind, stream, current)?);
    }
    Ok(out)
}

/// `{"v":1,"k":"b","s":"…","from":…,"to":…,"txs":[]}` 的字节数。
fn shell_len(kind: LogKind, stream: StreamId, from: u64, to: u64) -> Result<usize> {
    let log = Log {
        kind,
        stream,
        from,
        to,
        txs: Vec::new(),
        extra: Map::new(),
    };
    Ok(compact(&log.to_json())?.len())
}

fn finish(kind: LogKind, stream: StreamId, recs: Vec<(TxRecord, usize)>) -> Result<(Log, Vec<u8>)> {
    let txs: Vec<TxRecord> = recs.into_iter().map(|(r, _)| r).collect();
    let (from, to) = (txs[0].q, txs[txs.len() - 1].q);
    let log = Log {
        kind,
        stream,
        from,
        to,
        txs,
        extra: Map::new(),
    };
    let bytes = log.to_plaintext()?;
    Ok((log, bytes))
}
