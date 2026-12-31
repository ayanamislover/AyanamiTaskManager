//! 参考模型的性质测试（规格 §8.6）。每条性质跑若干种子；失败时把种子缩到最少的步数，打印操作日志。
//!
//! 本 crate 覆盖 P1～P3、P5、P8、P9。生产应用器与模型的比对在 `atm-store` 的 `tests/sync_apply_model.rs`。

use atm_sync_model::applicable::{applicable, settle};
use atm_sync_model::generate::{Rng, World, generate};
use atm_sync_model::materialize::{effective_parents, materialize, ok, project};
use atm_sync_model::merge::{apply_tx, fold};
use atm_sync_model::{Raw, Rev, Tx, Unit};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const SEEDS: u64 = 40;
const STEPS: usize = 160;

/// 对每个种子检查 `prop`；失败时找出仍然失败的最少步数，打印种子与那段操作日志。
fn each_world(name: &str, prop: impl Fn(&World, u64) -> Result<(), String>) {
    for seed in 1..=SEEDS {
        let w = generate(seed, STEPS);
        if let Err(first) = prop(&w, seed) {
            let mut steps = STEPS;
            let mut why = first;
            for n in 1..STEPS {
                let small = generate(seed, n);
                if let Err(e) = prop(&small, seed) {
                    steps = n;
                    why = e;
                    break;
                }
            }
            let log = generate(seed, steps).log.join("\n  ");
            panic!("{name} 失败：seed {seed}，{steps} 步\n{why}\n  {log}");
        }
    }
}

/// 模拟一个接收方：按给定顺序收下事务，能应用就应用，暂存的每次有新应用后重试（§6.2 `apply_ready`）。
fn receive_in_order(txs: &[Tx]) -> Raw {
    let mut raw = Raw::default();
    let mut seen = BTreeSet::new();
    let mut pending: Vec<&Tx> = Vec::new();
    for tx in txs {
        if seen.insert(tx.key()) {
            pending.push(tx);
        }
        while let Some(at) = pending
            .iter()
            .position(|t| !atm_sync_model::applicable::blocked(t, &raw))
        {
            let t = pending.remove(at);
            apply_tx(&mut raw, t);
        }
    }
    raw
}

fn shuffled_with_duplicates(txs: &[Tx], seed: u64) -> Vec<Tx> {
    let mut rng = Rng::new(seed ^ 0xA5A5);
    let mut out: Vec<Tx> = txs.to_vec();
    for tx in txs {
        if rng.chance(30) {
            out.push(tx.clone());
        }
    }
    rng.shuffle(&mut out);
    out
}

#[test]
fn the_generator_exercises_every_kind_of_operation() {
    // 防止生成器空转：全部种子合起来，每种操作都出现过，且有并发（同一单元、同一 base 的两个版本来自不同机器）。
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut concurrent = 0;
    for seed in 1..=SEEDS {
        let w = generate(seed, STEPS);
        for line in &w.log {
            seen.insert(
                line.split(' ')
                    .skip(1)
                    .take_while(|p| !p.contains('='))
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
        let mut bases: BTreeMap<(Unit, Option<Rev>), BTreeSet<u16>> = BTreeMap::new();
        for tx in &w.txs {
            for op in &tx.ops {
                if let atm_sync_model::Op::Ver(v) = op {
                    bases
                        .entry((v.unit.clone(), v.base))
                        .or_default()
                        .insert(v.rev.site);
                }
            }
        }
        concurrent += bases.values().filter(|s| s.len() > 1).count();
    }
    for op in [
        "session",
        "objective",
        "create task",
        "status",
        "edit task",
        "checklist",
        "check",
        "link",
        "unlink",
        "progress",
        "activity",
        "request review",
        "submit review",
        "close session",
        "restart",
        "deliver",
    ] {
        assert!(seen.contains(op), "生成器从没做过「{op}」：{seen:?}");
    }
    assert!(concurrent > 20, "并发版本太少：{concurrent}");
}

#[test]
fn p1_any_order_and_any_duplication_converges() {
    each_world("P1", |w, seed| {
        let want = settle(&w.txs);
        for round in 0..3 {
            let order = shuffled_with_duplicates(&w.txs, seed * 7 + round);
            let got = receive_in_order(&order);
            if got != want {
                return Err(format!("第 {round} 种顺序的原始状态不同"));
            }
            if materialize(&got) != materialize(&want) {
                return Err(format!("第 {round} 种顺序的业务表不同"));
            }
        }
        Ok(())
    });
}

#[test]
fn p1_every_generated_transaction_is_eventually_applicable() {
    // 生成器的每台机器只引用自己看得到的单元，而创建它们的事务都已发出：全部交付后没有永久暂存。
    each_world("P1b", |w, _| {
        let keys = applicable(&w.txs);
        let all: BTreeSet<_> = w.txs.iter().map(Tx::key).collect();
        (keys == all)
            .then_some(())
            .ok_or_else(|| format!("{} 个事务永久暂存", all.len() - keys.len()))
    });
}

#[test]
fn p1_a_missing_creator_keeps_exactly_its_dependants_staged() {
    each_world("P1c", |w, seed| {
        // 拿掉一个建任务的事务：引用这个任务的事务（递归）都暂存，其余照常；与到达顺序无关。
        let Some(drop) = w.txs.iter().position(|tx| {
            tx.ops.iter().any(|op| op.unit().t == "wic")
                && tx.ops.iter().any(|op| op.unit().t == "wis")
        }) else {
            return Ok(());
        };
        let rest: Vec<Tx> = w
            .txs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != drop)
            .map(|(_, t)| t.clone())
            .collect();
        let want = settle(&rest);
        let got = receive_in_order(&shuffled_with_duplicates(&rest, seed));
        (got == want)
            .then_some(())
            .ok_or_else(|| "缺建任务事务时各顺序结果不同".to_owned())
    });
}

#[test]
fn p2_folding_twice_is_folding_once() {
    each_world("P2", |w, _| {
        let twice: Vec<&Tx> = w.txs.iter().chain(&w.txs).collect();
        (fold(twice) == fold(&w.txs))
            .then_some(())
            .ok_or_else(|| "fold(txs ++ txs) ≠ fold(txs)".to_owned())
    });
}

#[test]
fn p3_a_version_written_after_seeing_another_is_newer() {
    each_world("P3", |w, _| {
        w.causal_violations
            .is_empty()
            .then_some(())
            .ok_or_else(|| w.causal_violations.join("\n"))
    });
}

#[test]
fn p5_projection_reads_only_the_raw_state() {
    each_world("P5", |w, seed| {
        // 同一原始状态，不论由什么顺序得到，每个任务的投影相同（增量与全量的比对属于 WI-05 的生产实现）。
        let a = receive_in_order(&w.txs);
        let b = receive_in_order(&shuffled_with_duplicates(&w.txs, seed));
        for v in a.heads.values().filter(|v| v.unit.t == "wis") {
            let t = v.unit.id_str().unwrap_or_default();
            if project(&a, &t) != project(&b, &t) {
                return Err(format!("任务 {t} 的投影随顺序变化"));
            }
        }
        Ok(())
    });
}

fn s<'a>(m: &'a serde_json::Map<String, Value>, c: &str) -> Option<&'a str> {
    m.get(c).and_then(Value::as_str)
}

#[test]
fn p8_projection_introduces_no_illegal_combination() {
    each_world("P8", |w, _| {
        let raw = settle(&w.txs);
        for v in raw.heads.values().filter(|v| v.unit.t == "wis") {
            let t = v.unit.id_str().unwrap_or_default();
            let out = project(&raw, &t).unwrap_or_default();
            let status = s(&out, "status").unwrap_or("");
            let claim = s(&out, "claimed_by_session_id");
            let cks: Vec<String> = raw
                .heads
                .values()
                .filter(|k| {
                    k.unit.t == "ck" && k.mirror().is_some_and(|m| s(m, "work_item_id") == Some(&t))
                })
                .filter_map(|k| k.unit.id_str())
                .collect();
            if status == "DONE" && cks.iter().any(|k| !ok(&raw, k)) {
                return Err(format!("{t} DONE 但验收项不满足"));
            }
            if matches!(status, "DONE" | "CANCELLED") && claim.is_some() {
                return Err(format!("{t} 终态带领取"));
            }
            if let Some(sid) = claim
                && raw
                    .heads
                    .get(&Unit::of("ses", sid))
                    .and_then(|h| h.mirror())
                    .is_some_and(|m| s(m, "closed_at").is_some())
            {
                return Err(format!("{t} 领取指向已关闭会话"));
            }
        }
        Ok(())
    });
}

#[test]
fn p9_materialized_rows_satisfy_every_unique_constraint() {
    each_world("P9", |w, _| {
        let biz = materialize(&settle(&w.txs));
        let mut seen: BTreeSet<(String, String, String)> = BTreeSet::new();
        for ((table, _), row) in &biz {
            let unique: &[&str] = match table.as_str() {
                "review_requests" => &["review_work_item_id", "local_no"],
                "review_submissions" => &["request_id", "record_id", "local_no"],
                "work_items" | "obj" | "rec" => &["local_no"],
                _ => &[],
            };
            for c in unique {
                let v = row.get(*c).map(Value::to_string).unwrap_or_default();
                if !seen.insert((table.clone(), (*c).to_owned(), v.clone())) {
                    return Err(format!("{table}.{c} = {v} 重复"));
                }
            }
        }
        // 有效父子树无环。
        let parents = effective_parents(&settle(&w.txs));
        for start in parents.keys() {
            let mut at = Some(start.clone());
            let mut steps = 0;
            while let Some(cur) = at {
                steps += 1;
                if steps > parents.len() + 1 {
                    return Err(format!("有效父子树从 {start} 起有环"));
                }
                at = parents.get(&cur).cloned().flatten();
            }
        }
        Ok(())
    });
}
