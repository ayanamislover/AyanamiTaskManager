//! §8.4 物化与投影。
//!
//! ```text
//! eff_rr(raw, W)  = argmax_r { f ∈ facts(rr) | f.review_work_item_id = W }        // 生效请求
//! eff_rs(raw, R)  = argmax_r { f ∈ facts(rs) | f.request_id = R }                 // 生效提交
//! verdict(raw, K) = argmax_r { f ∈ facts(rs) | facts(rr)[f.request_id].parent_checklist_id = K }
//! stale(raw, K)   = verdict 存在 ∧ verdict.verdict = APPROVED ∧ rr(verdict).digest ≠ ck_digest(raw.heads[ck K])
//! ok(raw, K)      = (status = SKIPPED ∨ (status = DONE ∧ (¬evidence_required ∨ |evidence| > 0))) ∧ ¬stale(raw, K)
//! project(raw, T) = §6.5 第 ③ 步的三条规则，只读 raw
//! materialize(raw)= 业务表：每行由组合单元拼成；review_requests 只含 eff_rr，review_submissions 只含 eff_rs；
//!                   wis 换成 project(raw, T)
//! ```
//!
//! 进度（`computed_progress` 沿有效树全量计算）的公式属于 WI-05，模型这里只给出有效父子树
//! （[`effective_parents`]），不算进度。

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

use crate::types::{Body, Fact, Mirror, Raw, Rev, Unit};

/// 业务表：`(表, 行身份 JSON)` → 列。
pub type Business = BTreeMap<(String, String), Mirror>;

fn s<'a>(m: &'a Mirror, c: &str) -> Option<&'a str> {
    m.get(c).and_then(Value::as_str)
}

fn facts<'a>(raw: &'a Raw, t: &'a str) -> impl Iterator<Item = &'a Fact> + 'a {
    raw.facts.values().filter(move |f| f.unit.t == t)
}

fn argmax<'a>(it: impl Iterator<Item = &'a Fact>) -> Option<&'a Fact> {
    it.max_by_key(|f| f.r)
}

pub fn eff_rr<'a>(raw: &'a Raw, w: &str) -> Option<&'a Fact> {
    argmax(facts(raw, "rr").filter(|f| s(&f.row, "review_work_item_id") == Some(w)))
}

pub fn eff_rs<'a>(raw: &'a Raw, r: &str) -> Option<&'a Fact> {
    argmax(facts(raw, "rs").filter(|f| s(&f.row, "request_id") == Some(r)))
}

fn rr_of<'a>(raw: &'a Raw, rs: &Fact) -> Option<&'a Fact> {
    raw.facts.get(&Unit::of("rr", s(&rs.row, "request_id")?))
}

pub fn verdict<'a>(raw: &'a Raw, k: &str) -> Option<&'a Fact> {
    argmax(
        facts(raw, "rs").filter(|f| {
            rr_of(raw, f).is_some_and(|rr| s(&rr.row, "parent_checklist_id") == Some(k))
        }),
    )
}

/// 模型里的检查项内容摘要：只要求「内容相同 ⇔ 摘要相同」，不要求与生产的 SHA-256 逐字节相同。
pub fn ck_digest(ck: &Mirror) -> String {
    let get = |c: &str| ck.get(c).map(Value::to_string).unwrap_or_default();
    format!(
        "{}|{}|{}|{}",
        get("evidence_required"),
        get("kind"),
        get("title"),
        get("weight")
    )
}

fn head<'a>(raw: &'a Raw, t: &str, id: &str) -> Option<&'a Mirror> {
    raw.heads.get(&Unit::of(t, id)).and_then(|v| v.mirror())
}

pub fn stale(raw: &Raw, k: &str) -> bool {
    let Some(v) = verdict(raw, k) else {
        return false;
    };
    if s(&v.row, "verdict") != Some("APPROVED") {
        return false;
    }
    let digest = rr_of(raw, v).and_then(|rr| s(&rr.row, "parent_checklist_digest"));
    let current = head(raw, "ck", k).map(ck_digest);
    digest.map(str::to_owned) != current
}

pub fn ok(raw: &Raw, k: &str) -> bool {
    let Some(ck) = head(raw, "ck", k) else {
        return false;
    };
    let evidence = s(ck, "evidence_json")
        .and_then(|e| serde_json::from_str::<Vec<Value>>(e).ok())
        .map_or(0, |e| e.len());
    let required = ck.get("evidence_required").and_then(Value::as_i64) == Some(1);
    let status = s(ck, "status");
    let done = status == Some("SKIPPED") || (status == Some("DONE") && (!required || evidence > 0));
    done && !stale(raw, k)
}

fn checklist<'a>(raw: &'a Raw, t: &'a str) -> impl Iterator<Item = String> + 'a {
    raw.heads.values().filter_map(move |v| {
        (v.unit.t == "ck" && v.mirror().is_some_and(|m| s(m, "work_item_id") == Some(t)))
            .then(|| v.unit.id_str())
            .flatten()
    })
}

fn active_blocker(raw: &Raw, t: &str) -> bool {
    raw.heads.values().any(|v| {
        v.unit.t == "blk"
            && v.mirror().is_some_and(|m| {
                s(m, "work_item_id") == Some(t) && s(m, "status") == Some("ACTIVE")
            })
    })
}

/// §6.5 第 ③ 步：任务 `t` 的状态组投影（只读原始状态）。没有 `wis` 头时 `None`。
pub fn project(raw: &Raw, t: &str) -> Option<Mirror> {
    let raw_wis = head(raw, "wis", t)?;
    let mut out = raw_wis.clone();
    let status = s(raw_wis, "status").unwrap_or("");
    let claimed = s(raw_wis, "claimed_by_session_id").map(str::to_owned);
    let clear = |m: &mut Mirror| {
        m.insert("claimed_by_session_id".into(), Value::Null);
        m.insert("claim_lease_until".into(), Value::Null);
    };
    if status == "DONE" && (checklist(raw, t).any(|k| !ok(raw, &k)) || active_blocker(raw, t)) {
        out.insert("status".into(), "VERIFYING".into());
        out.insert("phase".into(), "VERIFYING".into());
        out.insert("completed_at".into(), Value::Null);
        clear(&mut out);
    } else if (status == "DONE" || status == "CANCELLED") && claimed.is_some() {
        clear(&mut out);
    } else if let Some(sid) = claimed
        && head(raw, "ses", &sid).is_some_and(|ses| s(ses, "closed_at").is_some())
    {
        if status == "CLAIMED" {
            out.insert("status".into(), "READY".into());
            out.insert("phase".into(), "READY".into());
            out.insert("assignee_agent_id".into(), Value::Null);
        }
        clear(&mut out);
    }
    Some(out)
}

/// §6.6 有效父子树：原始父指针图里每个环中 `wic` rev 最大的任务视为无父。返回任务 → 有效父。
pub fn effective_parents(raw: &Raw) -> BTreeMap<String, Option<String>> {
    let mut parent: BTreeMap<String, (Option<String>, Rev)> = BTreeMap::new();
    for v in raw.heads.values().filter(|v| v.unit.t == "wic") {
        if let (Some(id), Some(m)) = (v.unit.id_str(), v.mirror()) {
            parent.insert(id, (s(m, "parent_id").map(str::to_owned), v.rev));
        }
    }
    let mut cut: BTreeSet<String> = BTreeSet::new();
    for start in parent.keys() {
        // 沿父指针走；回到走过的点就是环，环上 rev 最大的断开。
        let mut path: Vec<String> = Vec::new();
        let mut at = Some(start.clone());
        while let Some(cur) = at {
            if let Some(i) = path.iter().position(|p| *p == cur) {
                let cycle = &path[i..];
                if !cycle.iter().any(|c| cut.contains(c)) {
                    let max = cycle.iter().max_by_key(|c| parent[*c].1).cloned();
                    cut.extend(max);
                }
                break;
            }
            if cut.contains(&cur) {
                break;
            }
            path.push(cur.clone());
            at = parent
                .get(&cur)
                .and_then(|(p, _)| p.clone())
                .filter(|p| parent.contains_key(p));
        }
    }
    parent
        .into_iter()
        .map(|(id, (p, _))| {
            let p = if cut.contains(&id) { None } else { p };
            (id, p)
        })
        .collect()
}

fn put(out: &mut Business, table: &str, id: &str, m: Mirror) {
    out.insert((table.to_owned(), id.to_owned()), m);
}

/// 业务表：每行由组合单元拼成；评审请求、提交只物化生效的；`wis` 换成投影。
pub fn materialize(raw: &Raw) -> Business {
    let mut out = Business::new();
    for v in raw.heads.values() {
        let Body::Img(m) = &v.body else { continue };
        let u = &v.unit;
        match u.t.as_str() {
            "wic" => {
                let id = u.id_str().unwrap_or_default();
                if head(raw, "wis", &id).is_none() {
                    continue;
                }
                let mut row = m.clone();
                row.extend(project(raw, &id).unwrap_or_default());
                if let Some(a) = raw.acts.get(&Unit::of("wia", &id)) {
                    row.extend(a.clone());
                }
                put(&mut out, "work_items", &u.id, row);
            }
            "ses" => {
                let mut row = m.clone();
                if let Some(x) = raw.heads.get(&Unit::new("sesx", &u.id_value())) {
                    row.extend(x.mirror().cloned().unwrap_or_default());
                }
                put(&mut out, "agent_sessions", &u.id, row);
            }
            "wis" | "sesx" | "rrn" | "rsn" => {}
            t => put(&mut out, t, &u.id, m.clone()),
        }
    }
    let mut reviews: BTreeSet<String> = BTreeSet::new();
    for f in facts(raw, "rr") {
        reviews.extend(s(&f.row, "review_work_item_id").map(str::to_owned));
    }
    for w in reviews {
        let Some(rr) = eff_rr(raw, &w) else { continue };
        let id = rr.unit.id_str().unwrap_or_default();
        let Some(no) = head(raw, "rrn", &id) else {
            continue;
        };
        let mut row = rr.row.clone();
        row.extend(no.clone());
        put(&mut out, "review_requests", &rr.unit.id, row);
        if let Some(rs) = eff_rs(raw, &id)
            && let Some(no) = head(raw, "rsn", &rs.unit.id_str().unwrap_or_default())
        {
            let mut row = rs.row.clone();
            row.extend(no.clone());
            put(&mut out, "review_submissions", &rs.unit.id, row);
        }
    }
    for f in raw.facts.values().filter(|f| f.unit.t == "pu") {
        put(&mut out, "pu", &f.unit.id, f.row.clone());
    }
    out
}
