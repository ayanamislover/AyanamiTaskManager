//! 机器空间的信封 v2（封装后大小检查、读取失败的分类）、文档键（§2.8 的最长长度、分类往返）与错误码。

use atm_sync_protocol::desk::envelope::{self, Kind};
use atm_sync_protocol::desk::ids::{Inc, StreamId};
use atm_sync_protocol::desk::keys::{self, DeskKeyKind, Scope};
use atm_sync_protocol::desk::limits::{
    MAX_PARTS_V2, MAX_Q, MAX_SITE, MUTABLE_MAX_PLAINTEXT, OBJECT_MAX_PLAINTEXT, RELAY_DATA_MAX,
};
use atm_sync_protocol::desk::{DeskKeys, Version, version};
use atm_sync_protocol::encoding::to_base64url;
use atm_sync_protocol::keys::is_doc_key;
use atm_sync_protocol::{SyncErrorCode, seal_object};
use serde_json::json;
use sha2::{Digest, Sha256};

const SPACE: &str = "0123456789abcdef01234567";

fn keys() -> DeskKeys {
    DeskKeys::derive(&to_base64url(&[9u8; 32])).unwrap()
}

/// 不可压缩的字节（逐段 SHA-256）：deflate 只会让它变长。
fn incompressible(n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(n + 32);
    let mut i = 0u64;
    while out.len() < n {
        out.extend_from_slice(&Sha256::digest(i.to_le_bytes()));
        i += 1;
    }
    out.truncate(n);
    out
}

#[test]
fn mutable_plaintext_at_the_limit_seals_to_one_part() {
    let k = keys();
    let key = keys::roster_key(SPACE).unwrap();
    let plain = incompressible(MUTABLE_MAX_PLAINTEXT);
    let sealed = envelope::seal(&k, &key, &plain, Kind::Mutable).unwrap();
    assert!(sealed.shards.is_empty());
    assert!(serde_json::to_vec(&sealed.head.data).unwrap().len() < RELAY_DATA_MAX);
    let head = envelope::parse_head(&sealed.head.data).unwrap();
    assert_eq!(
        envelope::open_at(&k, SPACE, &key, &head, envelope::reader(&sealed)).unwrap(),
        plain
    );
    let e = envelope::seal(
        &k,
        &key,
        &incompressible(MUTABLE_MAX_PLAINTEXT + 1),
        Kind::Mutable,
    )
    .unwrap_err();
    assert_eq!(e.code, SyncErrorCode::ObjectTooLarge);
}

#[test]
fn immutable_plaintext_at_the_limit_fits_in_48_parts() {
    let k = keys();
    let stream = StreamId {
        site: 1,
        inc: Inc(7),
    };
    let key = keys::batch_key(SPACE, &Scope::Kb, stream, 1).unwrap();
    let plain = incompressible(OBJECT_MAX_PLAINTEXT);
    let sealed = envelope::seal(&k, &key, &plain, Kind::Immutable).unwrap();
    let n = sealed.shards.len() + 1;
    assert!((30..=MAX_PARTS_V2).contains(&n), "{n}");
    let head = envelope::parse_head(&sealed.head.data).unwrap();
    for (i, s) in sealed.shards.iter().enumerate() {
        assert_eq!(s.key, format!("{key}.{}.{}", head.digest, i + 1));
        assert!(is_doc_key(&s.key));
        assert!(serde_json::to_vec(&s.data).unwrap().len() < RELAY_DATA_MAX);
    }
    assert_eq!(
        envelope::open_at(&k, SPACE, &key, &head, envelope::reader(&sealed)).unwrap(),
        plain
    );
    let e = envelope::seal(
        &k,
        &key,
        &incompressible(OBJECT_MAX_PLAINTEXT + 1),
        Kind::Immutable,
    )
    .unwrap_err();
    assert_eq!(e.code, SyncErrorCode::ObjectTooLarge);
}

#[test]
fn read_failures_are_classified() {
    let k = keys();
    let key = keys::partition_key(SPACE, &Scope::Kb, &"ab".repeat(16)).unwrap();
    let plain = incompressible(300_000);
    let sealed = envelope::seal(&k, &key, &plain, Kind::Immutable).unwrap();
    let head = envelope::parse_head(&sealed.head.data).unwrap();

    // 另一个写者的分片（不同 d）不会被读到：分片键里带 d，读不到就是 OBJECT_INCOMPLETE。
    let mut other = sealed.clone();
    other.shards[0].key = other.shards[0]
        .key
        .replace(&head.digest, "0000000000000000");
    let e = envelope::open_at(&k, SPACE, &key, &head, envelope::reader(&other)).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::ObjectIncomplete);

    // 片里的 d 与第 0 片不符：OBJECT_INCOMPLETE。
    let mut stale = sealed.clone();
    stale.shards[0].data["d"] = json!("0000000000000000");
    let e = envelope::open_at(&k, SPACE, &key, &head, envelope::reader(&stale)).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::ObjectIncomplete);

    // 各片齐全、密文被改：DECRYPT_FAILED。
    let mut tampered = sealed.clone();
    let c = tampered.shards[0].data["c"].as_str().unwrap().to_owned();
    let flipped = if c.starts_with('A') { "B" } else { "A" };
    tampered.shards[0].data["c"] = json!(format!("{flipped}{}", &c[1..]));
    let e = envelope::open_at(&k, SPACE, &key, &head, envelope::reader(&tampered)).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::DecryptFailed);

    // 别的空间的钥：KEY_MISMATCH。
    let e = envelope::open_at(
        &DeskKeys::derive(&to_base64url(&[1u8; 32])).unwrap(),
        SPACE,
        &key,
        &head,
        envelope::reader(&sealed),
    )
    .unwrap_err();
    assert_eq!(e.code, SyncErrorCode::KeyMismatch);

    // AAD 是逻辑键：换个键打不开。
    let moved = keys::partition_key(SPACE, &Scope::Kb, &"cd".repeat(16)).unwrap();
    let mut relabeled = sealed.clone();
    for s in &mut relabeled.shards {
        s.key = s.key.replace(&key, &moved);
    }
    let e = envelope::open_at(&k, SPACE, &moved, &head, envelope::reader(&relabeled)).unwrap_err();
    assert_eq!(e.code, SyncErrorCode::DecryptFailed);
}

#[test]
fn v1_envelopes_and_phone_keys_are_rejected() {
    let secret = to_base64url(&[3u8; 32]);
    let phone = atm_sync_protocol::SpaceKeys::derive(&secret).unwrap();
    let v1 = seal_object(&phone, "atm1/x", &json!({ "v": 1 })).unwrap();
    assert_eq!(
        envelope::parse_head(&v1[0].data).unwrap_err().code,
        SyncErrorCode::SchemaInvalid
    );
    // 同一串密钥在机器空间里是另一把钥：v2 的 kid 与手机的不同。
    let desk = DeskKeys::derive(&secret).unwrap();
    assert_ne!(desk.kid(), phone.kid);
    let mut too_many = envelope::seal(&desk, "atm2/x", b"{}", Kind::Mutable)
        .unwrap()
        .head
        .data;
    too_many["n"] = json!(MAX_PARTS_V2 + 1);
    assert!(envelope::parse_head(&too_many).is_err());
}

#[test]
fn document_keys_have_the_documented_maximum_lengths() {
    let p = Scope::project(&"f".repeat(20)).unwrap();
    let stream = StreamId {
        site: MAX_SITE,
        inc: Inc(u64::MAX),
    };
    let a = "a".repeat(32);
    let table = [
        (keys::roster_key(SPACE).unwrap(), 36),
        (keys::device_key(SPACE, "pc-0123456789ab").unwrap(), 49),
        (keys::code_key(SPACE, &"c".repeat(20)).unwrap(), 55),
        (keys::revoked_key(SPACE).unwrap(), 37),
        (keys::moved_key(SPACE, MAX_SITE).unwrap(), 40),
        (keys::project_manifest_key(SPACE, &p).unwrap(), 54),
        (keys::checkpoint_key(SPACE, &p).unwrap(), 55),
        (keys::claim_key(SPACE, &p, &"e".repeat(20)).unwrap(), 75),
        (keys::batch_key(SPACE, &p, stream, MAX_Q).unwrap(), 93),
        (keys::segment_key(SPACE, &p, stream, 1, MAX_Q).unwrap(), 110),
        (keys::partition_key(SPACE, &p, &a).unwrap(), 87),
        (
            keys::record_block_key(SPACE, &p, stream, MAX_Q, 9_999).unwrap(),
            98,
        ),
        (keys::publisher_block_key(SPACE, &p, &a).unwrap(), 87),
    ];
    for (key, max) in &table {
        assert_eq!(key.len(), *max, "{key}");
        assert!(is_doc_key(key));
    }
    let longest = &table[9].0;
    let shard = keys::shard_key(longest, &"d".repeat(16), MAX_PARTS_V2 - 1).unwrap();
    assert_eq!(shard.len(), 130);
    assert!(keys::shard_key(longest, &"d".repeat(16), MAX_PARTS_V2).is_err());
    assert!(keys::shard_key(longest, &"d".repeat(16), 0).is_err());
    // 知识库没有 m、k。
    assert!(keys::project_manifest_key(SPACE, &Scope::Kb).is_err());
    assert!(keys::claim_key(SPACE, &Scope::Kb, &"e".repeat(20)).is_err());
    assert_eq!(
        keys::checkpoint_key(SPACE, &Scope::Kb).unwrap(),
        format!("atm2/{SPACE}/kb/cm")
    );
    assert!(keys::segment_key(SPACE, &p, stream, 5, 4).is_err());
    assert!(keys::batch_key(SPACE, &p, stream, 0).is_err());
    assert!(keys::device_key(SPACE, "m-0123456789ab").is_err());
}

const CODE_REV: &str = "019b6f0a1c2d-0123456789ab";

#[test]
fn keys_classify_back_to_what_built_them() {
    let p = Scope::project(&"0a".repeat(10)).unwrap();
    let stream = StreamId {
        site: 12,
        inc: Inc(0x9f3c_2a7b_10e4_d5c6),
    };
    let a = "0f".repeat(16);
    let cases = [
        (keys::roster_key(SPACE).unwrap(), DeskKeyKind::Roster),
        (keys::revoked_key(SPACE).unwrap(), DeskKeyKind::Revoked),
        (keys::moved_key(SPACE, 0).unwrap(), DeskKeyKind::Moved(0)),
        (
            keys::moved_key(SPACE, 120).unwrap(),
            DeskKeyKind::Moved(120),
        ),
        (
            keys::device_key(SPACE, "pc-0123456789ab").unwrap(),
            DeskKeyKind::Device("pc-0123456789ab".into()),
        ),
        (
            keys::project_manifest_key(SPACE, &p).unwrap(),
            DeskKeyKind::ProjectManifest(p.clone()),
        ),
        (
            keys::checkpoint_key(SPACE, &Scope::Kb).unwrap(),
            DeskKeyKind::Checkpoint(Scope::Kb),
        ),
        (
            keys::claim_key(SPACE, &p, &"e".repeat(20)).unwrap(),
            DeskKeyKind::Claim(p.clone(), "e".repeat(20)),
        ),
        (
            keys::batch_key(SPACE, &p, stream, 46).unwrap(),
            DeskKeyKind::Batch(p.clone(), stream, 46),
        ),
        (
            keys::segment_key(SPACE, &Scope::Kb, stream, 3, 9).unwrap(),
            DeskKeyKind::Segment(Scope::Kb, stream, 3, 9),
        ),
        (
            keys::partition_key(SPACE, &p, &a).unwrap(),
            DeskKeyKind::Partition(p.clone(), a.clone()),
        ),
        (
            keys::record_block_key(SPACE, &p, stream, 12, 0).unwrap(),
            DeskKeyKind::RecordBlock(p.clone(), stream, 12, 0),
        ),
        (
            keys::publisher_block_key(SPACE, &Scope::Kb, &a).unwrap(),
            DeskKeyKind::PublisherBlock(Scope::Kb, a.clone()),
        ),
        // 密钥库条目的一个版本（ATM-D-797）。
        (
            keys::vault_item_key(SPACE, &"0b".repeat(10), "0000018f2c3a0001-0012").unwrap(),
            DeskKeyKind::VaultItem("0b".repeat(10), "0000018f2c3a0001-0012".into()),
        ),
        // 随任务带过去的代码的一段（ADR-021 第 4 节）。
        (
            keys::code_part_key(SPACE, (1, 0), &"e".repeat(20), CODE_REV, 10).unwrap(),
            DeskKeyKind::CodePart {
                from: 1,
                to: 0,
                task: "e".repeat(20),
                rev: CODE_REV.into(),
                i: 10,
            },
        ),
    ];
    for (key, kind) in cases {
        let c = keys::classify(SPACE, &key).unwrap_or_else(|| panic!("{key}"));
        assert_eq!(c.kind, kind, "{key}");
        assert_eq!(c.logical_key, key);
        assert_eq!(c.shard, None);
        let shard = keys::shard_key(&key, "0123456789abcdef", 7).unwrap();
        let c = keys::classify(SPACE, &shard).unwrap_or_else(|| panic!("{shard}"));
        assert_eq!(c.kind, kind, "{shard}");
        assert_eq!(c.logical_key, key);
        assert_eq!(c.shard, Some(("0123456789abcdef".to_owned(), 7)));
    }
    for bad in [
        format!("atm1/{SPACE}/roster"),
        format!("atm2/{SPACE}/roster/x"),
        format!("atm2/{SPACE}/moved/007"),
        format!("atm2/{SPACE}/moved/10000"),
        format!("atm2/{SPACE}/kb/m"),
        format!("atm2/{SPACE}/kb/k/{}", "e".repeat(20)),
        format!(
            "atm2/{SPACE}/p/{}/b/0001.9f3c2a7b10e4d5c6/46",
            "0a".repeat(10)
        ),
        format!(
            "atm2/{SPACE}/p/{}/o/0001.9f3c2a7b10e4d5c6/0000000000000012-01",
            "0a".repeat(10)
        ),
        format!("atm2/{SPACE}/v/{}/0000018f2c3a0001-12", "0b".repeat(10)),
        format!("atm2/{SPACE}/v/{}/0000018F2C3A0001-0012", "0b".repeat(10)),
        format!("atm2/{SPACE}/v/{}/0000018f2c3a0001-0012", "0b".repeat(9)),
        format!("atm2/{SPACE}/v/{}", "0b".repeat(10)),
        format!("atm2/{SPACE}/h/1-0/{}/{CODE_REV}/01", "e".repeat(20)),
        format!("atm2/{SPACE}/h/1-0/{}/{CODE_REV}/", "e".repeat(20)),
        format!("atm2/{SPACE}/h/1/{}/{CODE_REV}/0", "e".repeat(20)),
        format!("atm2/{SPACE}/h/01-0/{}/{CODE_REV}/0", "e".repeat(20)),
        format!("atm2/{SPACE}/h/1-0/{}/{CODE_REV}/0", "e".repeat(19)),
        format!(
            "atm2/{SPACE}/h/1-0/{}/9b6f0a1c2d-0123456789ab/0",
            "e".repeat(20)
        ),
        format!("atm2/{SPACE}/roster.0123456789abcdef.48"),
        format!("atm2/{SPACE}/roster.0123456789abcdef.0"),
        "atm2/fedcba9876543210fedcba98/roster".to_owned(),
    ] {
        assert_eq!(keys::classify(SPACE, &bad), None, "{bad}");
    }
}

#[test]
fn new_error_codes_and_versions() {
    let codes = [
        (SyncErrorCode::PairingCodeExpired, "PAIRING_CODE_EXPIRED"),
        (
            SyncErrorCode::PairingCodeWrongPurpose,
            "PAIRING_CODE_WRONG_PURPOSE",
        ),
        (SyncErrorCode::RosterFull, "ROSTER_FULL"),
        (SyncErrorCode::StreamConflict, "STREAM_CONFLICT"),
        (
            SyncErrorCode::CheckpointManifestFull,
            "CHECKPOINT_MANIFEST_FULL",
        ),
        (
            SyncErrorCode::RekeyBoundaryTooLarge,
            "REKEY_BOUNDARY_TOO_LARGE",
        ),
        (
            SyncErrorCode::CheckpointPartitionFull,
            "CHECKPOINT_PARTITION_FULL",
        ),
    ];
    for (code, name) in codes {
        assert_eq!(code.as_str(), name);
        assert!(!atm_sync_protocol::SyncError::new(code).message().is_empty());
    }
    assert_eq!(
        version(&json!({ "v": 1, "k": "roster" })).unwrap(),
        Version::Known
    );
    assert_eq!(
        version(&json!({ "v": 2, "k": "roster" })).unwrap(),
        Version::Unknown(2)
    );
    assert!(version(&json!({ "k": "roster" })).is_err());
    assert!(version(&json!([1])).is_err());
}

/// 密钥库对象的确定封装（ATM-D-797）：同一个逻辑键、同样的明文得到同样的对象（重传时分片键不变）；换键或换明文
/// IV 就不同；照常解得开。
#[test]
fn deterministic_sealing_repeats_only_for_the_same_key_and_plaintext() {
    let k = keys();
    let key = keys::vault_item_key(SPACE, &"0b".repeat(10), "0000018f2c3a0001-0012").unwrap();
    let other = keys::vault_item_key(SPACE, &"0b".repeat(10), "0000018f2c3a0002-0012").unwrap();
    // 压不小的字节（封装前会 deflate）：xorshift。
    let mut x: u64 = 0x2545_f491_4f6c_dd1d;
    let plain: Vec<u8> = (0..400_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    let a = envelope::seal_deterministic(&k, &key, &plain, Kind::Immutable).unwrap();
    let b = envelope::seal_deterministic(&k, &key, &plain, Kind::Immutable).unwrap();
    assert!(a.shards.len() > 1);
    assert_eq!(a.head.data, b.head.data);
    assert_eq!(
        a.shards.iter().map(|s| &s.key).collect::<Vec<_>>(),
        b.shards.iter().map(|s| &s.key).collect::<Vec<_>>()
    );
    let c = envelope::seal_deterministic(&k, &other, &plain, Kind::Immutable).unwrap();
    assert_ne!(a.head.data["iv"], c.head.data["iv"]);
    let mut changed = plain.clone();
    changed[0] ^= 1;
    let d = envelope::seal_deterministic(&k, &key, &changed, Kind::Immutable).unwrap();
    assert_ne!(a.head.data["iv"], d.head.data["iv"]);
    let head = envelope::parse_head(&a.head.data).unwrap();
    let opened = envelope::open(&k, &key, &head, Kind::Immutable, envelope::reader(&a)).unwrap();
    assert_eq!(opened, plain);
}

/// 外层 IV 绑定真正送进 AEAD 的字节与压缩标志（评审 R1-3）：压缩阈值两侧（不压缩、压缩）都确定；明文差一个字节
/// IV 就不同；解得开。
#[test]
fn the_deterministic_iv_follows_the_bytes_given_to_the_aead() {
    let k = keys();
    let key = keys::vault_item_key(SPACE, &"0b".repeat(10), "0000018f2c3a0001-0012").unwrap();
    for (len, compressed) in [(16usize, false), (200_000, true)] {
        let plain = vec![b'a'; len];
        let one = envelope::seal_deterministic(&k, &key, &plain, Kind::Immutable).unwrap();
        let again = envelope::seal_deterministic(&k, &key, &plain, Kind::Immutable).unwrap();
        assert_eq!(one.head.data, again.head.data, "{len}");
        assert_eq!(one.head.data["z"], u8::from(compressed), "{len}");
        let mut changed = plain.clone();
        changed[len / 2] = b'b';
        let other = envelope::seal_deterministic(&k, &key, &changed, Kind::Immutable).unwrap();
        assert_ne!(one.head.data["iv"], other.head.data["iv"], "{len}");
        let head = envelope::parse_head(&one.head.data).unwrap();
        let opened =
            envelope::open(&k, &key, &head, Kind::Immutable, envelope::reader(&one)).unwrap();
        assert_eq!(opened, plain);
    }
}

/// 外层确定 IV 的协议向量（评审 R2-7；`docs/secrets-vault.md` §12）：固定的空间密钥、逻辑键与明文 → 固定的 IV 与
/// 密文摘要。另按文档写的字节编码独立算一遍：`names = HKDF-SHA256(空间密钥, salt "atm-desk/v1", info "names")`，
/// `IV = HMAC-SHA256(names, "iv/1|<逻辑键长度>:<逻辑键>|1:<0或1>|64:<sha256(送进 AEAD 的字节) 小写 hex>")` 的前
/// 12 字节。明文不超过 1024 字节，不压缩，送进 AEAD 的就是明文本身（标志 0）。
#[test]
fn the_deterministic_iv_matches_the_documented_encoding_and_the_vector() {
    use hmac::{Hmac, Mac};
    let secret = [9u8; 32];
    let k = keys();
    let hk = hkdf::Hkdf::<Sha256>::new(Some(b"atm-desk/v1"), &secret);
    let mut names = [0u8; 32];
    hk.expand(b"names", &mut names).unwrap();
    let hmac = |message: &str| {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&names).unwrap();
        mac.update(message.as_bytes());
        mac.finalize().into_bytes().to_vec()
    };
    assert_eq!(
        atm_sync_protocol::encoding::to_hex(&hmac("kid"))[..8],
        *k.kid(),
        "names key derived as documented"
    );
    let key = keys::vault_item_key(SPACE, &"0b".repeat(10), "0000018f2c3a0001-0012").unwrap();
    let plain = br#"{"v":1,"id":"01JZVAULTX0000000000000001","del":true}"#;
    let sealed = envelope::seal_deterministic(&k, &key, plain, Kind::Immutable).unwrap();
    let digest = atm_sync_protocol::encoding::to_hex(&Sha256::digest(plain));
    let label = format!("iv/1|{}:{key}|1:0|64:{digest}", key.len());
    let iv = to_base64url(&hmac(&label)[..12]);
    assert_eq!(sealed.head.data["z"], 0);
    assert_eq!(sealed.head.data["iv"], iv.as_str());
    // 固定向量：派生格式一变，这里就红。
    assert_eq!(sealed.head.data["iv"], "aMASfcE3TCa8UNFD");
    assert_eq!(sealed.head.data["d"], "9bfe549aa36f3f19");
}
