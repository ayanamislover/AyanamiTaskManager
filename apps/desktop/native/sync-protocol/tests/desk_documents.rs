//! 小文档（§5.4～§5.6、§5.13、§5.14）的格式、往返与上限。

use atm_sync_protocol::desk::docs::{
    ClaimDoc, CodeDoc, DeviceDoc, MovedDoc, ProjectManifest, RevokedDoc, WantItem, claim_is_live,
};
use atm_sync_protocol::desk::ids::Inc;
use atm_sync_protocol::desk::keys::Scope;
use atm_sync_protocol::desk::limits::{CLAIM_LEASE, DEVICE_WANT_MAX};
use serde_json::{Value, json};

const P: &str = "f88e8c70446df724a856";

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
