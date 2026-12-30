//! 名册与协议等级（§5.3、§6.17、§6.17.1；§10.6 的 reconcile 与加入向量）与并发加入的号码唯一（ADR WI-06 验收）。

use atm_sync_protocol::SyncErrorCode;
use atm_sync_protocol::desk::ids::Inc;
use atm_sync_protocol::desk::limits::{MAX_SITE, ROSTER_MAX_ENTRIES};
use atm_sync_protocol::desk::roster::{
    JoinOutcome, JoinRequest, LevelStatus, Range, RequireLevel, Roster, join, reconcile,
    require_level,
};
use serde_json::{Value, json};

fn r(min: u32, max: u32) -> Range {
    Range::new(min, max).unwrap()
}

fn req(n: u16, program: Range) -> JoinRequest {
    JoinRequest {
        dev: format!("pc-{n:012x}"),
        name: format!("机器{n}"),
        app: "3.4.0".into(),
        inc: Inc(u64::from(n) + 100),
        joined: "2026-12-10T08:00:00.000Z".into(),
        program,
    }
}

fn joined(roster: &Roster, n: u16, program: Range) -> (Roster, u16) {
    match join(roster, req(n, program)).unwrap() {
        JoinOutcome::Joined { roster, site } => (roster, site),
        other => panic!("{other:?}"),
    }
}

/// A = S0，B = S1，等级 1，生效都是 `[1, 1]`。
fn ab(a: Range, b: Range) -> Roster {
    let (roster, _) = Roster::create(req(0, a)).unwrap();
    joined(&roster, 1, b).0
}

#[test]
fn roster_round_trips_and_keeps_unknown_fields() {
    let doc = json!({
        "v": 1, "k": "roster", "level": 1, "nextSite": 3, "future": {"x": 1},
        "sites": [
            {"site": 0, "dev": "pc-0123456789ab", "name": "台式机", "min": 1, "max": 1, "app": "3.4.0",
             "inc": "9f3c2a7b10e4d5c6", "joined": "2026-12-10T08:00:00.000Z", "extra": true},
            {"site": 2, "dev": "pc-0123456789ac", "name": "笔记本", "min": 1, "max": 2, "app": "3.4.0",
             "inc": "0000000000000001", "joined": "2026-12-11T08:00:00.000Z", "revoked": "2026-12-20T00:00:00.000Z",
             "want": {"min": 2, "max": 2}}
        ]
    });
    let roster = Roster::parse(&doc).unwrap();
    assert_eq!(roster.to_json(), doc);
    assert_eq!(
        serde_json::from_slice::<Value>(&roster.to_plaintext().unwrap()).unwrap(),
        doc
    );
    assert!(roster.sites[1].revoked.is_some());
    assert_eq!(roster.sites[1].want, Some(r(2, 2)));

    // site ≥ nextSite。
    let mut bad = doc.clone();
    bad["nextSite"] = json!(2);
    assert!(Roster::parse(&bad).is_err());
    // 名字不区分大小写重复。
    let mut bad = doc.clone();
    bad["sites"][0]["name"] = json!("Laptop");
    bad["sites"][1]["name"] = json!("LAPTOP");
    assert!(Roster::parse(&bad).is_err());
    // nextSite 超过 MAX_SITE + 1、min > max、设备 ID 不是电脑。
    for (path, value) in [
        ("nextSite", json!(u32::from(MAX_SITE) + 2)),
        ("level", json!(0)),
    ] {
        let mut bad = doc.clone();
        bad[path] = value;
        assert!(Roster::parse(&bad).is_err(), "{path}");
    }
    let mut bad = doc.clone();
    bad["sites"][0]["min"] = json!(2);
    assert!(Roster::parse(&bad).is_err());
    let mut bad = doc.clone();
    bad["sites"][0]["dev"] = json!("m-0123456789ab");
    assert!(Roster::parse(&bad).is_err());
    let mut bad = doc.clone();
    bad["k"] = json!("dev");
    assert!(Roster::parse(&bad).is_err());
}

#[test]
fn reconcile_vectors() {
    // 行 1：A 程序升为 [2,2] → A 写 want；② 不满足；A 停止，指出 B。
    let base = ab(r(1, 1), r(1, 1));
    let step1 = reconcile(&base, Some(0), r(2, 2));
    assert!(step1.changed);
    assert_eq!(step1.roster.entry(0).unwrap().want, Some(r(2, 2)));
    assert_eq!(step1.roster.entry(0).unwrap().range, r(1, 1));
    assert_eq!(step1.roster.level, 1);
    assert_eq!(step1.status, LevelStatus::Incompatible { sites: vec![1] });

    // 行 2：接着 B 也升为 [2,2] → 同一次 CAS 里两项生效 [2,2]，level = 2，want 清空。
    let step2 = reconcile(&step1.roster, Some(1), r(2, 2));
    assert!(step2.changed);
    assert_eq!(step2.status, LevelStatus::Ok);
    assert_eq!(step2.roster.level, 2);
    for e in &step2.roster.sites {
        assert_eq!((e.range, e.want), (r(2, 2), None));
    }
    // A 再读：已对齐，不写。
    let again = reconcile(&step2.roster, Some(0), r(2, 2));
    assert!(!again.changed);
    assert_eq!(again.status, LevelStatus::Ok);

    // 行 3：接行 1，A 回退为 [1,1] → 删掉自己的 want；之后 B 装过渡版本 [1,2] → B 生效 [1,2]，level 仍为 1。
    let back = reconcile(&step1.roster, Some(0), r(1, 1));
    assert!(back.changed);
    assert_eq!(back.roster.entry(0).unwrap().want, None);
    assert_eq!(back.status, LevelStatus::Ok);
    let bridge = reconcile(&back.roster, Some(1), r(1, 2));
    assert_eq!(bridge.roster.entry(1).unwrap().range, r(1, 2));
    assert_eq!(bridge.roster.entry(1).unwrap().want, None);
    assert_eq!(bridge.roster.level, 1);
    assert_eq!(bridge.status, LevelStatus::Ok);

    // 行 4：A、B 都是 [1,2]，A 升为 [2,2] → 同一次 CAS：A 生效 [2,2]，level 抬到 2。
    let both = ab(r(1, 2), r(1, 2));
    let up = reconcile(&both, Some(0), r(2, 2));
    assert_eq!(up.roster.entry(0).unwrap().range, r(2, 2));
    assert_eq!(up.roster.entry(0).unwrap().want, None);
    assert_eq!(up.roster.level, 2);
    assert_eq!(up.status, LevelStatus::Ok);
    // B 还是 [1,2]，在等级 2 下照常同步。
    assert_eq!(
        reconcile(&up.roster, Some(1), r(1, 2)).status,
        LevelStatus::Ok
    );
    // 一台只支持 1 的程序读到等级 2：要升级。
    assert_eq!(
        reconcile(&up.roster, Some(1), r(1, 1)).status,
        LevelStatus::UpgradeRequired
    );
    assert!(up.roster.satisfies_negotiation());
}

#[test]
fn join_uses_effective_ranges_only() {
    // 名册 A 生效 [1,1] 带 want [2,2]，level 1；C [1,1] 加入 → 允许，level 1；之后 ② 因 C 不满足，A 继续停止。
    // （A 单独在名册里时 ② 会直接生效，所以这里直接摆出「带 want、尚未生效」的名册。）
    let mut with_want = Roster::create(req(0, r(1, 1))).unwrap().0;
    with_want.sites[0].want = Some(r(2, 2));
    let (after, c) = joined(&with_want, 2, r(1, 1));
    assert_eq!((c, after.level), (1, 1));
    let a = reconcile(&after, Some(0), r(2, 2));
    assert_eq!(a.roster.level, 1);
    assert_eq!(a.status, LevelStatus::Incompatible { sites: vec![1] });
    let c_view = reconcile(&after, Some(1), r(1, 1));
    assert_eq!(c_view.status, LevelStatus::Ok);
}

#[test]
fn join_picks_the_lowest_common_level_or_refuses() {
    // 当前等级在公共范围内：不变。
    let base = Roster::create(req(0, r(1, 3))).unwrap().0;
    assert_eq!(joined(&base, 1, r(1, 2)).0.level, 1);
    // 低于公共范围：抬到满足全体的最小等级。
    let (raised, _) = joined(&base, 1, r(2, 3));
    assert_eq!(raised.level, 2);
    assert!(raised.satisfies_negotiation());
    // 没有交集：拒绝，指出要升级的。
    let old = Roster::create(req(0, r(1, 1))).unwrap().0;
    assert_eq!(
        join(&old, req(1, r(2, 2))).unwrap(),
        JoinOutcome::LevelIncompatible {
            upgrade: vec![0],
            upgrade_self: false
        }
    );
    // 等级不降：空间已在 2，新机器只支持 1。
    let two = require_level_raised(&base, 2);
    assert_eq!(
        join(&two, req(1, r(1, 1))).unwrap(),
        JoinOutcome::LevelIncompatible {
            upgrade: vec![],
            upgrade_self: true
        }
    );
}

fn require_level_raised(roster: &Roster, need: u32) -> Roster {
    match require_level(roster, need) {
        RequireLevel::Raise(r) => r,
        other => panic!("{other:?}"),
    }
}

#[test]
fn require_level_only_raises_when_everyone_supports_it() {
    let base = ab(r(1, 2), r(1, 1));
    assert_eq!(require_level(&base, 1), RequireLevel::Satisfied);
    assert_eq!(
        require_level(&base, 2),
        RequireLevel::Incompatible { sites: vec![1] }
    );
    // 撤销的不算。
    let mut revoked = base.clone();
    revoked.sites[1].revoked = Some("2026-12-20T00:00:00.000Z".into());
    let raised = require_level_raised(&revoked, 2);
    assert_eq!(raised.level, 2);
    assert_eq!(require_level(&raised, 2), RequireLevel::Satisfied);
}

#[test]
fn join_refusals() {
    let base = Roster::create(req(0, r(1, 1))).unwrap().0;
    // 同一台机器再加入。
    assert_eq!(
        join(&base, req(0, r(1, 1))).unwrap(),
        JoinOutcome::AlreadyMember { site: 0 }
    );
    // 名字不区分大小写重复（含已撤销的）。
    let mut named = base.clone();
    named.sites[0].name = "Laptop".into();
    named.sites[0].revoked = Some("2026-12-20T00:00:00.000Z".into());
    let mut dup = req(5, r(1, 1));
    dup.name = "LAPTOP".into();
    assert_eq!(join(&named, dup).unwrap(), JoinOutcome::NameTaken);
    // nextSite 已过 MAX_SITE。
    let mut full = base.clone();
    full.next_site = u32::from(MAX_SITE) + 1;
    assert_eq!(
        join(&full, req(7, r(1, 1))).unwrap_err().code,
        SyncErrorCode::RosterFull
    );
    // 条目满了（含已撤销的）。
    let mut roster = base.clone();
    for n in 1..ROSTER_MAX_ENTRIES as u16 {
        roster = joined(&roster, n, r(1, 1)).0;
        roster.sites.last_mut().unwrap().revoked = Some("2026-12-20T00:00:00.000Z".into());
    }
    assert_eq!(roster.sites.len(), ROSTER_MAX_ENTRIES);
    assert!(Roster::parse(&roster.to_json()).is_ok());
    assert_eq!(
        join(&roster, req(999, r(1, 1))).unwrap_err().code,
        SyncErrorCode::RosterFull
    );
}

/// 一个只认修订号的中继文档（严格 CAS）。
struct Doc {
    revision: u64,
    body: Value,
}

impl Doc {
    fn put(&mut self, expected: u64, body: Value) -> bool {
        if self.revision != expected {
            return false;
        }
        self.revision += 1;
        self.body = body;
        true
    }
}

#[test]
fn concurrent_joins_get_distinct_sites_that_are_never_reused() {
    let (first, _) = Roster::create(req(0, r(1, 1))).unwrap();
    let mut doc = Doc {
        revision: 1,
        body: first.to_json(),
    };
    // 三台机器读到同一个修订号，各自算出 site 1；只有一个 CAS 成功，其余 409 → 重读 → reconcile → 加入。
    let mut pending: Vec<u16> = vec![1, 2, 3];
    let mut sites = Vec::new();
    let mut rounds = 0;
    while !pending.is_empty() {
        rounds += 1;
        let snapshot = (doc.revision, doc.body.clone());
        let mut lost = Vec::new();
        for n in pending {
            let roster = Roster::parse(&snapshot.1).unwrap();
            let roster = reconcile(&roster, None, r(1, 1)).roster;
            let (next, site) = joined(&roster, n, r(1, 1));
            if doc.put(snapshot.0, next.to_json()) {
                sites.push(site);
            } else {
                lost.push(n);
            }
        }
        pending = lost;
    }
    assert_eq!(rounds, 3);
    assert_eq!(sites, vec![1, 2, 3]);
    // 撤销 S3 后新机器拿 4，不复用 3。
    let mut roster = Roster::parse(&doc.body).unwrap();
    roster
        .sites
        .iter_mut()
        .find(|e| e.site == 3)
        .unwrap()
        .revoked = Some("2026-12-20T00:00:00.000Z".into());
    let (roster, site) = joined(&roster, 9, r(1, 1));
    assert_eq!(site, 4);
    assert_eq!(roster.next_site, 5);
}

/// 退出过又重来（ADR-021）：建空间的机器沿用自己的机器号，上一个空间用过的号不发给新来的机器；回来的机器拿回
/// 自己的号，号被占了才往后取。
#[test]
fn a_computer_that_comes_back_keeps_its_number() {
    use atm_sync_protocol::desk::roster::join_at;
    let one = r(1, 1);
    // 1 号机重建空间，上一个空间用到了 2 号：新来的机器从 3 起。
    let (roster, site) = Roster::create_at(req(1, one), 1, 3).unwrap();
    assert_eq!((site, roster.next_site), (1, 3));
    let roster = Roster::parse(&roster.to_json()).unwrap();
    let joined =
        |roster: &Roster, n: u16, prefer: Option<u16>| match join_at(roster, req(n, one), prefer)
            .unwrap()
        {
            JoinOutcome::Joined { roster, site } => {
                (Roster::parse(&roster.to_json()).unwrap(), site)
            }
            other => panic!("{other:?}"),
        };
    // 原来的 0 号机回来，还是 0 号；新机器拿 3；想要的号被占了的往后取。
    let (roster, zero) = joined(&roster, 0, Some(0));
    let (roster, fresh) = joined(&roster, 5, None);
    let (roster, taken) = joined(&roster, 6, Some(1));
    assert_eq!((zero, fresh, taken, roster.next_site), (0, 3, 4, 5));
    // 比 nextSite 还大的旧号：照样还给它，之后的号从它后面取。
    let (roster, far) = joined(&roster, 7, Some(9));
    assert_eq!((far, roster.next_site), (9, 10));
}
