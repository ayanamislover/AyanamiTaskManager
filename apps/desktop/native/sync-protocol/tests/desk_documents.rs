//! 小文档（§5.4～§5.6、§5.13、§5.14）与检查点清单（§5.7）的格式、往返与上限。

use atm_sync_protocol::SyncErrorCode;
use atm_sync_protocol::desk::docs::{
    ClaimDoc, CodeDoc, DeviceDoc, MovedDoc, ProjectManifest, RevokedDoc, WantItem, claim_is_live,
};
use atm_sync_protocol::desk::ids::{Inc, StreamId};
use atm_sync_protocol::desk::keys::Scope;
use atm_sync_protocol::desk::limits::{CLAIM_LEASE, DEVICE_WANT_MAX, MUTABLE_MAX_PLAINTEXT};
use atm_sync_protocol::desk::manifest::Manifest;
use serde_json::{Value, json};

const P: &str = "f88e8c70446df724a856";

type Edit = Box<dyn Fn(&mut Value)>;

#[test]
fn device_doc_round_trips() {
    let doc = json!({
        "v": 1, "k": "dev", "site": 1, "inc": "9f3c2a7b10e4d5c6",
        "applied": { P: { "0000.9f3c2a7b10e4d5c6": 120, "0001.77ab000000000000": 45 }, "kb": {} },
        "want": [{ "p": P, "u": "wic|\"01J\"" }, { "p": "kb", "u": "kb|\"rust-errors\"" }],
        "later": [1]
    });
    let d = DeviceDoc::parse(&doc).unwrap();
    assert_eq!(d.applied[&Scope::project(P).unwrap()].len(), 2);
    assert_eq!(d.want[1].scope, Scope::Kb);
    let back: Value = serde_json::from_slice(&d.to_plaintext().unwrap()).unwrap();
    assert_eq!(DeviceDoc::parse(&back).unwrap(), d);
    assert_eq!(back["later"], json!([1]));

    let mut too_many = d.clone();
    too_many.want = (0..=DEVICE_WANT_MAX)
        .map(|i| WantItem {
            scope: Scope::Kb,
            unit_key: format!("kb|\"{i}\""),
            extra: Default::default(),
        })
        .collect();
    assert!(too_many.to_plaintext().is_err());
    assert!(DeviceDoc::parse(&too_many.to_json()).is_err());
    let mut bad = doc.clone();
    bad["applied"]["nothex"] = json!({});
    assert!(DeviceDoc::parse(&bad).is_err());
}

#[test]
fn small_documents_round_trip() {
    let code = json!({"v": 1, "k": "code", "project": "01JFZ8M2Q4G7R5T6Y8V9W0X1Z0", "code": "ATM"});
    assert_eq!(CodeDoc::parse(&code).unwrap().to_json(), code);
    assert!(CodeDoc::parse(&json!({"v": 1, "k": "code", "project": "x", "code": "atm"})).is_err());

    let m = json!({"v": 1, "k": "m", "id": "01JFZ8M2Q4G7R5T6Y8V9W0X1Z0", "code": "ATM", "home": 0, "deleted": false});
    let pm = ProjectManifest::parse(&m).unwrap();
    assert_eq!(pm.to_json(), m);
    assert!(ProjectManifest::parse(&json!({"v": 2, "k": "m"})).is_err());

    let k = json!({"v": 1, "k": "k", "site": 1, "inc": "0000000000000abc", "session": "01S", "op": "op-1", "hlc": "0193f5c2a1b20000"});
    let claim = ClaimDoc::parse(&k).unwrap();
    assert_eq!(claim.inc, Inc(0xabc));
    assert_eq!(claim.to_json(), k);

    let revoked =
        json!({"v": 1, "k": "revoked", "by": 0, "site": 1, "at": "2026-12-20T00:00:00.000Z"});
    assert_eq!(RevokedDoc::parse(&revoked).unwrap().to_json(), revoked);
    let moved = json!({"v": 1, "k": "moved", "at": "2026-12-20T00:00:00.000Z"});
    assert_eq!(MovedDoc::parse(&moved).unwrap().to_json(), moved);
    // 种类对不上。
    assert!(MovedDoc::parse(&revoked).is_err());
}

#[test]
fn claim_validity_uses_the_lease() {
    let lease = CLAIM_LEASE.as_millis() as u64;
    assert!(claim_is_live(1_000, 1_000 + lease - 1));
    assert!(!claim_is_live(1_000, 1_000 + lease));
}

fn manifest_doc() -> Value {
    json!({
        "v": 1, "k": "cm", "gen": 42, "rg": 39, "level": 1, "by": 1, "at": "2026-12-10T08:00:00.000Z",
        "cov": { "0000.9f3c2a7b10e4d5c6": { "p": 1200, "x": [1203, 1207] }, "0001.77ab000000000000": { "p": 45 } },
        "parts": [
            { "t": "$conf", "pre": "", "a": "00".repeat(16), "h": "11".repeat(32), "n": 3, "b": 400, "o": [] },
            { "t": "wic", "pre": "3", "a": "22".repeat(16), "h": "33".repeat(32), "n": 812, "b": 401_233, "o": ["44".repeat(16)] },
            { "t": "wic", "pre": "a", "a": "55".repeat(16), "h": "66".repeat(32), "n": 1, "b": 10, "o": [] }
        ],
        "policy": { "gen": 3, "records": true, "sessions": false },
        "T": 1_756_684_800_000_u64,
        "maxNo": { "0": { "work_item": 1290, "record": 77 }, "1": { "work_item": 14 } },
        "rekey": null
    })
}

#[test]
fn manifest_round_trips() {
    let doc = manifest_doc();
    let m = Manifest::parse(&doc, false).unwrap();
    assert_eq!(m.generation, 42);
    assert_eq!(m.max_no[&0]["work_item"], 1290);
    assert_eq!(m.to_json(), doc);
    let plain = m.to_plaintext().unwrap();
    assert!(!Manifest::is_soft_full(&plain));
    // 知识库的清单不能有 policy；项目的必须有。
    assert!(Manifest::parse(&doc, true).is_err());
    let mut kb = doc.clone();
    kb.as_object_mut().unwrap().remove("policy");
    assert!(Manifest::parse(&kb, true).is_ok());
    assert!(Manifest::parse(&kb, false).is_err());

    let mut rekey = doc.clone();
    rekey["rekey"] = json!({
        "from": "fedcba9876543210fedcba98", "revoked": 1,
        "parts": [{ "a": "77".repeat(16), "h": "88".repeat(32), "first": "0000.0000000000000000", "last": "0001.0000000000000000" }]
    });
    let m = Manifest::parse(&rekey, false).unwrap();
    assert_eq!(
        m.rekey.as_ref().unwrap().parts[0].last,
        StreamId::parse("0001.0000000000000000").unwrap()
    );
    assert_eq!(m.to_json(), rekey);
}

#[test]
fn manifest_rejects_malformed_fields() {
    let doc = manifest_doc();
    let edits: Vec<(&str, Edit)> = vec![
        ("rg > gen", Box::new(|d| d["rg"] = json!(43))),
        (
            "x not above p",
            Box::new(|d| d["cov"]["0000.9f3c2a7b10e4d5c6"]["x"] = json!([1200])),
        ),
        (
            "x not ascending",
            Box::new(|d| d["cov"]["0000.9f3c2a7b10e4d5c6"]["x"] = json!([1207, 1203])),
        ),
        (
            "x duplicate",
            Box::new(|d| d["cov"]["0000.9f3c2a7b10e4d5c6"]["x"] = json!([1203, 1203])),
        ),
        (
            "parts unsorted",
            Box::new(|d| d["parts"].as_array_mut().unwrap().swap(1, 2)),
        ),
        (
            "parts overlap",
            Box::new(|d| d["parts"][2]["pre"] = json!("3a")),
        ),
        (
            "prefix too long",
            Box::new(|d| d["parts"][2]["pre"] = json!("abcdef012")),
        ),
        ("unknown t", Box::new(|d| d["parts"][2]["t"] = json!("zzz"))),
        ("maxNo site", Box::new(|d| d["maxNo"]["01"] = json!({}))),
        (
            "bad stream",
            Box::new(|d| d["cov"]["1.x"] = json!({"p": 1})),
        ),
    ];
    for (name, edit) in edits {
        let mut bad = doc.clone();
        edit(&mut bad);
        assert!(Manifest::parse(&bad, false).is_err(), "{name}");
    }
}

#[test]
fn manifest_over_the_limit_is_checkpoint_manifest_full() {
    let with_streams = |count: u64| {
        let mut m = Manifest::parse(&manifest_doc(), false).unwrap();
        for n in 0..count {
            m.cov.insert(
                StreamId {
                    site: (n % 10_000) as u16,
                    inc: Inc(n),
                },
                Default::default(),
            );
        }
        m
    };
    // 每条流约 32 字节：4000 条超过硬上限，2800 条在软上限与硬上限之间。
    let e = with_streams(4_000).to_plaintext().unwrap_err();
    assert_eq!(e.code, SyncErrorCode::CheckpointManifestFull);
    let soft = with_streams(2_800).to_plaintext().unwrap();
    assert!(soft.len() <= MUTABLE_MAX_PLAINTEXT && Manifest::is_soft_full(&soft));
    // 写出前同样核对 parts 的排序。
    let mut unsorted = Manifest::parse(&manifest_doc(), false).unwrap();
    unsorted.parts.swap(0, 1);
    assert_eq!(
        unsorted.to_plaintext().unwrap_err().code,
        SyncErrorCode::SchemaInvalid
    );
}
