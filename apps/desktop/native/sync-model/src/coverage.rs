//! §8.5 覆盖、检查点与边界；§6.10 外置块读不到时的去向 `route`。
//!
//! ```text
//! covered(cov, s, q)      = s ∈ cov ∧ (q ≤ cov[s].p ∨ q ∈ cov[s].x)
//! superset(new, old, ret) = ∀ s ∈ old: (s ∈ new ∧ new[s].p ≥ old[s].p ∧ ∀ q ∈ old[s].x: covered(new, s, q)) ∨ s ∈ ret
//! Obs(raw)                = (raw.heads, raw.acts, raw.facts)
//! checkpoint(raw)         = Obs(raw)（历史部分只要求「T 之后、180 天内的不少」，模型不建）
//! rekey_state(B, D, own)  = materialize(fold(applicable({tx ∈ D | covered(B, tx.stream, tx.q)} ∪ own)))
//! ```

use std::collections::{BTreeMap, BTreeSet};

use crate::applicable::settle;
use crate::materialize::{Business, materialize};
use crate::merge::apply_op;
use crate::types::{Cov, Op, Raw, Rev, Stream, Tx, Unit};

pub fn covered(cov: &Cov, s: Stream, q: u64) -> bool {
    cov.get(&s).is_some_and(|e| q <= e.p || e.x.contains(&q))
}

pub fn superset(new: &Cov, old: &Cov, ret: &BTreeSet<Stream>) -> bool {
    old.iter().all(|(s, o)| {
        ret.contains(s)
            || new
                .get(s)
                .is_some_and(|n| n.p >= o.p && o.x.iter().all(|q| covered(new, *s, *q)))
    })
}

/// 当前数据（不含冲突、版本元数据、历史事件、events）。
pub fn obs(raw: &Raw) -> Raw {
    Raw {
        heads: raw.heads.clone(),
        acts: raw.acts.clone(),
        facts: raw.facts.clone(),
        events: BTreeSet::new(),
    }
}

/// 检查点的当前数据部分。
pub fn checkpoint(raw: &Raw) -> Raw {
    obs(raw)
}

/// 安装检查点：把它的每个头版本、活动时间、事实按 §6.3 合并进本机原始状态。
pub fn install(raw: &Raw, cp: &Raw) -> Raw {
    let mut out = raw.clone();
    for v in cp.heads.values() {
        apply_op(&mut out, &Op::Ver(v.clone()));
    }
    for (u, cols) in &cp.acts {
        apply_op(
            &mut out,
            &Op::Act(crate::types::Act {
                unit: u.clone(),
                cols: cols.clone(),
            }),
        );
    }
    for f in cp.facts.values() {
        apply_op(&mut out, &Op::Fact(f.clone()));
    }
    out
}

/// 换钥保留机器重建后的业务状态（P7）。
pub fn rekey_state(b: &Cov, d: &[Tx], own: &[Tx]) -> Business {
    let mut pick: Vec<Tx> = d
        .iter()
        .filter(|tx| covered(b, tx.stream, tx.q))
        .cloned()
        .collect();
    pick.extend(own.iter().cloned());
    materialize(&settle(&pick))
}

/// 一条记录里的一项（§6.10 `route` 的输入）。
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    L { unit: Unit, rev: Rev },
    A { unit: Unit },
    M,
    Ev { id: String, created_ms: i64 },
}

/// 记录的去向。`Apply` / `Staged` 里是项的下标：前者是要应用的（可读的全部项），后者是在等的缺失项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    SkipCovered,
    Apply(Vec<usize>),
    Staged(Vec<usize>),
}

/// `route` 读的本机状态。
#[derive(Clone, Copy)]
pub struct Local<'a> {
    pub raw: &'a Raw,
    pub cov: &'a Cov,
    pub ever_p: &'a BTreeMap<Stream, u64>,
    pub applied: &'a BTreeSet<(Stream, u64)>,
    /// `sync_history_events` 与 `sync_excluded_events` 里的事件。
    pub other_events: &'a BTreeSet<String>,
    /// N4 允许清理的界限 `max(T, 现在 − 180 天)`（毫秒）。
    pub floor_ms: i64,
}

/// 模型自己的 `owned`（不复用生产实现，P12）：L 看同一单元的头（含墓碑）是否不比它旧；A 看事实；事件看三张
/// 事件表或 N4 的历史省略规则。M 不外置。
fn owned(local: &Local<'_>, item: &Item) -> bool {
    match item {
        Item::L { unit, rev } => local.raw.heads.get(unit).is_some_and(|h| h.rev >= *rev),
        Item::A { unit } => local.raw.facts.contains_key(unit),
        Item::M => false,
        Item::Ev { id, created_ms } => {
            local.raw.events.contains(id)
                || local.other_events.contains(id)
                || *created_ms < local.floor_ms
        }
    }
}

/// §6.10 `route`：`missing[i]` 为真表示第 `i` 项是外置的且有块 404。
pub fn route(local: &Local<'_>, s: Stream, q: u64, items: &[Item], missing: &[bool]) -> Route {
    let skip = covered(local.cov, s, q)
        || local.ever_p.get(&s).is_some_and(|p| q <= *p)
        || local.applied.contains(&(s, q));
    if skip {
        return Route::SkipCovered;
    }
    let waiting: Vec<usize> = (0..items.len())
        .filter(|i| missing[*i] && !owned(local, &items[*i]))
        .collect();
    if !waiting.is_empty() {
        return Route::Staged(waiting);
    }
    Route::Apply((0..items.len()).filter(|i| !missing[*i]).collect())
}
