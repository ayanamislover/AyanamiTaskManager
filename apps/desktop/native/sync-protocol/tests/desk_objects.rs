//! 不可变对象：事务记录与批/段（§5.8、§5.9）、检查点分区（§5.10）、外置块（§5.11）、B 对象（§5.12）。

use std::collections::BTreeSet;

use atm_sync_protocol::SyncErrorCode;
use atm_sync_protocol::crypto::sha256_hex;
use atm_sync_protocol::desk::blob;
use atm_sync_protocol::desk::ids::{Hlc, Inc, Rev, StreamId};
use atm_sync_protocol::desk::limits::{
    CHUNK_RAW_MAX, LARGE_MIRROR_BYTES, MAX_Q, OBJECT_MAX_PLAINTEXT, PARTITION_MAX_PREFIX,
    RECORD_MAX, SEGMENT_TARGET_BYTES,
};
use atm_sync_protocol::desk::manifest::{CovEntry, parts_well_formed};
use atm_sync_protocol::desk::partition::{self, Partition, key_hash, record_key};
use atm_sync_protocol::desk::record::{Body, Log, LogKind, Op, OpKind, TxRecord, pack};
use atm_sync_protocol::desk::rekey::{self, b_size, split_b};
use atm_sync_protocol::jcs;
use serde_json::{Map, Value, json};

type Edit = Box<dyn Fn(&mut Map<String, Value>)>;

fn rev(n: u64) -> String {
    Rev {
        hlc: Hlc(n),
        site: 1,
        digest: [7; 32],
    }
    .to_string()
}

fn stream() -> StreamId {
    StreamId {
        site: 1,
        inc: Inc(0x77ab),
    }
}

fn record(q: u64, filler: usize) -> TxRecord {
    let ops = json!([
        { "t": "wic", "id": "01J", "r": rev(q), "b": null, "cr": rev(q), "v": { "local_no": 2_000_012, "title": "x".repeat(filler) } },
        { "t": "rel", "id": ["01A", "01B", "BLOCKS"], "r": rev(q), "b": rev(q - 1), "d": 1 },
        { "t": "wia", "id": "01J", "m": { "last_evidence_at": "2026-12-10T08:00:00.000Z" } },
        { "t": "pu", "id": "01K", "r": rev(q), "a": { "work_item_id": "01J", "summary": "s" }, "fw": 1 },
        { "t": "wic", "id": "01L", "r": rev(q), "b": null, "cr": rev(q), "o": [0, 1], "h": "ab".repeat(32) }
    ]);
    TxRecord::parse(&json!({
        "q": q, "hlc": "0193f5c2a1b20000", "ltx": "cd".repeat(16), "part": 0, "parts": 1,
        "ops": ops,
        "ev": [
            { "id": "01E", "type": "work.started", "payload": {}, "created_at": "t" },
            { "id": "01F", "type": "progress.added", "payload": null, "po": [2], "ph": "ef".repeat(32), "created_at": "t" }
        ],
        "crit": [], "pv": 1
    }))
    .unwrap()
}

#[test]
fn records_parse_every_op_shape_and_round_trip() {
    let r = record(46, 3);
    assert!(matches!(
        r.ops[0].kind,
        OpKind::L {
            body: Body::Mirror(_),
            cr: Some(_),
            ..
        }
    ));
    assert!(matches!(
        r.ops[1].kind,
        OpKind::L {
            body: Body::Deleted,
            cr: None,
            ..
        }
    ));
    assert!(matches!(r.ops[2].kind, OpKind::M { .. }));
    assert!(matches!(r.ops[3].kind, OpKind::A { .. }) && r.ops[3].fw);
    assert!(
        matches!(&r.ops[4].kind, OpKind::L { body: Body::External { blocks, .. }, .. } if blocks == &[0, 1])
    );
    assert_eq!(TxRecord::parse(&r.to_json()).unwrap(), r);
}

#[test]
fn malformed_ops_are_rejected() {
    let good = record(46, 3).ops[0].to_json();
    let edits: Vec<(&str, Edit)> = vec![
        (
            "unknown t",
            Box::new(|m| {
                m.insert("t".into(), json!("zzz"));
            }),
        ),
        (
            "numbered without cr",
            Box::new(|m| {
                m.remove("cr");
            }),
        ),
        (
            "not numbered with cr",
            Box::new(|m| {
                m.insert("t".into(), json!("wis"));
            }),
        ),
        (
            "both v and d",
            Box::new(|m| {
                m.insert("d".into(), json!(1));
            }),
        ),
        (
            "no body",
            Box::new(|m| {
                m.remove("v");
            }),
        ),
        (
            "bad rev",
            Box::new(|m| {
                m.insert("r".into(), json!("x"));
            }),
        ),
        (
            "bad id",
            Box::new(|m| {
                m.insert("id".into(), json!(5));
            }),
        ),
        (
            "fw not 1",
            Box::new(|m| {
                m.insert("fw".into(), json!(2));
            }),
        ),
    ];
    for (name, edit) in edits {
        let mut m = good.as_object().unwrap().clone();
        edit(&mut m);
        assert!(Op::parse(&Value::Object(m)).is_err(), "{name}");
    }
    let mut rec = record(46, 3).to_json();
    rec["part"] = json!(1);
    assert!(TxRecord::parse(&rec).is_err(), "part ≥ parts");
    let mut rec = record(46, 3).to_json();
    rec["ev"][1]["ph"] = json!("short");
    assert!(TxRecord::parse(&rec).is_err(), "bad ph");
}

#[test]
fn batch_shell_is_small_and_a_full_record_always_fits() {
    let worst = Log {
        kind: LogKind::Segment,
        stream: StreamId {
            site: 9_999,
            inc: Inc(u64::MAX),
        },
        from: MAX_Q,
        to: MAX_Q,
        txs: vec![],
        extra: Map::new(),
    };
    assert!(serde_json::to_vec(&worst.to_json()).unwrap().len() <= 200);
    // 一条接近 RECORD_MAX 的记录单独成批，不超过 OBJECT_MAX_PLAINTEXT。
    let base = record(1, 0).to_bytes().unwrap().len();
    let big = record(1, RECORD_MAX - base);
    assert_eq!(big.to_bytes().unwrap().len(), RECORD_MAX);
    let batches = pack(
        LogKind::Batch,
        stream(),
        vec![big.clone()],
        OBJECT_MAX_PLAINTEXT,
    )
    .unwrap();
    assert_eq!(batches.len(), 1);
    assert!(batches[0].1.len() <= OBJECT_MAX_PLAINTEXT);
    let over = record(1, RECORD_MAX - base + 1);
    assert_eq!(
        over.to_bytes().unwrap_err().code,
        SyncErrorCode::ObjectTooLarge
    );
}

#[test]
fn pack_splits_by_serialized_size_and_keeps_q_contiguous() {
    let records: Vec<TxRecord> = (1..=40).map(|q| record(q, 20_000)).collect();
    let segments = pack(
        LogKind::Segment,
        stream(),
        records.clone(),
        SEGMENT_TARGET_BYTES,
    )
    .unwrap();
    assert!(segments.len() > 1);
    let mut next = 1;
    for (log, bytes) in &segments {
        assert_eq!(log.from, next);
        next = log.to + 1;
        // 计算的大小就是真正序列化的大小。
        assert_eq!(&log.to_plaintext().unwrap(), bytes);
        assert!(bytes.len() <= SEGMENT_TARGET_BYTES || log.txs.len() == 1);
        let back = Log::parse(&serde_json::from_slice(bytes).unwrap(), LogKind::Segment).unwrap();
        assert_eq!(&back, log);
        assert!(Log::parse(&serde_json::from_slice(bytes).unwrap(), LogKind::Batch).is_err());
    }
    assert_eq!(next, 41);
    // 批的上限是 OBJECT_MAX_PLAINTEXT：40 条约 800 KB 装一个批。
    assert_eq!(
        pack(LogKind::Batch, stream(), records, OBJECT_MAX_PLAINTEXT)
            .unwrap()
            .len(),
        1
    );
    // q 不连续。
    assert!(
        pack(
            LogKind::Batch,
            stream(),
            vec![record(1, 1), record(3, 1)],
            OBJECT_MAX_PLAINTEXT
        )
        .is_err()
    );
    // from/to 与 txs 对不上。
    let (log, _) = &pack(
        LogKind::Batch,
        stream(),
        vec![record(5, 1), record(6, 1)],
        OBJECT_MAX_PLAINTEXT,
    )
    .unwrap()[0];
    let mut bad = log.to_json();
    bad["to"] = json!(7);
    assert!(Log::parse(&bad, LogKind::Batch).is_err());
}

fn head(id: &str, o: Option<Vec<String>>) -> Value {
    json!({ "id": id, "r": rev(1), "b": null, "cr": rev(1), "v": { "title": id }, "o": o, "h": null })
}

#[test]
fn partitions_split_by_record_key_hash() {
    let entries: Vec<Value> = (0..300)
        .map(|i| head(&format!("01J{i:05}"), None))
        .collect();
    // 整个放得下：一个 pre = "" 的分区。
    let one = partition::plan("wic", entries.clone()).unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].partition.pre, "");
    // 目标调小：拆成若干个，前缀两两不重叠、按 pre 排序，每条记录都在自己哈希的前缀下。
    let many =
        partition::plan_with_target("wic", entries.clone(), 4_000, OBJECT_MAX_PLAINTEXT).unwrap();
    assert!(many.len() > 16);
    let refs: Vec<_> = many
        .iter()
        .enumerate()
        .map(|(i, p)| p.part_ref(&format!("{i:032x}")))
        .collect();
    assert!(parts_well_formed(&refs));
    let mut total = 0;
    for p in &many {
        assert_eq!(sha256_hex(&p.plaintext), p.h);
        assert!(p.plaintext.len() <= 4_000);
        let back = Partition::parse(&serde_json::from_slice(&p.plaintext).unwrap()).unwrap();
        assert_eq!(back, p.partition);
        for e in &p.partition.entries {
            assert!(key_hash(&record_key("wic", e).unwrap()).starts_with(&p.partition.pre));
        }
        total += p.partition.entries.len();
    }
    assert_eq!(total, 300);
    // 输入顺序不影响明文与 h（JCS、按记录键排序）。
    let mut reversed = entries.clone();
    reversed.reverse();
    let again = partition::plan_with_target("wic", reversed, 4_000, OBJECT_MAX_PLAINTEXT).unwrap();
    assert_eq!(
        again.iter().map(|p| &p.h).collect::<Vec<_>>(),
        many.iter().map(|p| &p.h).collect::<Vec<_>>()
    );
    // 记录键重复。
    assert!(partition::plan("wic", vec![head("a", None), head("a", None)]).is_err());
}

#[test]
fn partition_at_max_prefix_still_too_big_is_partition_full() {
    let entries: Vec<Value> = (0..4).map(|i| head(&format!("big{i}"), None)).collect();
    // 目标极小：拆到 PARTITION_MAX_PREFIX 位为止，单条也超过上限就报 CHECKPOINT_PARTITION_FULL。
    let e = partition::plan_with_target("wic", entries.clone(), 10, 50).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::CheckpointPartitionFull);
    let deep = partition::plan_with_target("wic", entries, 10, OBJECT_MAX_PLAINTEXT).unwrap();
    assert!(
        deep.iter()
            .all(|p| p.partition.pre.len() == PARTITION_MAX_PREFIX)
    );
}

#[test]
fn partition_contents_and_block_refs() {
    let a1 = "11".repeat(16);
    let a2 = "22".repeat(16);
    let planned = partition::plan(
        "wic",
        vec![
            head("x", Some(vec![a2.clone(), a1.clone()])),
            head("y", Some(vec![a1.clone()])),
        ],
    )
    .unwrap();
    assert_eq!(planned[0].o, vec![a1.clone(), a2.clone()]);
    let hev = json!({ "id": "01E", "hlc": "0193f5c2a1b20000", "e": { "id": "01E", "payload": null, "po": [a2], "ph": "ab".repeat(32) } });
    let p = partition::plan("$hev", vec![hev]).unwrap();
    assert_eq!(p[0].o.len(), 1);
    let vers = json!({ "u": "wic|\"x\"", "r": rev(1), "b": null });
    assert_eq!(
        record_key("$vers", &vers).unwrap(),
        format!("wic|\"x\"#{}", rev(1))
    );
    // 只装一种东西：$vers 分区里出现 heads 就不对。
    let mut doc: Value =
        serde_json::from_slice(&partition::plan("$vers", vec![vers]).unwrap()[0].plaintext)
            .unwrap();
    doc["heads"] = json!([head("x", None)]);
    assert!(Partition::parse(&doc).is_err());
    // 记录键不在 pre 之下。
    let mut doc: Value = serde_json::from_slice(&planned[0].plaintext).unwrap();
    let wrong = if key_hash("wic|\"x\"").starts_with('0') {
        "1"
    } else {
        "0"
    };
    doc["pre"] = json!(wrong);
    assert!(Partition::parse(&doc).is_err());
}

#[test]
fn large_mirrors_are_chunked_and_verified() {
    // §5.11 的三种证据载荷：120,040、80,040 字节不外置，240,040 字节外置。
    assert!(!blob::needs_external(120_040) && !blob::needs_external(80_040));
    assert!(blob::needs_external(240_040));
    assert!(
        !blob::needs_external(LARGE_MIRROR_BYTES) && blob::needs_external(LARGE_MIRROR_BYTES + 1)
    );

    // 恰好 CHUNK_RAW_MAX 字节的一块：base64url 4,194,048 个字符，整体明文不超过 OBJECT_MAX_PLAINTEXT。
    let text: Vec<u8> = (0..CHUNK_RAW_MAX + 10).map(|i| (i % 251) as u8).collect();
    let chunks = blob::split(&text).unwrap();
    assert_eq!(chunks.plaintexts.len(), 2);
    assert_eq!(blob::chunk_count(text.len()), 2);
    let first: Value = serde_json::from_slice(&chunks.plaintexts[0]).unwrap();
    assert_eq!(first["c"].as_str().unwrap().len(), 4_194_048);
    assert!(chunks.plaintexts[0].len() <= OBJECT_MAX_PLAINTEXT);
    assert_eq!(jcs::to_vec(&first).unwrap(), chunks.plaintexts[0]);
    let values: Vec<Value> = chunks
        .plaintexts
        .iter()
        .map(|p| serde_json::from_slice(p).unwrap())
        .collect();
    assert_eq!(blob::assemble(&values, &chunks.h).unwrap(), text);
    // 顺序错、缺块、摘要不符。
    let swapped = vec![values[1].clone(), values[0].clone()];
    assert!(blob::assemble(&swapped, &chunks.h).is_err());
    let e = blob::assemble(&values[..1], &chunks.h).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::DecryptFailed);
    let small = blob::split(b"{\"a\":1}").unwrap();
    assert_eq!(
        String::from_utf8(small.plaintexts[0].clone()).unwrap(),
        "{\"c\":\"eyJhIjoxfQ\",\"i\":0,\"k\":\"o\",\"v\":1}"
    );
}

fn cov(n: u64) -> atm_sync_protocol::desk::manifest::Cov {
    (0..n)
        .map(|i| {
            let x: BTreeSet<u64> = if i % 3 == 0 {
                [i + 2, i + 9, 1_000_000 + i].into()
            } else {
                BTreeSet::new()
            };
            (
                StreamId {
                    site: (i % 10_000) as u16,
                    inc: Inc(i * 7919),
                },
                CovEntry {
                    p: i,
                    x,
                    extra: Map::new(),
                },
            )
        })
        .collect()
}

#[test]
fn b_size_is_exact_and_b_splits_in_stream_order() {
    for n in [0, 1, 2, 5, 37, 400] {
        let c = cov(n);
        assert_eq!(
            b_size(&c).unwrap(),
            rekey::b_plaintext(&c).unwrap().len() as u64,
            "{n}"
        );
    }
    let c = cov(400);
    let objects = split_b(&c, 2_000).unwrap();
    assert!(objects.len() > 5);
    let mut merged = atm_sync_protocol::desk::manifest::Cov::new();
    let mut prev_last: Option<StreamId> = None;
    for o in &objects {
        assert!(o.plaintext.len() <= 2_000);
        assert_eq!(sha256_hex(&o.plaintext), o.h);
        let part = rekey::parse_b(&serde_json::from_slice(&o.plaintext).unwrap()).unwrap();
        assert_eq!(part.keys().next(), Some(&o.first));
        assert_eq!(part.keys().next_back(), Some(&o.last));
        assert!(prev_last.is_none_or(|p| p < o.first));
        prev_last = Some(o.last);
        merged.extend(part);
    }
    assert_eq!(merged, c);
    assert!(
        split_b(&Default::default(), OBJECT_MAX_PLAINTEXT)
            .unwrap()
            .is_empty()
    );
    // 对象数超过 B_MAX_REFS，或单条流放不进一个对象：REKEY_BOUNDARY_TOO_LARGE，不截断。
    let e = split_b(&cov(400), 60).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::RekeyBoundaryTooLarge);
    let e = split_b(&cov(300), 80).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::RekeyBoundaryTooLarge);
    assert_eq!(rekey::B_MAX_BYTES, 1 << 30);
}
