//! 兼容与边界：A 类事实外置（§5.8、§5.11）、嵌套未知字段在重写时保留（§5 开头）、读取端按对象类别执行
//! 大小与片数上限（§1、§5.1）、B 的分包预检与实际切分一致（§5.12）。

use atm_sync_protocol::SyncErrorCode;
use atm_sync_protocol::desk::blob;
use atm_sync_protocol::desk::docs::DeviceDoc;
use atm_sync_protocol::desk::envelope::{self, Kind};
use atm_sync_protocol::desk::ids::{Hlc, Inc, Rev, StreamId};
use atm_sync_protocol::desk::keys::{self, Scope};
use atm_sync_protocol::desk::limits::{LARGE_MIRROR_BYTES, MUTABLE_MAX_PLAINTEXT};
use atm_sync_protocol::desk::manifest::{Cov, CovEntry, Manifest};
use atm_sync_protocol::desk::partition;
use atm_sync_protocol::desk::record::{BlockNumbers, Op, OpKind, Row, TxRecord};
use atm_sync_protocol::desk::rekey::{b_plaintext, check_b, plan_b, split_b};
use atm_sync_protocol::desk::roster::{Range, Roster, reconcile};
use atm_sync_protocol::desk::{DeskKeys, Version, version};
use atm_sync_protocol::encoding::to_base64url;
use atm_sync_protocol::jcs;
use serde_json::{Map, Value, json};

const SPACE: &str = "0123456789abcdef01234567";

fn rev(n: u64) -> String {
    Rev {
        hlc: Hlc(n),
        site: 1,
        digest: [7; 32],
    }
    .to_string()
}

#[test]
fn append_only_facts_can_be_externalized() {
    // 一条 240,040 字节证据的进度事实（§5.11 的第三行）：超过 LARGE_MIRROR_BYTES，必须外置。
    let evidence: Vec<String> = (0..20).map(|_| "\u{1}".repeat(2_000)).collect();
    let row = json!({ "work_item_id": "01J", "summary": "s", "evidence_json": serde_json::to_string(&evidence).unwrap() });
    let text = jcs::to_vec(&row).unwrap();
    assert!(blob::needs_external(text.len()), "{}", text.len());
    let chunks = blob::split(&text).unwrap();
    let mut numbers = BlockNumbers::default();
    let blocks = numbers.take(chunks.plaintexts.len()).unwrap();
    let op = json!({ "t": "pu", "id": "01K", "r": rev(5), "o": blocks, "h": chunks.h });
    let parsed = Op::parse(&op).unwrap();
    assert!(
        matches!(&parsed.kind, OpKind::A { row: Row::External { blocks, h }, .. } if blocks == &[0] && h == &chunks.h)
    );
    assert_eq!(parsed.to_json(), op);
    // 记录里跟在后面的外置项接着编号。
    assert_eq!(numbers.take(2).unwrap(), vec![1, 2]);
    // 读取方拼回原文。
    let values: Vec<Value> = chunks
        .plaintexts
        .iter()
        .map(|p| serde_json::from_slice(p).unwrap())
        .collect();
    assert_eq!(blob::assemble(&values, &chunks.h).unwrap(), text);

    // a 与 o/h 互斥；只有 o 没有 h、h 不是摘要都不行。
    for bad in [
        json!({ "t": "pu", "id": "01K", "r": rev(5), "a": {}, "o": [0], "h": "ab".repeat(32) }),
        json!({ "t": "pu", "id": "01K", "r": rev(5), "o": [0] }),
        json!({ "t": "pu", "id": "01K", "r": rev(5), "o": [0], "h": "x" }),
        json!({ "t": "pu", "id": "01K", "r": rev(5), "o": [], "h": "ab".repeat(32) }),
        json!({ "t": "pu", "id": "01K", "r": rev(5) }),
    ] {
        assert!(Op::parse(&bad).is_err(), "{bad}");
    }
    // 外置的 A op 在记录里往返。
    let rec = json!({ "q": 3, "hlc": "0193f5c2a1b20000", "ltx": "cd".repeat(16), "part": 0, "parts": 1,
        "ops": [op], "ev": [], "crit": [], "pv": 1 });
    assert_eq!(TxRecord::parse(&rec).unwrap().to_json(), rec);

    // 分区 rows 的外置写法：`o` 是 x/ 块地址，计入分区的块引用。
    let a = "3c".repeat(16);
    let planned = partition::plan(
        "rs",
        vec![json!({ "id": "01R", "r": rev(1), "o": [a], "h": "ab".repeat(32) })],
    )
    .unwrap();
    assert_eq!(planned[0].o, vec!["3c".repeat(16)]);
}

#[test]
fn nested_unknown_fields_survive_a_rewrite_of_the_manifest() {
    let doc = json!({
        "v": 1, "k": "cm", "gen": 4, "rg": 1, "level": 1, "by": 0, "at": "t",
        "cov": { "0000.0000000000000001": { "p": 3, "x": [5], "seen": "c1" } },
        "parts": [{ "t": "wic", "pre": "", "a": "00".repeat(16), "h": "11".repeat(32), "n": 1, "b": 9, "o": [], "zone": "p1" }],
        "policy": { "gen": 1, "records": true, "sessions": false, "audit": "p2" },
        "T": 0, "maxNo": {},
        "rekey": { "from": "fedcba9876543210fedcba98", "revoked": 2, "why": "p3",
            "parts": [{ "a": "22".repeat(16), "h": "33".repeat(32), "first": "0000.0000000000000001", "last": "0000.0000000000000001", "n": "p4" }] }
    });
    let mut m = Manifest::parse(&doc, false).unwrap();
    assert_eq!(m.to_json(), doc);
    // 读取 → 改已知字段 → 写回：每一层的扩展都还在，改动也生效。
    let s = StreamId::parse("0000.0000000000000001").unwrap();
    m.cov.get_mut(&s).unwrap().p = 9;
    m.cov.get_mut(&s).unwrap().x.clear();
    m.parts[0].n = 2;
    m.policy.as_mut().unwrap().records = false;
    m.rekey.as_mut().unwrap().revoked = 3;
    m.rekey.as_mut().unwrap().parts[0].h = "44".repeat(32);
    m.generation = 5;
    let back: Value = serde_json::from_slice(&m.to_plaintext().unwrap()).unwrap();
    assert_eq!(
        back["cov"]["0000.0000000000000001"],
        json!({ "p": 9, "seen": "c1" })
    );
    assert_eq!(back["parts"][0]["zone"], "p1");
    assert_eq!(back["parts"][0]["n"], 2);
    assert_eq!(
        back["policy"],
        json!({ "gen": 1, "records": false, "sessions": false, "audit": "p2" })
    );
    assert_eq!(back["rekey"]["why"], "p3");
    assert_eq!(back["rekey"]["revoked"], 3);
    assert_eq!(back["rekey"]["parts"][0]["n"], "p4");
    assert_eq!(back["rekey"]["parts"][0]["h"], "44".repeat(32));
    assert_eq!(Manifest::parse(&back, false).unwrap(), m);
}

#[test]
fn nested_unknown_fields_survive_device_and_roster_rewrites() {
    let dev = json!({ "v": 1, "k": "dev", "site": 1, "inc": "0000000000000001", "applied": {},
        "want": [{ "p": "kb", "u": "kb|\"a\"", "since": "w1" }] });
    let mut d = DeviceDoc::parse(&dev).unwrap();
    d.want[0].unit_key = "kb|\"b\"".into();
    let back: Value = serde_json::from_slice(&d.to_plaintext().unwrap()).unwrap();
    assert_eq!(
        back["want"][0],
        json!({ "p": "kb", "u": "kb|\"b\"", "since": "w1" })
    );

    let entry = |site: u32, want: Option<Value>| {
        let mut e = json!({ "site": site, "dev": format!("pc-{site:012x}"), "name": format!("m{site}"),
            "min": 1, "max": 1, "app": "3.4.0", "inc": "0000000000000001", "joined": "t" });
        if let Some(w) = want {
            e["want"] = w;
        }
        e
    };
    // C（S2）只支持 1，A 的 want 生效不了，一直挂在名册上。
    let roster = json!({ "v": 1, "k": "roster", "level": 1, "nextSite": 3,
        "sites": [entry(0, Some(json!({ "min": 2, "max": 2, "note": "r1" }))), entry(1, None), entry(2, None)] });
    let r = Roster::parse(&roster).unwrap();
    assert_eq!(r.to_json(), roster);
    // B 读名册时改自己的 want：A 的 want 与它的扩展原样带回。
    let b_view = reconcile(&r, Some(1), Range::new(1, 2).unwrap());
    assert!(b_view.changed);
    assert_eq!(
        b_view.roster.to_json()["sites"][0]["want"],
        json!({ "min": 2, "max": 2, "note": "r1" })
    );
    // A 回退：自己的 want 撤回，扩展随之去掉。
    let a_back = reconcile(&r, Some(0), Range::new(1, 1).unwrap());
    assert!(a_back.roster.to_json()["sites"][0].get("want").is_none());
}

/// 读取时一片都不该读的 reader。
fn no_shards(_: &str) -> atm_sync_protocol::Result<Option<Value>> {
    panic!("不应该读分片")
}

#[test]
fn receivers_enforce_the_per_kind_limits() {
    let k = DeskKeys::derive(&to_base64url(&[5u8; 32])).unwrap();
    let roster = keys::roster_key(SPACE).unwrap();
    let batch = keys::batch_key(
        SPACE,
        &Scope::Kb,
        StreamId {
            site: 1,
            inc: Inc(1),
        },
        1,
    )
    .unwrap();
    assert_eq!(Kind::of_key(SPACE, &roster).unwrap(), Kind::Mutable);
    assert_eq!(Kind::of_key(SPACE, &batch).unwrap(), Kind::Immutable);
    assert_eq!(
        Kind::of_key(SPACE, &keys::code_key(SPACE, &"c".repeat(20)).unwrap()).unwrap(),
        Kind::Mutable
    );
    assert_eq!(
        Kind::of_key(
            SPACE,
            &keys::shard_key(&roster, "0123456789abcdef", 1).unwrap()
        )
        .unwrap_err()
        .code,
        SyncErrorCode::KeyInvalid
    );

    // 名册键上的多片对象：片数超限，一片都不读就拒绝。
    let mut head = envelope::seal(&k, &roster, b"{}", Kind::Mutable)
        .unwrap()
        .head
        .data;
    head["n"] = json!(2);
    let h = envelope::parse_head(&head).unwrap();
    let e = envelope::open_at(&k, SPACE, &roster, &h, no_shards).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::ObjectTooLarge);

    // 名册键上写了一份按「不可变对象」封装的 112 KiB + 1 明文（压缩后单片）：解压到上限就停。
    let big = vec![b'a'; MUTABLE_MAX_PLAINTEXT + 1];
    let sealed = envelope::seal(&k, &roster, &big, Kind::Immutable).unwrap();
    assert!(sealed.shards.is_empty());
    let h = envelope::parse_head(&sealed.head.data).unwrap();
    let e = envelope::open_at(&k, SPACE, &roster, &h, envelope::reader(&sealed)).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::ObjectTooLarge);
    let e =
        envelope::open_json(&k, &roster, &h, Kind::Mutable, envelope::reader(&sealed)).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::ObjectTooLarge);
    // 同一份放在批的键上就是合法的。
    let sealed = envelope::seal(&k, &batch, &big, Kind::Immutable).unwrap();
    let h = envelope::parse_head(&sealed.head.data).unwrap();
    assert_eq!(
        envelope::open_at(&k, SPACE, &batch, &h, envelope::reader(&sealed)).unwrap(),
        big
    );
    // 恰好 112 KiB 的名册：通过。
    let exact = vec![b'a'; MUTABLE_MAX_PLAINTEXT];
    let sealed = envelope::seal(&k, &roster, &exact, Kind::Mutable).unwrap();
    let h = envelope::parse_head(&sealed.head.data).unwrap();
    assert_eq!(
        envelope::open_at(&k, SPACE, &roster, &h, envelope::reader(&sealed)).unwrap(),
        exact
    );
    assert_eq!(version(&json!({ "v": 1 })).unwrap(), Version::Known);
}

fn cov(n: u64, wide: bool) -> Cov {
    (0..n)
        .map(|i| {
            let mut e = CovEntry::prefix(i * 13);
            if wide && i % 4 == 0 {
                e.x = [i * 13 + 2, i * 13 + 7].into();
            }
            if wide && i % 7 == 0 {
                e.extra = Map::from_iter([("tag".to_owned(), json!("x"))]);
            }
            (
                StreamId {
                    site: (i % 10_000) as u16,
                    inc: Inc(i),
                },
                e,
            )
        })
        .collect()
}

#[test]
fn b_precheck_guarantees_the_split() {
    // 预检成功 ⇔ 切分成功，且方案里的每个对象与真正的明文逐字节同长。
    for (n, wide) in [(0, false), (1, true), (9, true), (120, false), (333, true)] {
        let c = cov(n, wide);
        let whole = b_plaintext(&c).unwrap();
        let layout = check_b(&c).unwrap();
        assert_eq!(layout.total, whole.len() as u64);
        for max in [70, 90, 200, 1_000, 5_000] {
            let plan = plan_b(&c, max);
            let split = split_b(&c, max);
            assert_eq!(plan.is_ok(), split.is_ok(), "{n} {max}");
            if let (Ok(plan), Ok(objects)) = (plan, split) {
                assert_eq!(plan.objects.len(), objects.len());
                for (slice, o) in plan.objects.iter().zip(&objects) {
                    assert_eq!(slice.bytes, o.plaintext.len());
                    assert!(o.plaintext.len() <= max);
                    assert_eq!((slice.first, slice.last), (o.first, o.last));
                }
            } else {
                assert_eq!(
                    plan_b(&c, max).unwrap_err().code,
                    SyncErrorCode::RekeyBoundaryTooLarge
                );
            }
        }
    }
    // 总大小远小于 1 GiB，分包却不可行：对象数超过 B_MAX_REFS。预检在冻结时就能发现。
    let c = cov(300, false);
    assert!(b_plaintext(&c).unwrap().len() < 20_000);
    let e = plan_b(&c, 60).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::RekeyBoundaryTooLarge);
    assert!(check_b(&c).is_ok());
    assert!(c.values().all(|e| e.p < LARGE_MIRROR_BYTES as u64));
}
