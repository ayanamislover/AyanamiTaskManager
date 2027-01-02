//! 密钥库经电脑同步通道上云（用户决定 ATM-D-797 的最小实现；`docs/secrets-vault.md` §12）：同一个进程里两台电脑——
//! 两个隔离的库、两份密钥库（假的 DPAPI，keyring 在各自的测试目录里）、各自一个管理入口——加一个内存中继。
//!
//! - A 存一个密钥、开启同步；B 加入后取回并解密，值与备注一致，标「来自 A」；
//! - B 改值，A 拿到新值；B 删除，A 也删除；旧版本在云端被回收；
//! - 本机还没传上去的改动遇到对方较新的版本：取较新，本机那一版留在历史 RECONCILE（LK 密文，解得开）；
//! - 两台各有同名条目：各自保留、先不落库；一边改名之后对方的那一条进来；
//! - 读不懂的对象跳过，这一轮照常；
//! - 同步记账、云端对象、请求、两台电脑的整个数据目录（库、WAL、keyring、同步密钥文件）、状态与错误里都扫不到
//!   明文特征串（原文、base64、base64url、hex 四种写法）；
//! - 密钥库没接上，或同步没开时：一个密钥库的请求都不发，本机写入与现在完全一样（`LOCAL`、没有同步行）。

mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use atm_service::vault::Vault;
use atm_service::vault::items::{ItemPatch, NewItem};
use atm_service::write::Service;
use atm_sync::desk_admin::{DeskAdmin, DeskAdminOptions};
use atm_sync::secrets::{Dpapi, DpapiSecretStore};
use atm_sync_protocol::encoding::to_base64url;
use atm_vault::keyfile::{KeyringFile, Sealer};
use atm_vault::local::{Kind, Sealed, open_item};
use atm_vault::secret::{SecretBytes, SecretText};
use serde_json::{Value, json};
use support::world::{RELAY_URL, World, user, world, world_with};
use support::{MemoryRelay, TOKEN};

/// 明文特征串：用例写进值与备注，最后在所有地方扫它。
const MARK: &str = "vault-plain-mark-5d1c7e";

/// 测试用的「DPAPI」：异或一个常数。只在用例的隔离目录里用，不碰真实的 keyring。
struct Fake;

impl Sealer for Fake {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        let mut out = b"FAKE".to_vec();
        out.extend(data.iter().map(|b| b ^ 0x5a));
        Some(out)
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let body = sealed.strip_prefix(b"FAKE")?;
        Some(body.iter().map(|b| b ^ 0x5a).collect())
    }
}

fn with_vault(svc: Service, dir: &Path) -> Service {
    svc.with_vault(Vault::open(&dir.join("vault"), Box::new(Fake)))
}

fn vault_world(name: &str, projects: &[(&str, &str, bool)]) -> World {
    world_with(name, projects, with_vault)
}

/// 轮询间隔给长：用例自己点「立即同步」，结果确定。
fn manual(w: &World, relay: &MemoryRelay, name: &str) -> DeskAdmin {
    DeskAdmin::new(DeskAdminOptions {
        service: w.service.clone(),
        secrets: DpapiSecretStore::open(&w.dir.join("sync"), Some(Dpapi)),
        transport: Arc::new(relay.clone()),
        app_version: "3.0.0-test".into(),
        device_name: Some(name.into()),
        poll: Some(Duration::from_secs(600)),
        listen: None,
    })
}

fn create(w: &World, name: &str, value: &str, note: &str) -> String {
    w.service
        .vault_create_item(
            &user(),
            NewItem {
                name: name.into(),
                kind: Kind::Env,
                value: SecretBytes::new(value.as_bytes().to_vec()),
                note: SecretText::copy_from(note),
                sync: false,
                group: String::new(),
            },
        )
        .unwrap()
        .id
}

fn items(w: &World) -> Vec<Value> {
    w.service.vault_list_items(&user()).unwrap()
}

fn item(w: &World, name: &str) -> Option<Value> {
    items(w).into_iter().find(|i| i["name"] == name)
}

fn set_value(w: &World, name: &str, value: &str) {
    let it = item(w, name).unwrap();
    w.service
        .vault_update_item(
            &user(),
            it["id"].as_str().unwrap(),
            ItemPatch {
                version: it["version"].as_i64().unwrap(),
                value: Some(SecretBytes::new(value.as_bytes().to_vec())),
                ..ItemPatch::default()
            },
        )
        .unwrap();
}

fn rename(w: &World, name: &str, to: &str) {
    let it = item(w, name).unwrap();
    w.service
        .vault_update_item(
            &user(),
            it["id"].as_str().unwrap(),
            ItemPatch {
                version: it["version"].as_i64().unwrap(),
                name: Some(to.into()),
                ..ItemPatch::default()
            },
        )
        .unwrap();
}

fn delete(w: &World, name: &str) {
    let it = item(w, name).unwrap();
    w.service
        .vault_delete_item(
            &user(),
            it["id"].as_str().unwrap(),
            it["version"].as_i64().unwrap(),
        )
        .unwrap();
}

fn scalar(w: &World, sql: &str) -> i64 {
    let sql = sql.to_owned();
    w.service
        .store()
        .read(move |tx| tx.query_row(&sql, [], |r| r.get::<_, i64>(0)))
        .unwrap()
}

/// 不经服务、用这台电脑的 keyring 独立解开一行 LK 密文：`(值, 备注)`。
fn open_row(w: &World, table: &str, id_col: &str, id: &str) -> (String, String) {
    let (value, note) = open_raw(w, table, id_col, id);
    (String::from_utf8(value).unwrap(), note)
}

/// 用本机 keyring 解开一行（值是原始字节）。
fn open_raw(w: &World, table: &str, id_col: &str, id: &str) -> (Vec<u8>, String) {
    let keyring = KeyringFile::new(&w.dir.join("vault"), Box::new(Fake))
        .load()
        .unwrap()
        .unwrap();
    let sql = format!("SELECT {id_col}, kind, lk_ver, nonce, cipher FROM {table} WHERE id = ?1");
    let id = id.to_owned();
    let (item_id, kind, lk_ver, nonce, cipher): (String, String, u32, Vec<u8>, Vec<u8>) = w
        .service
        .store()
        .read(move |tx| {
            tx.query_row(&sql, [&id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
        })
        .unwrap();
    let plain = open_item(
        keyring.lk(lk_ver).unwrap(),
        &item_id,
        lk_ver,
        Kind::parse(&kind).unwrap(),
        &Sealed { nonce, cipher },
    )
    .unwrap();
    (
        plain.value.expose_secret().to_vec(),
        plain.note.expose_secret().to_owned(),
    )
}

fn value_of(w: &World, name: &str) -> (String, String) {
    let id = item(w, name).unwrap()["id"].as_str().unwrap().to_owned();
    open_row(w, "vault_items", "id", &id)
}

fn sync(admin: &DeskAdmin) {
    admin.sync_now(&user()).unwrap();
}

/// 一个测试串可能被写成的样子：原文、base64（标准与 url）、hex。
fn forms(text: &str) -> Vec<Vec<u8>> {
    use std::fmt::Write;
    let bytes = text.as_bytes();
    let std64 = to_base64url(bytes).replace('-', "+").replace('_', "/");
    let hex = bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    [text.to_owned(), to_base64url(bytes), std64, hex]
        .into_iter()
        .map(String::into_bytes)
        .collect()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// 目录下（递归）含有特征串任何一种写法的文件。
fn files_with(dir: &Path, text: &str, out: &mut Vec<String>) {
    let forms = forms(text);
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files_with(&p, text, out);
        } else if let Ok(bytes) = std::fs::read(&p)
            && forms.iter().any(|f| contains(&bytes, f))
        {
            out.push(p.display().to_string());
        }
    }
}

/// 云端对象与发给中继的每个请求体里，含有特征串的。
fn relay_hits(relay: &MemoryRelay, text: &str) -> Vec<String> {
    let forms = forms(text);
    let s = relay.state();
    let mut out: Vec<String> = s
        .docs
        .values()
        .filter(|d| {
            let raw = d.data.to_string().into_bytes();
            forms.iter().any(|f| contains(&raw, f))
        })
        .map(|d| d.key.clone())
        .collect();
    for r in &s.requests {
        if let Some(body) = &r.body {
            let raw = body.to_string().into_bytes();
            if forms.iter().any(|f| contains(&raw, f)) {
                out.push(format!("{} {}", r.method, r.url));
            }
        }
    }
    out
}

/// 用配对码里的空间密钥解开云端每个密钥库对象的外层信封，返回里面的明文 JSON（第二层仍是 VK 密文）。
fn inner_docs(relay: &MemoryRelay, code: &str) -> Vec<Value> {
    use atm_sync_protocol::desk::envelope;
    use atm_sync_protocol::desk::keys::{DeskKeyKind, classify};
    let pairing = atm_sync_protocol::desk::pairing::decode(code, 0).unwrap();
    let keys = atm_sync_protocol::desk::DeskKeys::derive(&pairing.space_secret).unwrap();
    let docs = relay.state().docs.clone();
    let mut out = Vec::new();
    for (key, doc) in &docs {
        let Some(c) = classify(&pairing.space_id, key) else {
            continue;
        };
        if !matches!(c.kind, DeskKeyKind::VaultItem(..)) || c.shard.is_some() {
            continue;
        }
        let head = envelope::parse_head(&doc.data).unwrap();
        let plain = envelope::open_at(&keys, &pairing.space_id, key, &head, |k| {
            Ok(docs.get(k).map(|d| d.data.clone()))
        })
        .unwrap();
        out.push(serde_json::from_slice(&plain).unwrap());
    }
    out
}

/// 外层解开以后，里面的值仍然是密文：`c` 存在，整个对象里扫不到特征串。
fn assert_inner_layer(relay: &MemoryRelay, code: &str) {
    let inner = inner_docs(relay, code);
    assert!(!inner.is_empty());
    let forms = forms(MARK);
    for doc in &inner {
        let raw = doc.to_string().into_bytes();
        assert!(!forms.iter().any(|f| contains(&raw, f)), "{doc}");
        if doc["del"] == false {
            let cipher =
                atm_sync_protocol::encoding::from_base64url(doc["c"].as_str().unwrap()).unwrap();
            assert!(!forms.iter().any(|f| contains(&cipher, f)), "{doc}");
            assert_eq!(doc["kind"], "env");
        }
    }
}

fn vault_keys(relay: &MemoryRelay) -> Vec<String> {
    relay
        .keys()
        .into_iter()
        .filter(|k| k.contains("/v/"))
        .collect()
}

/// 一张表里每一行每一列（文本或字节）含有特征串任何一种写法的行数。
fn rows_with(w: &World, table: &str, text: &str) -> usize {
    let forms = forms(text);
    let sql = format!("SELECT * FROM {table}");
    w.service
        .store()
        .read(move |tx| {
            let mut st = tx.prepare(&sql)?;
            let n = st.column_count();
            let mut rows = st.query([])?;
            let mut hits = 0;
            while let Some(r) = rows.next()? {
                let hit = (0..n).any(|i| {
                    let bytes = match r.get_ref(i) {
                        Ok(rusqlite::types::ValueRef::Text(t)) => t.to_vec(),
                        Ok(rusqlite::types::ValueRef::Blob(b)) => b.to_vec(),
                        _ => Vec::new(),
                    };
                    forms.iter().any(|f| contains(&bytes, f))
                });
                hits += usize::from(hit);
            }
            Ok::<_, rusqlite::Error>(hits)
        })
        .unwrap()
}

fn assert_no_plaintext(relay: &MemoryRelay, worlds: &[&World], also: &[&Value]) {
    assert_eq!(relay_hits(relay, MARK), Vec::<String>::new(), "relay");
    for w in worlds {
        // 整个数据目录：库、WAL、keyring、同步密钥文件。
        let mut hits = Vec::new();
        files_with(&w.dir, MARK, &mut hits);
        assert_eq!(hits, Vec::<String>::new(), "{}", w.dir.display());
        // 同步记账、收件、事件与密钥库自己的同步行，逐行逐列。
        for table in [
            "sync_outbox",
            "sync_inbox",
            "sync_heads",
            "sync_conflicts",
            "events",
            "vault_sync",
        ] {
            assert_eq!(rows_with(w, table, MARK), 0, "{table}");
        }
        // 阳性对照：扫描本身认得出特征串（库里确实有一行带它的普通文本）。
        assert!(rows_with(w, "app_meta", "ROOT") > 0);
    }
    for v in also {
        assert!(!v.to_string().contains(MARK), "{v}");
    }
}

/// 主路径：A 存 → B 取回解密 → B 改 → A 拿到新值 → B 删 → A 也删；全程扫不到明文。
#[test]
fn a_secret_travels_between_two_computers_and_never_in_the_clear() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-a", &[("PA", "PA", true)]);
    let b = vault_world("desk-vault-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));

    // 同步没开：条目只在本机，没有同步行，状态里没有 VAULT_SYNC_ON。
    create(
        &a,
        "API_TOKEN",
        &format!("{MARK}-v1"),
        &format!("备注 {MARK}"),
    );
    assert_eq!(item(&a, "API_TOKEN").unwrap()["state"], "LOCAL");
    assert_eq!(scalar(&a, "SELECT count(*) FROM vault_sync"), 0);
    let off = a.service.vault_status(&user()).unwrap();
    assert!(
        !off["states"].to_string().contains("VAULT_SYNC_ON"),
        "{off}"
    );

    // A 开启：开启之前就有的条目在第一轮补齐、传上去。
    let on = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    assert_eq!(on["round"]["ok"], true, "{on}");
    let code = on["pairingCode"].as_str().unwrap().to_owned();
    assert_eq!(item(&a, "API_TOKEN").unwrap()["state"], "SYNCED");
    assert_eq!(item(&a, "API_TOKEN").unwrap()["syncedFrom"], Value::Null);
    assert_eq!(vault_keys(&relay).len(), 1, "{:?}", relay.keys());
    assert_eq!(
        scalar(&a, "SELECT count(*) FROM vault_sync WHERE pending = 1"),
        0
    );
    let status = a.service.vault_status(&user()).unwrap();
    assert!(
        status["states"].to_string().contains("VAULT_SYNC_ON"),
        "{status}"
    );
    assert_eq!(
        da.status(&user()).unwrap()["vault"],
        json!({ "items": 1, "pending": 0 })
    );

    assert_inner_layer(&relay, &code);

    // B 加入：取回、解密，值与备注一致，标来自台式机。
    let joined = db.join(&user(), &code, None).unwrap();
    assert_eq!(joined["round"]["ok"], true, "{joined}");
    let got = item(&b, "API_TOKEN").expect("B has the item");
    assert_eq!(got["state"], "SYNCED");
    assert_eq!(got["syncedFrom"], "台式机");
    assert_eq!(
        got["id"],
        item(&a, "API_TOKEN").unwrap()["id"],
        "same item ID"
    );
    assert_eq!(
        value_of(&b, "API_TOKEN"),
        (format!("{MARK}-v1"), format!("备注 {MARK}"))
    );

    // B 改值，A 拿到新值；A 的旧值进历史（OVERWRITTEN，LK 密文，解得开）。
    set_value(&b, "API_TOKEN", &format!("{MARK}-v2"));
    sync(&db);
    sync(&da);
    assert_eq!(value_of(&a, "API_TOKEN").0, format!("{MARK}-v2"));
    assert_eq!(item(&a, "API_TOKEN").unwrap()["syncedFrom"], "笔记本");
    let hid: String = a
        .service
        .store()
        .read(|tx| {
            tx.query_row(
                "SELECT id FROM vault_item_history WHERE reason = 'OVERWRITTEN'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(
        open_row(&a, "vault_item_history", "item_id", &hid).0,
        format!("{MARK}-v1")
    );
    assert_inner_layer(&relay, &code);
    // 云端只留最新的一版（旧版本在本机已有最新版之后被回收）。
    sync(&db);
    assert_eq!(vault_keys(&relay).len(), 1, "{:?}", vault_keys(&relay));

    // B 删除，A 也删除；A 的值进历史 DELETED。
    delete(&b, "API_TOKEN");
    sync(&db);
    sync(&da);
    assert!(item(&a, "API_TOKEN").is_none());
    assert_eq!(
        scalar(
            &a,
            "SELECT count(*) FROM vault_item_history WHERE reason = 'DELETED'"
        ),
        1
    );
    assert_eq!(
        scalar(&a, "SELECT count(*) FROM vault_sync WHERE deleted = 1"),
        1
    );
    sync(&da);
    assert_eq!(vault_keys(&relay).len(), 1, "only the tombstone stays");

    // 错误里也没有值：同名新建被拒。
    create(&a, "OTHER", &format!("{MARK}-other"), "");
    let e = a
        .service
        .vault_create_item(
            &user(),
            NewItem {
                name: "OTHER".into(),
                kind: Kind::Env,
                value: SecretBytes::new(format!("{MARK}-dup").into_bytes()),
                note: SecretText::copy_from(MARK),
                sync: false,
                group: String::new(),
            },
        )
        .unwrap_err();
    let error = json!({ "debug": format!("{e:?}"), "message": e.message, "details": e.details });
    let round = json!(format!("{:?}", da.sync_now(&user()).unwrap()));
    let states = [
        da.status(&user()).unwrap(),
        db.status(&user()).unwrap(),
        a.service.vault_status(&user()).unwrap(),
        json!(items(&a)),
        json!(items(&b)),
        error,
        round,
    ];
    sync(&db);
    assert_eq!(value_of(&b, "OTHER").0, format!("{MARK}-other"));
    assert_no_plaintext(&relay, &[&a, &b], &states.iter().collect::<Vec<_>>());
}

/// 本机还没传上去的改动遇到对方较新的版本：取较新，本机那一版留在历史 RECONCILE（冲突记录，LK 密文）。
#[test]
fn an_unsent_change_loses_to_a_newer_one_and_stays_as_a_conflict_record() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-conflict-a", &[]);
    let b = vault_world("desk-vault-conflict-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    create(&a, "K", "base", "");
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();
    assert_eq!(value_of(&b, "K").0, "base");

    // A 改了还没同步；之后 B 也改了并同步。
    set_value(&a, "K", "a-side");
    std::thread::sleep(Duration::from_millis(5));
    set_value(&b, "K", "b-side");
    sync(&db);
    sync(&da);
    assert_eq!(value_of(&a, "K").0, "b-side");
    let hid: String = a
        .service
        .store()
        .read(|tx| {
            tx.query_row(
                "SELECT id FROM vault_item_history WHERE reason = 'RECONCILE'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(
        open_row(&a, "vault_item_history", "item_id", &hid).0,
        "a-side"
    );
    assert_eq!(
        scalar(&a, "SELECT count(*) FROM vault_sync WHERE pending = 1"),
        0
    );
    sync(&db);
    assert_eq!(value_of(&b, "K").0, "b-side", "the loser is never uploaded");
}

/// 两台各有一条同名、不同 ID 的条目（B 加入前就有）：各自保留、对方那条先不落库；一边改名后对方的进来。
/// 读不懂的对象跳过，这一轮照常。
#[test]
fn same_names_wait_until_one_side_renames_and_unreadable_objects_are_skipped() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-names-a", &[]);
    let b = vault_world("desk-vault-names-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    create(&a, "TOKEN", "from-a", "");
    create(&b, "TOKEN", "from-b", "");
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    let joined = db.join(&user(), &code, None).unwrap();
    assert_eq!(joined["round"]["ok"], true, "{joined}");
    sync(&da);
    assert_eq!(items(&a).len(), 1);
    assert_eq!(items(&b).len(), 1);
    assert_eq!(value_of(&a, "TOKEN").0, "from-a");
    assert_eq!(value_of(&b, "TOKEN").0, "from-b");
    assert_eq!(vault_keys(&relay).len(), 2);

    // 一个读不懂的对象：键合格，内容不是信封。
    let space = da.status(&user()).unwrap()["spaceId"]
        .as_str()
        .unwrap()
        .to_owned();
    relay.put_raw(
        &format!("atm2/{space}/v/0123456789abcdef0123/0000000000010000-0007"),
        json!({ "not": "an envelope" }),
    );
    let before = relay.request_count();
    sync(&da);
    let first = relay.request_count() - before;
    // 先放着的版本不在每一轮重新下载。
    let before = relay.request_count();
    sync(&da);
    assert!(
        relay.request_count() - before <= first,
        "held versions are not refetched"
    );

    // B 改名之后，A 的那一条进到 B；B 改名后的那一条进到 A。
    rename(&b, "TOKEN", "TOKEN_B");
    sync(&db);
    sync(&da);
    sync(&db);
    let mut names_a: Vec<String> = items(&a)
        .iter()
        .map(|i| i["name"].as_str().unwrap().to_owned())
        .collect();
    let mut names_b: Vec<String> = items(&b)
        .iter()
        .map(|i| i["name"].as_str().unwrap().to_owned())
        .collect();
    names_a.sort();
    names_b.sort();
    assert_eq!(names_a, ["TOKEN", "TOKEN_B"]);
    assert_eq!(names_b, ["TOKEN", "TOKEN_B"]);
    assert_eq!(value_of(&b, "TOKEN").0, "from-a");
    assert_eq!(value_of(&a, "TOKEN_B").0, "from-b");
}

/// 早就连上、那时还没有密钥库的一台（4.1.0 的 Mac）换成带密钥库的新版：不用重新加入，第一轮就把对方早先存的补齐；
/// 它自己存的，对方也拿得到。
#[test]
fn a_computer_that_gains_a_vault_later_catches_up_without_joining_again() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-later-a", &[("PA", "PA", true)]);
    let b = world("desk-vault-later-b", &[]);
    create(&a, "TOKEN", "from-a", "早先存的");
    create(&a, "GONE", "x", "");
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "Mac mini"));
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();
    delete(&a, "GONE");
    sync(&da);
    sync(&db);
    assert_eq!(db.status(&user()).unwrap()["vault"], Value::Null);

    drop(db);
    let b = b.upgraded(with_vault);
    let db = manual(&b, &relay, "Mac mini");
    sync(&db);
    assert_eq!(
        value_of(&b, "TOKEN"),
        ("from-a".to_owned(), "早先存的".to_owned())
    );
    assert_eq!(items(&b).len(), 1, "删掉的不会回来");

    create(&b, "MAC_TOKEN", "from-mac", "");
    sync(&db);
    sync(&da);
    assert_eq!(value_of(&a, "MAC_TOKEN").0, "from-mac");
}

/// 密钥库没接上，或同步没开：一个密钥库的请求都不发；本机写入与现在一样（LOCAL、没有同步行）。
#[test]
fn without_a_vault_or_without_sync_nothing_changes() {
    // 两台都没有密钥库：开启、加入、同步都不碰 `<D>/v/`。
    let relay = MemoryRelay::new(false);
    let a = world("desk-vault-none-a", &[("PA", "PA", true)]);
    let b = world("desk-vault-none-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();
    sync(&da);
    let touched: Vec<String> = relay
        .state()
        .requests
        .iter()
        .filter(|r| r.url.contains("%2Fv%2F") || r.url.contains("/v/"))
        .map(|r| format!("{} {}", r.method, r.url))
        .collect();
    assert_eq!(touched, Vec::<String>::new());
    assert_eq!(da.status(&user()).unwrap()["vault"], Value::Null);

    // 有密钥库、同步没开：新建、改、删都只在本机。
    let c = vault_world("desk-vault-off", &[]);
    create(&c, "LOCAL_ONLY", "v1", "");
    set_value(&c, "LOCAL_ONLY", "v2");
    assert_eq!(item(&c, "LOCAL_ONLY").unwrap()["state"], "LOCAL");
    assert_eq!(item(&c, "LOCAL_ONLY").unwrap()["syncedFrom"], Value::Null);
    delete(&c, "LOCAL_ONLY");
    assert_eq!(scalar(&c, "SELECT count(*) FROM vault_sync"), 0);
    assert_eq!(scalar(&c, "SELECT count(*) FROM sync_space"), 0);
    assert_eq!(
        scalar(
            &c,
            "SELECT count(*) FROM vault_items WHERE mode <> 'LOCAL' OR vrev IS NOT NULL"
        ),
        0
    );
}

/// 大的文件条目（`FILE_MAX`）：一个版本三十来片。限流时这一轮停在半路、不算失败；一轮最多写
/// `UPLOAD_PUTS_PER_ROUND` 个请求，分几轮写完。封装是确定的：第 0 片没写成时重传只补第 0 片，已写的分片不重写，
/// 云端也不会多出另一套分片。
#[test]
fn a_large_item_resumes_after_a_rate_limit_without_rewriting_or_orphaning_shards() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-large-a", &[]);
    let b = vault_world("desk-vault-large-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    // 压不小的字节（信封会先 deflate）：xorshift。
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    let value: Vec<u8> = (0..atm_vault::limits::FILE_MAX)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    a.service
        .vault_create_item(
            &user(),
            NewItem {
                name: "cert.der".into(),
                kind: Kind::File,
                value: SecretBytes::new(value.clone()),
                note: SecretText::copy_from(""),
                sync: false,
                group: String::new(),
            },
        )
        .unwrap();

    // 第一片就被限流：句柄就地等过、重写同一片（R3-1），这一轮照常成功；一轮写不完，条目还在待传。
    {
        let mut s = relay.state();
        s.retry_after = Some(0);
        s.faults
            .push(("PUT", "/v/".into(), 429, "RATE_LIMITED".into()));
    }
    let on = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    assert_eq!(on["round"]["ok"], true, "{on}");
    assert_eq!(da.status(&user()).unwrap()["vault"]["pending"], 1);

    // 一轮最多写 `UPLOAD_PUTS_PER_ROUND` 个请求，几轮写完（宿主的轮询线程也在跑，按请求记录分轮：每一轮的密钥库
    // 部分从列 `<D>/v/` 开始）。
    for _ in 0..6 {
        if da.status(&user()).unwrap()["vault"]["pending"] == 0 {
            break;
        }
        sync(&da);
    }
    assert_eq!(da.status(&user()).unwrap()["vault"]["pending"], 0);
    // 每轮写出去的不同的键（被限流后重发的同一个请求不重复算）。
    let mut per_round = vec![std::collections::BTreeSet::new()];
    for r in &relay.state().requests {
        if r.method == "GET" && r.url.contains("prefix=") && r.url.contains("%2Fv%2F") {
            per_round.push(std::collections::BTreeSet::new());
        } else if r.method == "PUT"
            && let Some(k) = r.key.as_deref().filter(|k| k.contains("/v/"))
        {
            per_round.last_mut().unwrap().insert(k.to_owned());
        }
    }
    let busy: Vec<usize> = per_round
        .into_iter()
        .map(|keys| keys.len())
        .filter(|n| *n > 0)
        .collect();
    assert!(busy.len() >= 2, "written over several rounds: {busy:?}");
    assert!(
        busy.iter()
            .all(|n| *n <= atm_sync::desk_vault::UPLOAD_PUTS_PER_ROUND),
        "{busy:?}"
    );
    let keys = vault_keys(&relay);
    assert!(
        keys.len() > atm_sync::desk_vault::UPLOAD_PUTS_PER_ROUND,
        "{}",
        keys.len()
    );
    let digests: std::collections::BTreeSet<&str> =
        keys.iter().filter_map(|k| k.split('.').nth(1)).collect();
    assert_eq!(digests.len(), 1, "one set of shards: {keys:?}");

    // 第 0 片丢了（像是写完分片、提交之前断了）：下一轮只补第 0 片。
    let head = keys.iter().find(|k| !k.contains('.')).unwrap().clone();
    relay.delete_raw(&head);
    a.service
        .store()
        .write(|tx| tx.execute("UPDATE vault_sync SET pending = 1", []))
        .unwrap();
    let before = relay.request_count();
    sync(&da);
    let puts: Vec<String> = relay
        .puts_since(before)
        .into_iter()
        .filter(|k| k.contains("/v/"))
        .collect();
    assert_eq!(puts, vec![head.clone()]);
    assert_eq!(vault_keys(&relay), keys);

    let code = da.pairing_code(&user(), None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();
    let id = item(&b, "cert.der").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let keyring = KeyringFile::new(&b.dir.join("vault"), Box::new(Fake))
        .load()
        .unwrap()
        .unwrap();
    let (lk_ver, nonce, cipher): (u32, Vec<u8>, Vec<u8>) = b
        .service
        .store()
        .read(move |tx| {
            tx.query_row(
                "SELECT lk_ver, nonce, cipher FROM vault_items WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
        })
        .unwrap();
    let id = item(&b, "cert.der").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let plain = open_item(
        keyring.lk(lk_ver).unwrap(),
        &id,
        lk_ver,
        Kind::File,
        &Sealed { nonce, cipher },
    )
    .unwrap();
    assert!(
        plain.value.expose_secret() == value.as_slice(),
        "B decrypts the same bytes"
    );
}

/// 测试用的机器空间（固定 ID 与 32 个零字节的空间密钥），不是任何真实凭据。
const FIXED_SPACE: &str = "0123456789abcdef01234567";
const FIXED_SECRET: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn fixed_keys() -> atm_sync_protocol::desk::DeskKeys {
    atm_sync_protocol::desk::DeskKeys::derive(FIXED_SECRET).unwrap()
}

/// 把这台电脑直接接进固定的机器空间（site 各不相同），用固定的空间密钥建连接器。
fn fixed_member(w: &World, relay: &MemoryRelay, site: u16) -> atm_sync::desk::DeskConnector {
    let sql = format!(
        "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
           VALUES (1, '{FIXED_SPACE}', 'pc-00000000000{site}', {site}, '{:016x}', 1, '0000000000000000', 'ACTIVE', '{}');",
        0x5a5a_0000_0000_0000u64 + u64::from(site),
        support::world::T0
    );
    w.service
        .store()
        .write(move |tx| tx.execute_batch(&sql))
        .unwrap();
    atm_sync::desk::DeskConnector::new(atm_sync::desk::DeskOptions {
        service: w.service.clone(),
        client: relay.client(TOKEN, None),
        space_id: FIXED_SPACE.into(),
        keys: fixed_keys(),
        poll: Some(Duration::from_secs(600)),
        changed: None,
        name: None,
    })
}

/// 另一台电脑（site 3）传上来的一个条目版本：与 `desk_vault` 写的对象同一格式（内层 VK 密文、外层信封、确定封装），
/// 条目 ID 由用例指定。`body` 为 `None` 是墓碑。
fn publish(relay: &MemoryRelay, id: &str, vrev: &str, body: Option<(&str, &str)>) {
    use atm_sync_protocol::desk::envelope;
    use atm_vault::local::ItemPlain;
    use atm_vault::sync::{SyncSlot, seal_sync};
    let keys = fixed_keys();
    let mut doc =
        json!({ "v": 1, "id": id, "vrev": vrev, "from": "第三台", "del": body.is_none() });
    if let Some((name, value)) = body {
        let sealed = seal_sync(
            &atm_vault::secret::Key32::from_bytes(keys.vault_key()),
            SyncSlot {
                space_id: FIXED_SPACE,
                item_id: id,
                vrev,
                kind: Kind::Env,
            },
            &ItemPlain {
                value: SecretBytes::new(value.as_bytes().to_vec()),
                note: SecretText::copy_from(""),
            },
        )
        .unwrap();
        doc["name"] = json!(name);
        doc["kind"] = json!("env");
        doc["n"] = json!(to_base64url(&sealed.nonce));
        doc["c"] = json!(to_base64url(&sealed.cipher));
    }
    let key =
        atm_sync_protocol::desk::keys::vault_item_key(FIXED_SPACE, &keys.vault_item_hash(id), vrev)
            .unwrap();
    let plain = serde_json::to_vec(&doc).unwrap();
    let sealed =
        envelope::seal_deterministic(&keys, &key, &plain, envelope::Kind::Immutable).unwrap();
    for part in &sealed.shards {
        relay.put_raw(&part.key, part.data.clone());
    }
    relay.put_raw(&sealed.head.key, sealed.head.data.clone());
}

/// 分组只在本机（评审 r1 R1-1～R1-3）：移动分组不产生待传，盖不掉另一台电脑的新值，也不让删掉的条目回来；收到新值时
/// 本机的分组不变。
#[test]
fn moving_a_group_never_competes_with_the_other_computer() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-group-a", &[]);
    let b = vault_world("desk-vault-group-b", &[]);
    let (ca, cb) = (fixed_member(&a, &relay, 1), fixed_member(&b, &relay, 2));
    let (kept, gone) = (create(&a, "KEPT", "v1", ""), create(&a, "GONE", "v1", ""));
    ca.sync_now().unwrap();
    cb.sync_now().unwrap();
    // A 换值、删除之后，还没收到的 B 整理分组。
    set_value(&a, "KEPT", "v2");
    delete(&a, "GONE");
    ca.sync_now().unwrap();
    let before = item(&b, "KEPT").unwrap()["version"].clone();
    let moved = b
        .service
        .vault_group_items(&user(), vec![kept, gone], "服务器")
        .unwrap();
    assert_eq!(moved, 2);
    assert_eq!(item(&b, "KEPT").unwrap()["version"], before);
    assert_eq!(scalar(&b, "SELECT count(*) FROM vault_item_history"), 0);
    assert_eq!(
        scalar(&b, "SELECT count(*) FROM vault_sync WHERE pending = 1"),
        0
    );
    for _ in 0..2 {
        cb.sync_now().unwrap();
        ca.sync_now().unwrap();
    }
    for w in [&a, &b] {
        assert_eq!(value_of(w, "KEPT").0, "v2");
        assert!(item(w, "GONE").is_none());
    }
    assert_eq!(item(&b, "KEPT").unwrap()["group"], "服务器");
    assert_eq!(item(&a, "KEPT").unwrap()["group"], Value::Null);
}

/// 远端墓碑放出名字之后，先放着的同名新条目下一轮就落库，不需要别的写入（评审 R1-1；R2-6 改成确定的）：
///
/// 固定的空间密钥与预先选好的两个条目 ID：新条目 Y 的 V 排在旧条目 X 前面（用例先断言这个顺序）。另一台电脑删掉
/// X、建同名的 Y，两个版本都已经在云端（先断言）之后，B 才开始：第一轮先遇到 Y（名字被 X 占着，先放着），随后落
/// X 的墓碑；第二轮 Y 进来。
#[test]
fn a_held_version_lands_after_a_remote_tombstone_frees_its_name() {
    const X: &str = "01JZVAULTX0000000000000001";
    const Y: &str = "01JZVAULTY0000000000000002";
    let keys = fixed_keys();
    assert!(
        keys.vault_item_hash(Y) < keys.vault_item_hash(X),
        "the chosen IDs sort Y before X"
    );
    let relay = MemoryRelay::new(false);
    let b = vault_world("desk-vault-tomb-b", &[]);
    let cb = fixed_member(&b, &relay, 2);
    publish(&relay, X, "0000018f2c3a0001-0003", Some(("TOKEN", "old")));
    cb.sync_now().unwrap();
    assert_eq!(value_of(&b, "TOKEN").0, "old");
    assert_eq!(item(&b, "TOKEN").unwrap()["id"], X);

    publish(&relay, X, "0000018f2c3a0002-0003", None);
    publish(&relay, Y, "0000018f2c3a0003-0003", Some(("TOKEN", "new")));
    let keys_now = vault_keys(&relay);
    for (id, vrev) in [(X, "0000018f2c3a0002-0003"), (Y, "0000018f2c3a0003-0003")] {
        let head = atm_sync_protocol::desk::keys::vault_item_key(
            FIXED_SPACE,
            &keys.vault_item_hash(id),
            vrev,
        )
        .unwrap();
        assert!(keys_now.contains(&head), "{id} {vrev} is in the cloud");
    }

    // 第一轮：Y 先到，名字被 X 占着；随后 X 的墓碑落库。
    let r = cb.sync_now().unwrap();
    assert_eq!((r.vault.applied, r.vault.held), (1, 1), "{r:?}");
    assert!(item(&b, "TOKEN").is_none(), "{:?}", items(&b));
    // 第二轮：不需要任何写入，Y 进来。
    let r = cb.sync_now().unwrap();
    assert_eq!(r.vault.applied, 1, "{r:?}");
    assert_eq!(value_of(&b, "TOKEN").0, "new");
    assert_eq!(item(&b, "TOKEN").unwrap()["id"], Y);
    assert_eq!(item(&b, "TOKEN").unwrap()["syncedFrom"], "第三台");
}

/// 本机删除放出名字：B 自己有同名条目，A 的那一条先放着；B 删掉自己的，下一轮 A 的进来（评审 R1-1）。
#[test]
fn a_held_version_lands_after_a_local_delete_frees_its_name() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-free-a", &[]);
    let b = vault_world("desk-vault-free-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();
    create(&b, "OTHER", "from-b", "");
    let other_a = create(&a, "OTHER", "from-a", "");
    sync(&da);
    assert_eq!(
        da.status(&user()).unwrap()["vault"]["pending"],
        0,
        "A's version is in the cloud"
    );
    sync(&db);
    assert_eq!(value_of(&b, "OTHER").0, "from-b");
    sync(&db);
    assert_eq!(value_of(&b, "OTHER").0, "from-b", "still held");
    delete(&b, "OTHER");
    sync(&db);
    assert_eq!(value_of(&b, "OTHER").0, "from-a");
    assert_eq!(item(&b, "OTHER").unwrap()["id"], other_a.as_str());
}

/// 压不小的字节（信封会先 deflate）：xorshift。
fn noise(len: usize, mut x: u64) -> Vec<u8> {
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// 读一个大条目时每一片都先被限流一次、第 0 片连着三次：就地等过再读同一片，同一轮里收完，不从第 0 片重来
/// （评审 R1-2）。
#[test]
fn a_large_item_is_received_in_one_round_while_every_read_is_rate_limited() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-get429-a", &[]);
    let b = vault_world("desk-vault-get429-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let value = noise(atm_vault::limits::FILE_MAX, 0x2545_f491_4f6c_dd1d);
    a.service
        .vault_create_item(
            &user(),
            NewItem {
                name: "cert.der".into(),
                kind: Kind::File,
                value: SecretBytes::new(value.clone()),
                note: SecretText::copy_from(""),
                sync: false,
                group: String::new(),
            },
        )
        .unwrap();
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    for _ in 0..6 {
        if da.status(&user()).unwrap()["vault"]["pending"] == 0 {
            break;
        }
        sync(&da);
    }
    assert_eq!(da.status(&user()).unwrap()["vault"]["pending"], 0);
    let keys = vault_keys(&relay);
    let head = keys.iter().find(|k| !k.contains('.')).unwrap().clone();
    let shards: Vec<&String> = keys.iter().filter(|k| k.contains('.')).collect();
    assert!(shards.len() > 16, "{}", shards.len());
    {
        let mut s = relay.state();
        s.retry_after = Some(0);
        for _ in 0..3 {
            s.faults
                .push(("GET", head.clone(), 429, "RATE_LIMITED".into()));
        }
        for shard in &shards {
            s.faults
                .push(("GET", (*shard).clone(), 429, "RATE_LIMITED".into()));
        }
    }
    let joined = db.join(&user(), &code, None).unwrap();
    assert_eq!(joined["round"]["ok"], true, "{joined}");
    assert!(
        relay.state().faults.is_empty(),
        "every limited read was retried"
    );
    let Some(received) = item(&b, "cert.der") else {
        // 只在 CI 上复现过（本机 1/2/32 线程、满负载都过）：失败时把回执、状态与中继请求都打出来。
        let requests: Vec<String> = relay
            .state()
            .requests
            .iter()
            .map(|r| format!("{} {} {:?}", r.method, r.url, r.key))
            .collect();
        panic!(
            "not received in the join round\njoined: {joined}\nB status: {}\nB vault_sync: {}\nrequests ({}):\n{}",
            db.status(&user()).unwrap(),
            scalar(&b, "SELECT count(*) FROM vault_sync"),
            requests.len(),
            requests.join("\n")
        );
    };
    let id = received["id"].as_str().unwrap().to_owned();
    let (got, _) = open_raw(&b, "vault_items", "id", &id);
    assert!(got == value, "B decrypts the same bytes");
}

/// 项目落库之后密钥库那一步失败（中继 500）：已提交项目的通知照样发出（评审 R1-6）。
#[test]
fn a_failing_vault_step_does_not_swallow_project_notifications() {
    use atm_sync::desk::{DeskConnector, DeskOptions};
    use std::sync::Mutex;
    const SPACE: &str = "0123456789abcdef01234567";
    /// 测试用的空间密钥（32 个零字节），不是任何真实凭据。
    const SECRET: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let join = |w: &World, site: u16| {
        let sql = format!(
            "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
               VALUES (1, '{SPACE}', 'pc-00000000000{site}', {site}, '{:016x}', 1, '0000000000000000', 'ACTIVE', '{}');
             INSERT INTO sync_scope VALUES ('PA', 'base'), ('PA', 'records');",
            0x5a5a_0000_0000_0000u64 + u64::from(site),
            support::world::T0
        );
        w.service
            .store()
            .write(move |tx| tx.execute_batch(&sql))
            .unwrap();
    };
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-notify-a", &[("PA", "PA", true)]);
    let b = vault_world("desk-vault-notify-b", &[("PA", "PA", true)]);
    join(&a, 1);
    join(&b, 2);
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let connector = |w: &World, changed: Option<atm_sync::desk::Changed>| {
        DeskConnector::new(DeskOptions {
            service: w.service.clone(),
            client: relay.client(TOKEN, None),
            space_id: SPACE.into(),
            keys: atm_sync_protocol::desk::DeskKeys::derive(SECRET).unwrap(),
            poll: Some(Duration::from_secs(600)),
            changed,
            name: None,
        })
    };
    let ca = connector(&a, None);
    let log = seen.clone();
    let cb = connector(
        &b,
        Some(Arc::new(move |code: &str| {
            log.lock().unwrap().push(code.to_owned())
        })),
    );
    a.seed_task("PA", "另一台电脑上的任务");
    create(&a, "TOKEN", "value", "");
    let r = ca.sync_now().unwrap();
    assert_eq!(r.vault.uploaded, 1, "{r:?}");

    // B：项目照常落库；读密钥库对象时中继回 500，这一轮失败。
    relay
        .state()
        .faults
        .push(("GET", "/v/".into(), 500, "INTERNAL".into()));
    assert!(cb.sync_now().is_err());
    assert!(
        seen.lock().unwrap().iter().any(|c| c == "PA"),
        "{:?}",
        seen.lock().unwrap()
    );
}

/// 真实的令牌桶（每秒 2 个，`Retry-After` 至少 1 秒）只管密钥库的请求，B 从一个空桶开始（评审 R2-1）：
///
/// - 列 `<D>/v/` 先被限流：等过再列，不算这一轮失败；
/// - 一个 2 MiB 的文件条目二十几片，一轮的等待额度（10 秒）收不完：这一轮不报已收到，已经读到的分片留在连接器
///   里，下一轮接着读——每一片只成功读一次，不从第 0 片重来；
/// - 收齐之后照常做完整摘要与 AEAD 校验，B 解出的字节与原值完全一致。
#[test]
fn a_large_item_is_received_across_rounds_under_a_real_token_bucket() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-bucket-a", &[]);
    let b = vault_world("desk-vault-bucket-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let value = noise(atm_vault::limits::FILE_MAX, 0x0123_4567_89ab_cdef);
    a.service
        .vault_create_item(
            &user(),
            NewItem {
                name: "cert.der".into(),
                kind: Kind::File,
                value: SecretBytes::new(value.clone()),
                note: SecretText::copy_from(""),
                sync: false,
                group: String::new(),
            },
        )
        .unwrap();
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    for _ in 0..6 {
        if da.status(&user()).unwrap()["vault"]["pending"] == 0 {
            break;
        }
        sync(&da);
    }
    assert_eq!(da.status(&user()).unwrap()["vault"]["pending"], 0);
    let shards: Vec<String> = vault_keys(&relay)
        .into_iter()
        .filter(|k| k.contains('.'))
        .collect();
    assert!(shards.len() > 20, "{}", shards.len());

    let mut bucket = support::Bucket::new(2.0, "/v/");
    bucket.drain();
    relay.state().bucket = Some(bucket);

    let joined = db.join(&user(), &code, None).unwrap();
    assert_eq!(joined["round"]["ok"], true, "{joined}");
    assert!(
        item(&b, "cert.der").is_none(),
        "not reported as received while the object is incomplete"
    );
    let mut rounds = 0;
    while item(&b, "cert.der").is_none() {
        rounds += 1;
        assert!(rounds <= 3, "progress carries over between rounds");
        sync(&db);
    }
    let bucket = relay.state().bucket.clone().unwrap();
    assert!(
        bucket
            .limited
            .iter()
            .any(|(m, k)| *m == "GET" && k.is_none()),
        "the listing was rate limited: {:?}",
        bucket.limited
    );
    for shard in &shards {
        let fetched = bucket
            .allowed
            .iter()
            .filter(|(m, k)| *m == "GET" && k.as_deref() == Some(shard.as_str()))
            .count();
        assert_eq!(fetched, 1, "{shard} was read once");
    }
    let id = item(&b, "cert.der").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (got, _) = open_raw(&b, "vault_items", "id", &id);
    assert!(got == value, "B decrypts the same bytes");
}

/// 上传方向的限流（评审 R3-1）：B 一开始就有待传条目；整枚 token 共用一个令牌桶（照 atm-relay，每秒 3 个，项目
/// 清单、知识库与密钥库的请求都算），每轮开始时桶是满的（相当于轮询间隔里回满）。B 的一轮先列项目清单、知识库与
/// 密钥库，正好用光三个令牌，紧接着的第一个 PUT 被限流：句柄就地等过再写同一个请求，这一轮传上去（pending=0）；
/// A 取回后解出的值一致。
#[test]
fn a_pending_item_is_uploaded_while_the_shared_token_bucket_is_empty() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-put429-a", &[]);
    let b = vault_world("desk-vault-put429-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    db.join(&user(), &code, None).unwrap();
    // 加入后后台轮询立即跑的那一轮做完（`sync_now` 等它），之后轮询要隔很久才再跑。
    sync(&db);
    create(&b, "PUT_LIMITED", &format!("{MARK}-put"), "");
    assert_eq!(db.status(&user()).unwrap()["vault"]["pending"], 1);
    relay.state().bucket = Some(support::Bucket::new(3.0, ""));

    let mut rounds = 0;
    while db.status(&user()).unwrap()["vault"]["pending"] != 0 {
        rounds += 1;
        assert!(
            rounds <= 3,
            "the pending item reaches the cloud within a few rounds"
        );
        // 轮询间隔里桶回满。
        std::thread::sleep(Duration::from_millis(1100));
        db.sync_now(&user()).unwrap();
    }
    let bucket = relay.state().bucket.take().unwrap();
    assert!(
        bucket
            .limited
            .iter()
            .any(|(m, k)| *m == "PUT" && k.as_deref().is_some_and(|k| k.contains("/v/"))),
        "the upload was rate limited: {:?}",
        bucket.limited
    );
    assert!(
        bucket
            .allowed
            .iter()
            .any(|(m, k)| *m == "GET" && k.is_none()),
        "listings share the bucket"
    );

    sync(&da);
    assert_eq!(value_of(&a, "PUT_LIMITED").0, format!("{MARK}-put"));
}

/// 两台都退出、换一个新空间再连上（ADR-021）：条目全部传进新空间，退出期间改过、新建的也在。退出期间删掉的，另一台还
/// 留着就会回来：退出之后的删除只算本机的，宁可多一条，也不悄悄删掉另一台的。
#[test]
fn secrets_follow_into_a_new_space_after_leaving() {
    let old = MemoryRelay::new(false);
    let a = vault_world("desk-vault-again-a", &[("PA", "PA", true)]);
    let b = vault_world("desk-vault-again-b", &[]);
    let (da, db) = (manual(&a, &old, "台式机"), manual(&b, &old, "笔记本"));
    for (name, value) in [("KEPT", "k1"), ("EDITED", "e1"), ("GONE", "g1")] {
        create(&a, name, value, "");
    }
    let on = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    db.join(&user(), on["pairingCode"].as_str().unwrap(), None)
        .unwrap();
    assert_eq!(items(&b).len(), 3);
    db.leave(&user()).unwrap();
    da.leave(&user()).unwrap();
    set_value(&b, "EDITED", "e2");
    create(&b, "NEW", "n1", "");
    delete(&a, "GONE");
    drop((da, db));

    let relay = MemoryRelay::new(false);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let on = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    assert!(!vault_keys(&relay).is_empty(), "uploaded to the new space");
    db.join(&user(), on["pairingCode"].as_str().unwrap(), None)
        .unwrap();
    for _ in 0..2 {
        sync(&da);
        sync(&db);
    }
    for w in [&a, &b] {
        assert_eq!(value_of(w, "KEPT").0, "k1");
        assert_eq!(value_of(w, "EDITED").0, "e2");
        assert_eq!(value_of(w, "NEW").0, "n1");
        assert_eq!(value_of(w, "GONE").0, "g1");
        assert_eq!(
            scalar(w, "SELECT count(*) FROM vault_sync WHERE pending = 1"),
            0
        );
    }
}
