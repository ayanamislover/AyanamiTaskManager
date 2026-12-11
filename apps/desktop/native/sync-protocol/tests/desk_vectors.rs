//! 机器空间的向量（`docs/multi-device-sync.md` §10.1～§10.4、§10.6 的格式部分、配对码）：
//! `tests/vectors/desk/*.json` 由 Node 24 的 `Number#toString`、`JSON`、`crypto`、`zlib` 独立算出，规格里写明的
//! 期望值在生成时逐条断言过；这里核对 Rust 实现与它们逐字节一致。

use std::collections::BTreeSet;

use atm_sync_protocol::desk::envelope::{self, Kind, SealedV2};
use atm_sync_protocol::desk::ids::StreamId;
use atm_sync_protocol::desk::manifest::{Cov, covered, superset};
use atm_sync_protocol::desk::rekey::{b_plaintext, b_size};
use atm_sync_protocol::desk::{DeskKeys, docs, pairing, units};
use atm_sync_protocol::envelope::SealedPart;
use atm_sync_protocol::{SpaceKeys, jcs};
use serde_json::{Value, json};

fn load(name: &str) -> Value {
    let path = format!("{}/tests/vectors/desk/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

#[test]
fn jcs_numbers_match_ecmascript_bit_for_bit() {
    let v = load("jcs.json");
    let numbers = v["numbers"].as_array().unwrap();
    assert_eq!(numbers.len(), 28);
    for n in numbers {
        let bits = u64::from_str_radix(s(&n["bits"]), 16).unwrap();
        assert_eq!(
            jcs::format_f64(f64::from_bits(bits)).unwrap(),
            s(&n["text"]),
            "{}",
            s(&n["bits"])
        );
    }
    let random = v["random"].as_array().unwrap();
    assert!(random.len() > 3500);
    for r in random {
        let (bits, text) = s(r).split_once(':').unwrap();
        let x = f64::from_bits(u64::from_str_radix(bits, 16).unwrap());
        assert_eq!(jcs::format_f64(x).unwrap(), text, "{bits}");
        // 读回 JS 写出的文本再规范化，得到同样的文本（解析要正确舍入，见 Cargo.toml 的 float_roundtrip）。
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(jcs::to_string(&parsed).unwrap(), text, "{bits}");
    }
    for b in v["nonFinite"].as_array().unwrap() {
        let bits = u64::from_str_radix(s(b), 16).unwrap();
        assert!(jcs::format_f64(f64::from_bits(bits)).is_err(), "{}", s(b));
    }
    for t in v["texts"].as_array().unwrap() {
        let parsed: Value = serde_json::from_str(s(&t["input"])).unwrap();
        assert_eq!(
            jcs::to_string(&parsed).unwrap(),
            s(&t["output"]),
            "{}",
            s(&t["input"])
        );
    }
}

#[test]
fn jcs_objects_sort_by_utf16_and_escape_like_jcs() {
    let v = load("jcs.json");
    for o in v["objects"].as_array().unwrap() {
        let parsed: Value = serde_json::from_str(s(&o["input"])).unwrap();
        assert_eq!(jcs::to_string(&parsed).unwrap(), s(&o["output"]));
        assert_eq!(jcs::to_vec(&parsed).unwrap(), s(&o["output"]).as_bytes());
    }
}

#[test]
fn unit_and_checklist_digests() {
    let v = load("digest.json");
    for u in v["units"].as_array().unwrap() {
        let mirror = (!u["mirror"].is_null()).then_some(&u["mirror"]);
        let d = units::unit_digest(s(&u["t"]), &u["id"], mirror).unwrap();
        assert_eq!(
            atm_sync_protocol::encoding::to_hex(&d),
            s(&u["sha256"]),
            "{}",
            s(&u["jcs"])
        );
        let doc = json!({ "t": u["t"], "id": u["id"], "d": u8::from(mirror.is_none()), "v": u["mirror"] });
        assert_eq!(jcs::to_string(&doc).unwrap(), s(&u["jcs"]));
    }
    for c in v["checklist"].as_array().unwrap() {
        let got = units::ck_digest(
            c["evidence_required"].as_i64().unwrap(),
            s(&c["kind"]),
            s(&c["title"]),
            c["weight"].as_f64().unwrap(),
        )
        .unwrap();
        assert_eq!(got, s(&c["sha256"]), "{}", s(&c["jcs"]));
    }
}

#[test]
fn desk_keys_and_hash_names() {
    let v = load("keys.json");
    let k = DeskKeys::derive(s(&v["secret"])).unwrap();
    assert_eq!(k.kid(), s(&v["kid"]));
    assert_eq!(
        k.project_hash(s(&v["project"]["id"])),
        s(&v["project"]["P"])
    );
    assert_eq!(k.code_hash(s(&v["code"]["code"])), s(&v["code"]["C"]));
    assert_eq!(
        k.item_hash(s(&v["item"]["project"]), s(&v["item"]["task"])),
        s(&v["item"]["E"])
    );
    // 同一串密钥，手机空间的 kid 不同：两种空间的钥互不相通。
    let phone = SpaceKeys::derive(s(&v["secret"])).unwrap();
    assert_eq!(phone.kid, s(&v["phoneKid"]));
    assert_ne!(phone.kid, k.kid());
}

/// 向量里的逻辑键都在空间 `0123456789abcdef01234567` 里。
fn kind_of(key: &str) -> Kind {
    Kind::of_key("0123456789abcdef01234567", key).unwrap()
}

fn parts(x: &Value) -> Vec<SealedPart> {
    x.as_array()
        .unwrap()
        .iter()
        .map(|p| SealedPart {
            key: s(&p["key"]).to_owned(),
            data: p["data"].clone(),
        })
        .collect()
}

#[test]
fn envelope_v2_fixed_iv_is_byte_exact() {
    let v = load("envelope_v2.json");
    let keys = DeskKeys::derive(s(&v["secret"])).unwrap();
    let f = &v["fixed"];
    let iv: [u8; 12] = (0..12)
        .map(|i| i as u8)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let sealed = envelope::seal_with_iv(
        &keys,
        s(&f["logicalKey"]),
        s(&f["plaintext"]).as_bytes(),
        Kind::Mutable,
        iv,
    )
    .unwrap();
    assert_eq!(sealed.head.data, f["head"]);
    assert_eq!(
        serde_json::to_string(&sealed.head.data).unwrap(),
        serde_json::to_string(&f["head"]).unwrap()
    );
    assert!(sealed.shards.is_empty());
    // 规格 §10.4 的明文就是项目清单按声明顺序写出的样子。
    let m =
        docs::ProjectManifest::parse(&serde_json::from_str(s(&f["plaintext"])).unwrap()).unwrap();
    assert_eq!(m.to_plaintext().unwrap(), s(&f["plaintext"]).as_bytes());
    let head = envelope::parse_head(&sealed.head.data).unwrap();
    let plain = envelope::open(
        &keys,
        s(&f["logicalKey"]),
        &head,
        Kind::Mutable,
        envelope::reader(&sealed),
    )
    .unwrap();
    assert_eq!(plain, s(&f["plaintext"]).as_bytes());
}

#[test]
fn envelope_v2_node_sealed_objects_open() {
    let v = load("envelope_v2.json");
    let keys = DeskKeys::derive(s(&v["secret"])).unwrap();
    let opened = v["open"].as_array().unwrap();
    assert_eq!(opened.len(), 2);
    for o in opened {
        let head = SealedPart {
            key: s(&o["head"]["key"]).to_owned(),
            data: o["head"]["data"].clone(),
        };
        let sealed = SealedV2 {
            head,
            shards: parts(&o["shards"]),
        };
        let h = envelope::parse_head(&sealed.head.data).unwrap();
        assert!(h.compressed, "{}", s(&o["name"]));
        let plain = envelope::open(
            &keys,
            s(&o["logicalKey"]),
            &h,
            kind_of(s(&o["logicalKey"])),
            envelope::reader(&sealed),
        )
        .unwrap();
        assert_eq!(plain, s(&o["plaintext"]).as_bytes(), "{}", s(&o["name"]));
        if s(&o["name"]) == "multiPart" {
            assert!(h.parts >= 2);
            // 缺一片：OBJECT_INCOMPLETE。
            let mut missing = sealed.clone();
            missing.shards.pop();
            let e = envelope::open(
                &keys,
                s(&o["logicalKey"]),
                &h,
                kind_of(s(&o["logicalKey"])),
                envelope::reader(&missing),
            )
            .unwrap_err();
            assert_eq!(e.code.as_str(), "OBJECT_INCOMPLETE");
        }
    }
}

#[test]
fn atmd1_pairing_codes() {
    let v = load("pairing_atmd1.json");
    let p = &v["payload"];
    let pairing = pairing::DeskPairing {
        relay_url: s(&p["u"]).to_owned(),
        app_id: s(&p["a"]).to_owned(),
        relay_token: s(&p["t"]).to_owned(),
        space_id: s(&p["s"]).to_owned(),
        space_secret: s(&p["k"]).to_owned(),
        host_name: s(&p["n"]).to_owned(),
        expires_at_ms: p["x"].as_u64().unwrap(),
    };
    assert_eq!(pairing::encode(&pairing).unwrap(), s(&v["code"]));
    for c in v["cases"].as_array().unwrap() {
        let got = pairing::decode(s(&c["code"]), c["now"].as_u64().unwrap());
        match c.get("error") {
            None => assert_eq!(got.unwrap(), pairing, "{}", s(&c["name"])),
            Some(e) => assert_eq!(got.unwrap_err().code.as_str(), s(e), "{}", s(&c["name"])),
        }
    }
    // 手机入口收到 atmd1:。
    let e =
        atm_sync_protocol::pairing::decode_pairing_code(s(&v["phoneEntry"]["code"])).unwrap_err();
    assert_eq!(e.code.as_str(), s(&v["phoneEntry"]["error"]));
    // 与 TS（packages/sync-protocol/test/pairing-keys.test.ts）逐字相同。
    assert_eq!(
        e.message(),
        "配对码用途不对：手机配对码以 atm1: 开头，多台电脑之间的配对码以 atmd1: 开头（这是多台电脑之间的配对码）"
    );
}

fn cov_of(v: &Value) -> Cov {
    atm_sync_protocol::desk::rekey::parse_b(&json!({ "v": 1, "k": "B", "cov": v })).unwrap()
}

#[test]
fn coverage_format_vectors() {
    let v = load("coverage.json");
    for c in v["covered"].as_array().unwrap() {
        let stream = StreamId::parse(s(&c["s"])).unwrap();
        assert_eq!(
            covered(&cov_of(&c["cov"]), stream, c["q"].as_u64().unwrap()),
            c["expect"].as_bool().unwrap(),
            "{c}"
        );
    }
    for c in v["superset"].as_array().unwrap() {
        let ret: BTreeSet<StreamId> = c["ret"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| StreamId::parse(s(r)).unwrap())
            .collect();
        assert_eq!(
            superset(&cov_of(&c["new"]), &cov_of(&c["old"]), &ret),
            c["expect"].as_bool().unwrap(),
            "{c}"
        );
    }
}

#[test]
fn b_size_vectors() {
    let v = load("b_size.json");
    for row in v.as_array().unwrap() {
        let cov = match row.get("generated") {
            Some(g) => {
                let p = g["p"].as_u64().unwrap();
                let streams: serde_json::Map<String, Value> = (0..g["count"].as_u64().unwrap())
                    .map(|i| (format!("0000.{i:016x}"), json!({ "p": p })))
                    .collect();
                cov_of(&Value::Object(streams))
            }
            None => cov_of(&row["cov"]),
        };
        let bytes = row["bytes"].as_u64().unwrap();
        assert_eq!(b_size(&cov).unwrap(), bytes, "{}", s(&row["name"]));
        let plain = b_plaintext(&cov).unwrap();
        assert_eq!(plain.len() as u64, bytes, "{}", s(&row["name"]));
        if let Some(text) = row.get("text") {
            assert_eq!(plain, s(text).as_bytes());
        }
    }
}

/// §5.11 勘误：同一记录里两个外置镜像与一个外置事件。块序号 k 在记录内连续（0、1 | 2 | 3），块明文的 i 是
/// 镜像或载荷内的序号（0、1 | 0 | 0）；块键由 (stream, q, k) 决定。
#[test]
fn record_block_numbers_and_chunk_indexes() {
    use atm_sync_protocol::desk::blob;
    use atm_sync_protocol::desk::keys::{Scope, record_block_key};
    use atm_sync_protocol::desk::record::{BlockNumbers, TxRecord};

    let v = load("blocks.json");
    let text_of = |rule: &Value| {
        let fill = s(&rule["fill"]).repeat(rule["count"].as_u64().unwrap() as usize);
        jcs::to_vec(&json!({ s(&rule["field"]): fill })).unwrap()
    };
    let stream = StreamId::parse(s(&v["stream"])).unwrap();
    let q = v["q"].as_u64().unwrap();
    let scope = Scope::project(s(&v["scope"])).unwrap();
    let mut numbers = BlockNumbers::default();
    let mut got = Vec::new();
    let mut refs = Vec::new();
    let texts: Vec<Vec<u8>> = v["mirrors"]
        .as_array()
        .unwrap()
        .iter()
        .chain(std::iter::once(&v["payload"]))
        .map(text_of)
        .collect();
    for text in &texts {
        let chunks = blob::split(text).unwrap();
        let ks = numbers.take(chunks.plaintexts.len()).unwrap();
        for (i, (k, pt)) in ks.iter().zip(&chunks.plaintexts).enumerate() {
            let key = record_block_key(s(&v["space"]), &scope, stream, q, *k).unwrap();
            got.push(json!({ "k": k, "i": i, "key": key, "bytes": pt.len(), "sha256": atm_sync_protocol::crypto::sha256_hex(pt) }));
        }
        refs.push((ks, chunks.h));
    }
    assert_eq!(Value::Array(got), v["blocks"]);
    let rev = format!("0193f5c2a1b20000.00000001.{}", "ab".repeat(32));
    let ops: Vec<Value> = refs[..2]
        .iter()
        .enumerate()
        .map(|(n, (o, h))| json!({ "t": "wic", "id": format!("01J{n}"), "r": rev, "b": null, "cr": rev, "o": o, "h": h }))
        .collect();
    let record = json!({
        "q": q, "hlc": "0193f5c2a1b20000", "ltx": "cd".repeat(16), "part": 0, "parts": 1, "ops": ops,
        "ev": [{ "id": "01E", "type": "progress.added", "payload": null, "po": refs[2].0, "ph": refs[2].1 }],
        "crit": [], "pv": 1
    });
    let parsed = TxRecord::parse(&record).unwrap();
    assert_eq!(parsed.to_bytes().unwrap(), s(&v["record"]).as_bytes());
}
