//! 生产应用器与参考模型的随机比对（WI-04 验收「与参考模型一致；乱序、重复、暂存用例」，规格 §8）。
//!
//! 模型的生成器给出 3 台机器的随机历史；把全部事务转成线上记录，按随机顺序、带重复、分几批交给一台全新的
//! 观察者机器的生产应用器。比较：原始状态（`sync_heads`、`sync_acts`、`sync_rows`、事件）与模型的
//! `fold(applicable(D))` 逐项相同；业务表里的行与模型的 `materialize` 一一对应（评审请求、提交只有生效的）。
//! 投影与进度（WI-05）不在这里比较。

mod apply_support;

use apply_support::{P, inbox, machine};
use atm_store::sync::apply::{self, Ctx, Incoming};
use atm_sync_model::applicable::settle;
use atm_sync_model::generate::{Rng, generate};
use atm_sync_model::materialize::materialize;
use atm_sync_model::{Body, Op as MOp, Raw, Rev as MRev, Tx};
use atm_sync_protocol::desk::ids::{Hlc, Inc, Rev, StreamId};
use atm_sync_protocol::desk::record::{Body as WBody, Op, OpKind, Row, TxRecord};
use atm_sync_protocol::jcs;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn rev(r: &MRev) -> Rev {
    Rev {
        hlc: Hlc(r.hlc),
        site: r.site,
        digest: r.digest,
    }
}

fn stream(tx: &Tx) -> String {
    StreamId {
        site: tx.stream.site,
        inc: Inc(tx.stream.inc),
    }
    .to_string()
}

/// 模型事务 → 线上记录（事件只有 ID，外壳取固定值）。
fn wire(tx: &Tx) -> TxRecord {
    let ops = tx
        .ops
        .iter()
        .map(|op| {
            let unit = op.unit();
            let kind = match op {
                MOp::Ver(v) => OpKind::L {
                    r: rev(&v.rev),
                    b: v.base.as_ref().map(rev),
                    cr: v.cr.as_ref().map(rev),
                    body: match &v.body {
                        Body::Img(m) => WBody::Mirror(m.clone()),
                        Body::Del => WBody::Deleted,
                    },
                },
                MOp::Act(a) => OpKind::M { m: a.cols.clone() },
                MOp::Fact(f) => OpKind::A {
                    r: rev(&f.r),
                    row: Row::Inline(f.row.clone()),
                },
            };
            Op {
                t: unit.t.clone(),
                id: unit.id_value(),
                kind,
                fw: false,
                extra: Map::new(),
            }
        })
        .collect();
    let ev = tx
        .ev
        .iter()
        .map(|id| {
            json!({"id": id, "type": "work.updated", "actor_type": "AGENT", "actor_id": "a", "session_id": null,
                   "aggregate_type": "PROJECT", "aggregate_id": "", "correlation_id": null, "payload": {},
                   "created_at": "2026-12-10T00:00:00.000Z", "op_id": null})
        })
        .collect();
    TxRecord {
        q: tx.q,
        hlc: Hlc(tx.hlc),
        ltx: tx.ltx.clone(),
        part: 0,
        parts: 1,
        ops,
        ev,
        crit: Vec::new(),
        pv: 1,
        extra: Map::new(),
    }
}

fn text(m: &Map<String, Value>) -> String {
    jcs::to_string(&Value::Object(m.clone())).unwrap()
}

type State = (
    BTreeMap<String, (String, bool, Option<String>)>,
    BTreeMap<String, String>,
    BTreeMap<String, (String, String)>,
    BTreeSet<String>,
);

fn model_state(raw: &Raw) -> State {
    let heads = raw
        .heads
        .values()
        .map(|v| {
            let m = match &v.body {
                Body::Img(m) => Some(text(m)),
                Body::Del => None,
            };
            (v.unit.key(), (rev(&v.rev).to_string(), m.is_none(), m))
        })
        .collect();
    let acts = raw.acts.iter().map(|(u, m)| (u.key(), text(m))).collect();
    let rows = raw
        .facts
        .values()
        .map(|f| (f.unit.key(), (rev(&f.r).to_string(), text(&f.row))))
        .collect();
    (heads, acts, rows, raw.events.clone())
}

fn stored_state(c: &Connection) -> State {
    let map2 = |sql: &str| -> BTreeMap<String, String> {
        c.prepare(sql)
            .unwrap()
            .query_map([P], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let heads = apply_support::heads(c);
    let acts = map2("SELECT unit_key, mirror_json FROM sync_acts WHERE project_id = ?1");
    let rows = c
        .prepare("SELECT unit_key, r, row_json FROM sync_rows WHERE project_id = ?1")
        .unwrap()
        .query_map([P], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let events = map2("SELECT id, id FROM events WHERE project_id = ?1")
        .into_keys()
        .collect();
    (heads, acts, rows, events)
}

/// 业务表里的行（`(表, 身份 JSON)`），名字与模型 `materialize` 的一致。
fn stored_rows(c: &Connection) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    for (name, sql) in [
        (
            "work_items",
            "SELECT json_quote(id) FROM work_items WHERE project_id = ?1",
        ),
        (
            "agent_sessions",
            "SELECT json_quote(id) FROM agent_sessions WHERE project_id = ?1",
        ),
        (
            "review_requests",
            "SELECT json_quote(id) FROM review_requests WHERE project_id = ?1",
        ),
        (
            "review_submissions",
            "SELECT json_quote(id) FROM review_submissions WHERE project_id = ?1",
        ),
        (
            "ck",
            "SELECT json_quote(id) FROM checklist_items WHERE project_id = ?1",
        ),
        (
            "obj",
            "SELECT json_quote(id) FROM objectives WHERE project_id = ?1",
        ),
        (
            "rec",
            "SELECT json_quote(id) FROM records WHERE project_id = ?1",
        ),
        (
            "agt",
            "SELECT json_quote(id) FROM agents WHERE project_id = ?1",
        ),
        (
            "pu",
            "SELECT json_quote(id) FROM progress_updates WHERE project_id = ?1",
        ),
        (
            "rel",
            "SELECT json_array(source_id, target_id, relation_type) FROM work_item_relations WHERE project_id = ?1",
        ),
    ] {
        let ids: Vec<String> = c
            .prepare(sql)
            .unwrap()
            .query_map([P], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        out.extend(ids.into_iter().map(|id| (name.to_owned(), id)));
    }
    out
}

/// 按随机顺序、带重复、分三批交付；每批之后 apply_ready（等基线的先暂存），最后时间推过 1 小时再整理一次。
fn feed(c: &mut Connection, txs: &[Tx], seed: u64) {
    let mut rng = Rng::new(seed);
    let mut order: Vec<&Tx> = txs.iter().collect();
    for tx in txs {
        if rng.chance(25) {
            order.push(tx);
        }
    }
    rng.shuffle(&mut order);
    let now = Ctx::now();
    for chunk in order.chunks(order.len().div_ceil(3).max(1)) {
        let t = c.transaction().unwrap();
        for tx in chunk {
            let inc = Incoming {
                rec: wire(tx),
                blocks: Vec::new(),
            };
            apply::receive(&t, P, &stream(tx), &inc, &now).unwrap();
        }
        t.commit().unwrap();
        apply::apply_ready(c, &now).unwrap();
    }
    apply::apply_ready(
        c,
        &Ctx {
            now_ms: now.now_ms + 3_600_001,
        },
    )
    .unwrap();
}

fn compare(c: &Connection, want: &Raw, seed: u64) {
    let (h, a, r, e) = stored_state(c);
    let (mh, ma, mr, me) = model_state(want);
    assert_eq!(h, mh, "seed {seed}：sync_heads 与模型不同");
    assert_eq!(a, ma, "seed {seed}：sync_acts 与模型不同");
    assert_eq!(r, mr, "seed {seed}：sync_rows 与模型不同");
    assert_eq!(e, me, "seed {seed}：事件与模型不同");
    let biz: BTreeSet<(String, String)> = materialize(want)
        .into_keys()
        .filter(|(t, _)| !matches!(t.as_str(), "ms" | "blk" | "ho" | "pup" | "sesx" | "prj"))
        .collect();
    assert_eq!(stored_rows(c), biz, "seed {seed}：业务行与模型的物化不同");
}

#[test]
fn the_applier_matches_the_reference_model_in_any_order_with_duplicates() {
    // 防止比对空转：全部种子合起来，每种业务行都比对到过，也有冲突。
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut conflicts = 0;
    for seed in 1..=16 {
        let w = generate(seed, 180);
        let mut obs = machine(&format!("model-{seed}"), 7);
        feed(&mut obs, &w.txs, seed);
        let staged: Vec<_> = inbox(&obs)
            .into_iter()
            .filter(|e| e.2 != "APPLIED")
            .collect();
        assert!(
            staged.is_empty(),
            "seed {seed}：全部交付后仍有暂存 {staged:?}"
        );
        compare(&obs, &settle(&w.txs), seed);
        seen.extend(stored_rows(&obs).into_iter().map(|r| r.0));
        conflicts += apply_support::count(&obs, "SELECT count(*) FROM sync_conflicts");
        // 应用器只写原始状态与业务表，不产生本机发出的东西。
        assert_eq!(
            apply_support::count(&obs, "SELECT count(*) FROM sync_outbox"),
            0
        );
    }
    for t in [
        "work_items",
        "agent_sessions",
        "review_requests",
        "review_submissions",
        "ck",
        "rec",
        "rel",
        "pu",
    ] {
        assert!(seen.contains(t), "没有比对到 {t}");
    }
    assert!(conflicts > 0, "没有比对到冲突");
}

#[test]
fn a_permanently_missing_transaction_leaves_exactly_the_model_s_staged_set() {
    let mut staged = 0;
    for seed in 21..=28 {
        let w = generate(seed, 180);
        // 拿掉一个建任务的事务：模型的不动点与生产的暂存集合应当相同。
        let Some(drop) = w
            .txs
            .iter()
            .position(|tx| tx.ops.iter().any(|op| op.unit().t == "wis"))
        else {
            continue;
        };
        let rest: Vec<Tx> = w
            .txs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != drop)
            .map(|(_, t)| t.clone())
            .collect();
        let mut obs = machine(&format!("model-drop-{seed}"), 7);
        feed(&mut obs, &rest, seed);
        compare(&obs, &settle(&rest), seed);
        staged += inbox(&obs).iter().filter(|e| e.2 == "STAGED").count();
        let applied: BTreeSet<(String, u64)> = atm_sync_model::applicable::applicable(&rest)
            .into_iter()
            .map(|(s, q)| {
                (
                    StreamId {
                        site: s.site,
                        inc: Inc(s.inc),
                    }
                    .to_string(),
                    q,
                )
            })
            .collect();
        let got: BTreeSet<(String, u64)> = inbox(&obs)
            .into_iter()
            .filter(|e| e.2 == "APPLIED")
            .map(|e| (e.0, u64::try_from(e.1).unwrap()))
            .collect();
        assert_eq!(
            got, applied,
            "seed {seed}：已应用集合与模型的可应用集合不同"
        );
    }
    assert!(staged > 0, "拿掉建任务的事务后没有任何暂存：用例空转");
}
