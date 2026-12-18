//! §8.2 合并。
//!
//! ```text
//! apply_op(raw, v: Ver)  = raw.heads[v.unit] := max_by_rev(raw.heads[v.unit], v)
//! apply_op(raw, a: Act)  = ∀ c: raw.acts[a.unit][c] := max(raw.acts[a.unit][c], a.cols[c])
//! apply_op(raw, f: Fact) = raw.facts[f.unit] := raw.facts[f.unit] ?? f
//! apply_tx(raw, tx)      = fold(apply_op, raw, tx.ops); raw.events ∪= tx.ev
//! fold(txs)              = txs.fold(apply_tx, Raw::empty)
//! ```

use serde_json::Value;

use crate::types::{Op, Raw, Tx};

/// M 单元的列序：字符串按字典序，数字按数值，NULL 最小（§4「M」）。`a` 严格大于 `b` 时为真。
pub fn larger(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (_, Value::Null) => !a.is_null(),
        (Value::Null, _) => false,
        (Value::String(x), Value::String(y)) => x > y,
        (Value::Number(x), Value::Number(y)) => x.as_f64() > y.as_f64(),
        _ => false,
    }
}

pub fn apply_op(raw: &mut Raw, op: &Op) {
    match op {
        Op::Ver(v) => {
            // 相同 rev 保留先到的（§6.3：不同内容只可能是摘要碰撞）。
            if raw.heads.get(&v.unit).is_none_or(|h| v.rev > h.rev) {
                raw.heads.insert(v.unit.clone(), v.clone());
            }
        }
        Op::Act(a) => {
            let cols = raw.acts.entry(a.unit.clone()).or_default();
            for (c, x) in &a.cols {
                if cols.get(c).is_none_or(|old| larger(x, old)) {
                    cols.insert(c.clone(), x.clone());
                }
            }
        }
        Op::Fact(f) => {
            raw.facts.entry(f.unit.clone()).or_insert_with(|| f.clone());
        }
    }
}

pub fn apply_tx(raw: &mut Raw, tx: &Tx) {
    for op in &tx.ops {
        apply_op(raw, op);
    }
    raw.events.extend(tx.ev.iter().cloned());
}

pub fn fold<'a>(txs: impl IntoIterator<Item = &'a Tx>) -> Raw {
    let mut raw = Raw::default();
    for tx in txs {
        apply_tx(&mut raw, tx);
    }
    raw
}
