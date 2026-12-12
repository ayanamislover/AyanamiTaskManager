//! §8.3 可应用集合（暂存的不动点）。
//!
//! ```text
//! refs(op)          = op 的镜像里按 §4 有数据库外键的引用（Del 与 Act 没有）
//! exists(raw, u)    = (u ∈ raw.heads 且 不是 Del) 或 u ∈ raw.facts
//! parts_ok(tx, raw) = tx 碰到的每个业务行，它的必需组合单元在 fold 后都存在（wic/wis、rr/rrn、rs/rsn、ses）
//! blocked(tx, raw)  = (∃ op ∈ tx, r ∈ refs(op): ¬exists(raw, r) 且 r 不是 tx 里某个 op 的单元)
//!                     或 ¬parts_ok(tx, apply_tx(raw, tx))
//! applicable(D)     = 最小的 S ⊆ D，使 ∀ tx ∈ D: ¬blocked(tx, fold(S)) ⇒ tx ∈ S
//! ```
//!
//! `exists` 与组合单元的存在都只增，所以 `applicable` 是单调算子的最小不动点，与到达顺序无关。
//! `LEVEL`、`BASELINE` 只推迟应用，`NUMBER` 不单调，都不进模型（§8.3 末段）。

use std::collections::{BTreeMap, BTreeSet};

use crate::merge::apply_tx;
use crate::types::{Body, Op, Raw, Stream, Tx, Unit};

/// 引用取自镜像的哪一列，或身份数组的哪一位（`rel`）。
#[derive(Clone, Copy, Debug)]
pub enum Ref {
    Col(&'static str),
    Id(usize),
}

/// §4 引用闭包表里**有数据库外键**的那些（`0001_schema_v1.sql` 的 `REFERENCES`）：`(单元, 引用, 目标单元)`。
/// `wic.created_by_*`、`wis.assignee_agent_id`、`wis.claimed_by_session_id`、`pu.session_id` 没有外键，不在这里。
pub const FK: &[(&str, Ref, &str)] = &[
    ("ms", Ref::Col("objective_id"), "obj"),
    ("wic", Ref::Col("parent_id"), "wic"),
    ("wic", Ref::Col("objective_id"), "obj"),
    ("wic", Ref::Col("milestone_id"), "ms"),
    ("wis", Ref::Col("duplicate_of_id"), "wic"),
    ("wis", Ref::Col("superseded_by_id"), "wic"),
    ("ck", Ref::Col("work_item_id"), "wic"),
    ("blk", Ref::Col("work_item_id"), "wic"),
    ("pu", Ref::Col("work_item_id"), "wic"),
    ("rel", Ref::Id(0), "wic"),
    ("rel", Ref::Id(1), "wic"),
    ("rr", Ref::Col("review_work_item_id"), "wic"),
    ("rr", Ref::Col("parent_work_item_id"), "wic"),
    ("rr", Ref::Col("parent_checklist_id"), "ck"),
    ("rr", Ref::Col("created_by_session_id"), "ses"),
    ("rs", Ref::Col("request_id"), "rr"),
    ("rs", Ref::Col("record_id"), "rec"),
    ("rs", Ref::Col("reviewer_session_id"), "ses"),
    ("rec", Ref::Col("supersedes_id"), "rec"),
    ("rec", Ref::Col("work_item_id"), "wic"),
    ("ses", Ref::Col("agent_id"), "agt"),
    ("sesx", Ref::Col("parent_session_id"), "ses"),
    ("sesx", Ref::Col("predecessor_session_id"), "ses"),
    ("sesx", Ref::Col("current_work_item_id"), "wic"),
    ("ho", Ref::Col("work_item_id"), "wic"),
    ("ho", Ref::Col("from_session_id"), "ses"),
    ("ho", Ref::Col("to_session_id"), "ses"),
    ("ho", Ref::Col("ack_by_session"), "ses"),
    ("ho", Ref::Col("to_agent_id"), "agt"),
    ("pup", Ref::Col("session_id"), "ses"),
];

/// 组合行：单元类型 → （业务表，新建这一行必需的组合单元）。不在这里的单元一个单元一行。
pub fn row_parts(t: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match t {
        "wic" | "wis" | "wia" => ("work_items", &["wic", "wis"]),
        "rr" | "rrn" => ("review_requests", &["rr", "rrn"]),
        "rs" | "rsn" => ("review_submissions", &["rs", "rsn"]),
        "ses" | "sesx" => ("agent_sessions", &["ses"]),
        _ => return None,
    })
}

/// op 的镜像里有外键的引用。
pub fn refs(op: &Op) -> Vec<Unit> {
    let (unit, cols) = match op {
        Op::Ver(v) => match &v.body {
            Body::Img(m) => (&v.unit, m),
            Body::Del => return Vec::new(),
        },
        Op::Fact(f) => (&f.unit, &f.row),
        Op::Act(_) => return Vec::new(),
    };
    let id = unit.id_value();
    FK.iter()
        .filter(|(t, _, _)| *t == unit.t)
        .filter_map(|(_, r, target)| {
            let v = match r {
                Ref::Col(c) => cols.get(*c),
                Ref::Id(i) => id.get(*i),
            }?;
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(|s| Unit::of(target, s))
        })
        .collect()
}

pub fn exists(raw: &Raw, u: &Unit) -> bool {
    raw.heads.get(u).is_some_and(|h| h.body != Body::Del) || raw.facts.contains_key(u)
}

/// tx 碰到的每个组合行在 `after` 里都有必需的组合单元。
pub fn parts_ok(tx: &Tx, after: &Raw) -> bool {
    tx.ops.iter().all(|op| {
        let u = op.unit();
        row_parts(&u.t).is_none_or(|(_, need)| {
            need.iter().all(|t| {
                exists(
                    after,
                    &Unit {
                        t: (*t).to_owned(),
                        id: u.id.clone(),
                    },
                )
            })
        })
    })
}

pub fn blocked(tx: &Tx, raw: &Raw) -> bool {
    let own: BTreeSet<&Unit> = tx.ops.iter().map(Op::unit).collect();
    let missing_fk = tx
        .ops
        .iter()
        .flat_map(refs)
        .any(|r| !exists(raw, &r) && !own.contains(&r));
    if missing_fk {
        return true;
    }
    let mut after = raw.clone();
    apply_tx(&mut after, tx);
    !parts_ok(tx, &after)
}

/// 最小不动点。重复交付的同一 `(stream, q)` 只算一次（先到的那份）。返回可应用的事务键。
pub fn applicable(d: &[Tx]) -> BTreeSet<(Stream, u64)> {
    let mut uniq: BTreeMap<(Stream, u64), &Tx> = BTreeMap::new();
    for tx in d {
        uniq.entry(tx.key()).or_insert(tx);
    }
    let mut s = BTreeSet::new();
    let mut raw = Raw::default();
    loop {
        let mut grew = false;
        for (k, tx) in &uniq {
            if !s.contains(k) && !blocked(tx, &raw) {
                apply_tx(&mut raw, tx);
                s.insert(*k);
                grew = true;
            }
        }
        if !grew {
            return s;
        }
    }
}

/// `fold(applicable(D))`：按键序折叠可应用的事务（与顺序无关，P1）。
pub fn settle(d: &[Tx]) -> Raw {
    let keys = applicable(d);
    let mut uniq: BTreeMap<(Stream, u64), &Tx> = BTreeMap::new();
    for tx in d {
        uniq.entry(tx.key()).or_insert(tx);
    }
    crate::merge::fold(
        uniq.into_iter()
            .filter(|(k, _)| keys.contains(k))
            .map(|(_, tx)| tx),
    )
}
