//! 带种子的生成器（§8.6 末尾）：3 台机器随机操作——离线段（不交付）、重启换化身、建任务、改状态与内容、
//! 改父指针与权重、检查项、加删依赖边、进度、活动时间、评审请求与提交（含并发同一 REVIEW 任务）、会话关闭，
//! 以及随机子集、随机顺序的交付。每台机器只按它看得到的原始状态写（`b` 取本机头版本），HLC 按 §2.3.1 分配与吸收。
//!
//! 编号按各自的段分配（§2.10），不会相撞；相撞与改号由生产用例单独覆盖（§8.3：NUMBER 不进不动点）。
//! 生成的镜像列与生产的复制列一致、取值满足业务表的 NOT NULL 与 CHECK，好让同一批事务原样喂给生产应用器比对。
//! 不加依赖：随机数是 xorshift64*，摘要是 FNV（模型只要求「内容不同 ⇒ 摘要不同」的概率意义）。

use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

use crate::applicable::blocked;
use crate::materialize::ck_digest;
use crate::merge::apply_tx;
use crate::types::{Act, Body, Fact, Mirror, Op, Raw, Rev, Stream, Tx, Unit, Ver, kind};

/// xorshift64*。
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next_u64() % n }
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> Option<&'a T> {
        if xs.is_empty() {
            None
        } else {
            xs.get(self.below(xs.len() as u64) as usize)
        }
    }

    pub fn shuffle<T>(&mut self, xs: &mut [T]) {
        for i in (1..xs.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            xs.swap(i, j);
        }
    }
}

fn fnv(bytes: &[u8], salt: u64) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ salt;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 模型的单元摘要（§2.6 的输入，摘要函数换成 FNV）。
pub fn digest(unit: &Unit, mirror: Option<&Mirror>) -> [u8; 32] {
    let text = json!({"t": unit.t, "id": unit.id_value(), "d": u8::from(mirror.is_none()),
                      "v": mirror.cloned().map_or(Value::Null, Value::Object)})
    .to_string();
    let mut out = [0u8; 32];
    for (i, chunk) in out.chunks_mut(8).enumerate() {
        chunk.copy_from_slice(&fnv(text.as_bytes(), i as u64).to_be_bytes());
    }
    out
}

/// 时间串（只要求格式合法、大致随时间增大）。
pub fn iso(ms: u64) -> String {
    let s = ms / 1000;
    format!(
        "2026-12-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        1 + (s / 86_400) % 28,
        (s / 3600) % 24,
        (s / 60) % 60,
        s % 60,
        ms % 1000
    )
}

fn m(pairs: &[(&str, Value)]) -> Mirror {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

/// 一台机器。
pub struct Machine {
    pub site: u16,
    pub inc: u64,
    q: u64,
    pub hlc: u64,
    skew_ms: i64,
    /// 本机已应用的事务折叠出的原始状态。
    pub raw: Raw,
    /// 收到、还在暂存的事务。
    pending: Vec<Tx>,
    seen: BTreeSet<(Stream, u64)>,
    serial: u64,
    session: Option<String>,
    sessions: u64,
}

/// 生成结果。
pub struct World {
    /// 全部发出的事务（按发出顺序）。
    pub txs: Vec<Tx>,
    pub machines: Vec<Machine>,
    /// 操作日志（失败时打印）。
    pub log: Vec<String>,
    /// P3（因果）的违例：机器看过版本 v 后写的同单元版本 w 不大于 v。
    pub causal_violations: Vec<String>,
}

pub const HOME: u16 = 0;

impl Machine {
    fn new(site: u16, rng: &mut Rng) -> Machine {
        Machine {
            site,
            inc: rng.next_u64(),
            q: 0,
            hlc: 0,
            skew_ms: rng.below(120_000) as i64 - 60_000,
            raw: Raw::default(),
            pending: Vec::new(),
            seen: BTreeSet::new(),
            serial: 0,
            session: None,
            sessions: 0,
        }
    }

    fn stream(&self) -> Stream {
        Stream {
            site: self.site,
            inc: self.inc,
        }
    }

    fn fresh(&mut self, prefix: &str) -> String {
        self.serial += 1;
        format!("{prefix}{}.{}", self.site, self.serial)
    }

    /// 本段下一个编号（§2.10）：原机器用 `n`，机器 `s` 用 `(s + 1) × 1e6 + n`。
    fn number(&mut self) -> i64 {
        self.serial += 1;
        let n = self.serial as i64;
        if self.site == HOME {
            n
        } else {
            (i64::from(self.site) + 1) * 1_000_000 + n
        }
    }

    fn agent(&self) -> String {
        format!("A{}", self.site)
    }

    fn head(&self, t: &str, id: &str) -> Option<&Ver> {
        self.raw.heads.get(&Unit::of(t, id))
    }

    fn mirror(&self, t: &str, id: &str) -> Option<Mirror> {
        self.head(t, id).and_then(|v| v.mirror().cloned())
    }

    fn ids(&self, t: &str) -> Vec<String> {
        self.raw
            .heads
            .values()
            .filter(|v| v.unit.t == t && v.mirror().is_some())
            .filter_map(|v| v.unit.id_str())
            .collect()
    }

    /// 本机能看到的完整任务（有 wic 与 wis）。
    fn tasks(&self) -> Vec<String> {
        self.ids("wic")
            .into_iter()
            .filter(|id| self.head("wis", id).is_some())
            .collect()
    }
}

/// 一个事务的草稿：按 §2.3.1 在开始时分配 HLC。
struct Draft {
    hlc: u64,
    ops: Vec<Op>,
}

impl Draft {
    fn ver(&mut self, mc: &Machine, w: &mut World, t: &str, id: &Value, body: Option<Mirror>) {
        let unit = Unit::new(t, id);
        let head = mc.raw.heads.get(&unit);
        let rev = Rev {
            hlc: self.hlc,
            site: mc.site,
            digest: digest(&unit, body.as_ref()),
        };
        if let Some(h) = head
            && rev <= h.rev
        {
            w.causal_violations.push(format!(
                "{} 写 {} 不大于已见 {:?}",
                mc.site,
                unit.key(),
                h.rev
            ));
        }
        let numbered = kind(t).is_some_and(|(_, n)| n);
        let cr = head.and_then(|h| h.cr).or(numbered.then_some(rev));
        self.ops.push(Op::Ver(Ver {
            unit,
            rev,
            base: head.map(|h| h.rev),
            cr,
            body: body.map_or(Body::Del, Body::Img),
        }));
    }

    fn fact(&mut self, mc: &Machine, t: &str, id: &str, row: Mirror) {
        let unit = Unit::of(t, id);
        let r = Rev {
            hlc: self.hlc,
            site: mc.site,
            digest: digest(&unit, Some(&row)),
        };
        self.ops.push(Op::Fact(Fact { unit, r, row }));
    }
}

fn now_ms(clock: u64, mc: &Machine) -> u64 {
    (clock as i64 + mc.skew_ms).max(1) as u64
}

/// 机器 `i` 写一个本机事务；前提不满足时什么都不写。
fn write(w: &mut World, i: usize, rng: &mut Rng, clock: u64) {
    let mc = &w.machines[i];
    let phys = now_ms(clock, mc);
    let hlc = (mc.hlc + 1).max(phys << 16);
    let at = Value::String(iso(phys));
    let mut d = Draft {
        hlc,
        ops: Vec::new(),
    };
    let mut mc = std::mem::replace(&mut w.machines[i], Machine::new(0, &mut Rng::new(0)));
    let tasks = mc.tasks();
    let label;
    if mc.session.is_none() {
        // 先有 Agent 与会话（评审请求、提交都引用会话）。
        mc.sessions += 1;
        let sid = format!("S{}.{}", mc.site, mc.sessions);
        let agent = mc.agent();
        d.ver(
            &mc,
            w,
            "agt",
            &json!(agent),
            Some(m(&[
                ("display_name", json!(agent)),
                ("client_kind", json!("cli")),
                ("capabilities_json", json!("[]")),
                ("created_at", at.clone()),
            ])),
        );
        d.ver(
            &mc,
            w,
            "ses",
            &json!(sid),
            Some(m(&[
                ("agent_id", json!(agent)),
                ("role", json!("PRIMARY")),
                ("origin_site", json!(mc.site)),
                ("started_at", at.clone()),
                ("closed_at", Value::Null),
            ])),
        );
        mc.session = Some(sid);
        label = "session";
    } else if mc.head("obj", "OBJ").is_none() {
        if mc.site != HOME {
            w.machines[i] = mc;
            return;
        }
        let no = mc.number();
        d.ver(
            &mc,
            w,
            "obj",
            &json!("OBJ"),
            Some(m(&[
                ("local_no", json!(no)),
                ("title", json!("o")),
                ("description", json!("")),
                ("definition_of_done_json", json!("[]")),
                ("status", json!("ACTIVE")),
                ("weight", json!(1.0)),
                ("created_at", at.clone()),
            ])),
        );
        label = "objective";
    } else {
        label = match rng.below(13) {
            0 | 1 => {
                let id = mc.fresh("W");
                let no = mc.number();
                let review = rng.chance(25);
                let parent = if rng.chance(30) {
                    rng.pick(&tasks).cloned()
                } else {
                    None
                };
                d.ver(
                    &mc,
                    w,
                    "wic",
                    &json!(id),
                    Some(wic(no, parent, review, "t", 1.0, &at)),
                );
                d.ver(&mc, w, "wis", &json!(id), Some(wis("BACKLOG", None, None)));
                if rng.chance(50) {
                    d.ops.push(Op::Act(Act {
                        unit: Unit::of("wia", &id),
                        cols: m(&[("ever_claimed_at", at.clone())]),
                    }));
                }
                "create task"
            }
            2 => {
                let Some(t) = rng.pick(&tasks).cloned() else {
                    w.machines[i] = mc;
                    return;
                };
                let st = *rng
                    .pick(&[
                        "READY",
                        "CLAIMED",
                        "IN_PROGRESS",
                        "DONE",
                        "CANCELLED",
                        "BACKLOG",
                    ])
                    .unwrap();
                let held = matches!(st, "CLAIMED" | "IN_PROGRESS")
                    .then(|| mc.session.clone())
                    .flatten();
                d.ver(
                    &mc,
                    w,
                    "wis",
                    &json!(t),
                    Some(wis(st, held.as_deref(), Some(&mc.agent()))),
                );
                "status"
            }
            3 => {
                let Some(t) = rng.pick(&tasks).cloned() else {
                    w.machines[i] = mc;
                    return;
                };
                let mut cur = mc.mirror("wic", &t).unwrap_or_default();
                match rng.below(3) {
                    0 => {
                        cur.insert("title".into(), json!(format!("t{}", rng.below(5))));
                    }
                    1 => {
                        cur.insert("weight".into(), json!(rng.below(4) as f64 + 0.5));
                    }
                    _ => {
                        let p = rng.pick(&tasks).cloned().filter(|p| *p != t);
                        cur.insert("parent_id".into(), p.map_or(Value::Null, Value::String));
                    }
                }
                d.ver(&mc, w, "wic", &json!(t), Some(cur));
                "edit task"
            }
            4 => {
                let Some(t) = rng.pick(&tasks).cloned() else {
                    w.machines[i] = mc;
                    return;
                };
                let k = mc.fresh("K");
                d.ver(&mc, w, "ck", &json!(k), Some(ck(&t, "c", "TODO", &at)));
                "checklist"
            }
            5 => {
                let cks = mc.ids("ck");
                let Some(k) = rng.pick(&cks).cloned() else {
                    w.machines[i] = mc;
                    return;
                };
                let mut cur = mc.mirror("ck", &k).unwrap_or_default();
                cur.insert(
                    "status".into(),
                    json!(*rng.pick(&["TODO", "DONE", "SKIPPED"]).unwrap()),
                );
                d.ver(&mc, w, "ck", &json!(k), Some(cur));
                "check"
            }
            6 => {
                let (Some(a), Some(b)) = (rng.pick(&tasks).cloned(), rng.pick(&tasks).cloned())
                else {
                    w.machines[i] = mc;
                    return;
                };
                if a == b {
                    w.machines[i] = mc;
                    return;
                }
                let id = json!([a, b, "BLOCKS"]);
                let live = mc
                    .raw
                    .heads
                    .get(&Unit::new("rel", &id))
                    .is_some_and(|h| h.mirror().is_some());
                d.ver(
                    &mc,
                    w,
                    "rel",
                    &id,
                    (!live).then(|| m(&[("created_at", at.clone())])),
                );
                if live { "unlink" } else { "link" }
            }
            7 => {
                let Some(t) = rng.pick(&tasks).cloned() else {
                    w.machines[i] = mc;
                    return;
                };
                let id = mc.fresh("PU");
                d.fact(&mc, "pu", &id, pu(&id, &t, &at, mc.session.as_deref()));
                "progress"
            }
            8 => {
                let Some(t) = rng.pick(&tasks).cloned() else {
                    w.machines[i] = mc;
                    return;
                };
                d.ops.push(Op::Act(Act {
                    unit: Unit::of("wia", &t),
                    cols: m(&[("last_evidence_at", at.clone())]),
                }));
                "activity"
            }
            9 => {
                let reviews: Vec<String> = tasks
                    .iter()
                    .filter(|t| {
                        mc.mirror("wic", t)
                            .is_some_and(|c| c.get("type") == Some(&json!("REVIEW")))
                    })
                    .cloned()
                    .collect();
                let cks: Vec<(String, Mirror)> = mc
                    .ids("ck")
                    .into_iter()
                    .filter_map(|k| mc.mirror("ck", &k).map(|c| (k, c)))
                    .collect();
                let (Some(rv), Some((k, kc))) =
                    (rng.pick(&reviews).cloned(), rng.pick(&cks).cloned())
                else {
                    w.machines[i] = mc;
                    return;
                };
                let parent = kc
                    .get("work_item_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let id = mc.fresh("RR");
                let no = mc.number();
                let ses = mc.session.clone().unwrap_or_default();
                d.fact(
                    &mc,
                    "rr",
                    &id,
                    m(&[
                        ("review_work_item_id", json!(rv)),
                        ("parent_work_item_id", json!(parent)),
                        ("parent_checklist_id", json!(k)),
                        ("parent_checklist_digest", json!(ck_digest(&kc))),
                        ("expected_candidate_hashes_json", json!("[]")),
                        ("created_by_agent_id", json!(mc.agent())),
                        ("created_by_session_id", json!(ses)),
                        ("created_at", at.clone()),
                        ("op_id", json!(id)),
                    ]),
                );
                d.ver(
                    &mc,
                    w,
                    "rrn",
                    &json!(id),
                    Some(m(&[("local_no", json!(no))])),
                );
                "request review"
            }
            10 => {
                let rrs: Vec<Fact> = mc
                    .raw
                    .facts
                    .values()
                    .filter(|f| f.unit.t == "rr")
                    .cloned()
                    .collect();
                let Some(rr) = rng.pick(&rrs).cloned() else {
                    w.machines[i] = mc;
                    return;
                };
                let k = rr.row["parent_checklist_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let Some(mut kc) = mc.mirror("ck", &k) else {
                    w.machines[i] = mc;
                    return;
                };
                let rec = mc.fresh("RA");
                let rec_no = mc.number();
                let id = mc.fresh("RS");
                let no = mc.number();
                let approve = rng.chance(60);
                let ses = mc.session.clone().unwrap_or_default();
                d.ver(&mc, w, "rec", &json!(rec), Some(audit(rec_no, &at, &ses)));
                d.fact(
                    &mc,
                    "rs",
                    &id,
                    m(&[
                        ("request_id", json!(rr.unit.id_str())),
                        (
                            "verdict",
                            json!(if approve {
                                "APPROVED"
                            } else {
                                "CHANGES_REQUESTED"
                            }),
                        ),
                        ("reviewed_hashes_json", json!("[]")),
                        ("evidence_json", json!("[]")),
                        ("record_id", json!(rec)),
                        ("reviewer_agent_id", json!(mc.agent())),
                        ("reviewer_session_id", json!(ses)),
                        ("created_at", at.clone()),
                        ("op_id", json!(id)),
                    ]),
                );
                d.ver(
                    &mc,
                    w,
                    "rsn",
                    &json!(id),
                    Some(m(&[("local_no", json!(no))])),
                );
                // 每次提交都同事务写一次父检查项（ADR §2.5）。
                kc.insert(
                    "status".into(),
                    json!(if approve { "DONE" } else { "TODO" }),
                );
                d.ver(&mc, w, "ck", &json!(k), Some(kc));
                "submit review"
            }
            11 => {
                let sid = mc.session.clone().unwrap_or_default();
                let mut cur = mc.mirror("ses", &sid).unwrap_or_default();
                cur.insert("closed_at".into(), at.clone());
                d.ver(&mc, w, "ses", &json!(sid), Some(cur));
                mc.session = None;
                "close session"
            }
            _ => {
                mc.inc = rng.next_u64();
                mc.q = 0;
                w.machines[i] = mc;
                w.log.push(format!("S{} restart", w.machines[i].site));
                return;
            }
        };
    }
    if d.ops.is_empty() {
        w.machines[i] = mc;
        return;
    }
    mc.q += 1;
    mc.hlc = hlc;
    let ev = if rng.chance(50) {
        vec![mc.fresh("E")]
    } else {
        Vec::new()
    };
    let tx = Tx {
        stream: mc.stream(),
        q: mc.q,
        hlc,
        ltx: format!("{:032x}", hlc ^ u64::from(mc.site)),
        ops: d.ops,
        ev,
    };
    apply_tx(&mut mc.raw, &tx);
    mc.seen.insert(tx.key());
    w.log
        .push(format!("S{} {label} q={} hlc={hlc:x}", mc.site, tx.q));
    w.txs.push(tx);
    w.machines[i] = mc;
}

/// 把别的机器发出的、机器 `i` 还没收到的事务随机交付一部分（随机顺序），能应用的应用掉（吸收 HLC）。
fn deliver(w: &mut World, i: usize, rng: &mut Rng) {
    let mut got: Vec<Tx> = w
        .txs
        .iter()
        .filter(|tx| {
            tx.stream.site != w.machines[i].site && !w.machines[i].seen.contains(&tx.key())
        })
        .filter(|_| rng.chance(60))
        .cloned()
        .collect();
    rng.shuffle(&mut got);
    let mc = &mut w.machines[i];
    for tx in got {
        mc.seen.insert(tx.key());
        mc.pending.push(tx);
    }
    while let Some(at) = mc.pending.iter().position(|tx| !blocked(tx, &mc.raw)) {
        let tx = mc.pending.remove(at);
        apply_tx(&mut mc.raw, &tx);
        mc.hlc = mc.hlc.max(tx.hlc);
    }
    w.log.push(format!("S{} deliver", mc.site));
}

/// 生成一段随机历史。
pub fn generate(seed: u64, steps: usize) -> World {
    let mut rng = Rng::new(seed);
    let mut w = World {
        txs: Vec::new(),
        machines: (0..3).map(|s| Machine::new(s, &mut rng)).collect(),
        log: Vec::new(),
        causal_violations: Vec::new(),
    };
    let mut clock = 1_000_000u64;
    for _ in 0..steps {
        clock += rng.below(5_000);
        let i = rng.below(3) as usize;
        if rng.chance(30) {
            deliver(&mut w, i, &mut rng);
        } else {
            write(&mut w, i, &mut rng, clock);
        }
    }
    w
}

pub fn wic(
    no: i64,
    parent: Option<String>,
    review: bool,
    title: &str,
    weight: f64,
    at: &Value,
) -> Mirror {
    m(&[
        ("local_no", json!(no)),
        ("parent_id", parent.map_or(Value::Null, Value::String)),
        ("objective_id", json!("OBJ")),
        ("milestone_id", Value::Null),
        ("type", json!(if review { "REVIEW" } else { "TASK" })),
        ("title", json!(title)),
        ("description", json!("")),
        ("acceptance_json", json!("[]")),
        ("priority", json!("NORMAL")),
        ("sort_key", json!(0)),
        ("target_date", Value::Null),
        ("weight", json!(weight)),
        ("verification_required", json!(0)),
        ("created_by_agent_id", Value::Null),
        ("created_by_session_id", Value::Null),
        ("created_at", at.clone()),
    ])
}

pub fn wis(status: &str, session: Option<&str>, agent: Option<&str>) -> Mirror {
    let phase = match status {
        "READY" | "CLAIMED" | "IN_PROGRESS" | "DONE" | "CANCELLED" | "BLOCKED" | "VERIFYING" => {
            status
        }
        _ => "BACKLOG",
    };
    let mut out = Map::new();
    for c in [
        "waiting_on",
        "started_at",
        "completed_at",
        "claim_lease_until",
        "reported_progress",
        "blocked_reason",
        "waiting_for",
        "cancel_reason",
        "duplicate_of_id",
        "superseded_by_id",
        "assigned_site",
    ] {
        out.insert(c.into(), Value::Null);
    }
    out.insert("status".into(), json!(status));
    out.insert("phase".into(), json!(phase));
    out.insert(
        "assignee_agent_id".into(),
        agent.map_or(Value::Null, |a| json!(a)),
    );
    out.insert(
        "claimed_by_session_id".into(),
        session.map_or(Value::Null, |s| json!(s)),
    );
    out
}

pub fn ck(task: &str, title: &str, status: &str, at: &Value) -> Mirror {
    m(&[
        ("work_item_id", json!(task)),
        ("title", json!(title)),
        ("kind", json!("ACCEPTANCE")),
        ("status", json!(status)),
        ("weight", json!(1.0)),
        ("evidence_required", json!(0)),
        ("evidence_json", json!("[]")),
        ("created_at", at.clone()),
    ])
}

pub fn pu(id: &str, task: &str, at: &Value, session: Option<&str>) -> Mirror {
    m(&[
        ("id", json!(id)),
        ("work_item_id", json!(task)),
        ("percent", json!(50.0)),
        ("progress_bucket", Value::Null),
        ("summary", json!("half")),
        ("summary_hash", json!("h")),
        ("completed_json", json!("[]")),
        ("next_json", json!("[]")),
        ("blocker_text", Value::Null),
        ("actor", json!("agent")),
        ("session_id", session.map_or(Value::Null, |s| json!(s))),
        ("created_at", at.clone()),
        ("evidence_json", json!("[]")),
        ("op_id", Value::Null),
    ])
}

pub fn audit(no: i64, at: &Value, session: &str) -> Mirror {
    m(&[
        ("local_no", json!(no)),
        ("kind", json!("VERIFICATION")),
        ("title", json!("audit")),
        ("summary", json!("s")),
        ("detail", json!("")),
        ("importance", json!("NORMAL")),
        ("status", json!("ACTIVE")),
        ("supersedes_id", Value::Null),
        ("scope", json!("REVIEW_AUDIT")),
        ("work_item_id", Value::Null),
        ("actor", json!("agent")),
        ("created_at", at.clone()),
        ("source_type", json!("AGENT")),
        ("source_actor_id", Value::Null),
        ("source_session_id", json!(session)),
        ("source_ref", Value::Null),
        ("topic", Value::Null),
        ("subject_key", Value::Null),
        ("op_id", Value::Null),
    ])
}
