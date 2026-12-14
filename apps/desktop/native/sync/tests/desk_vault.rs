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

fn vault_world(name: &str, projects: &[(&str, &str, bool)]) -> World {
    world_with(name, projects, |svc, dir| {
        svc.with_vault(Vault::open(&dir.join("vault"), Box::new(Fake)))
    })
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
    let r = admin.sync_now(&user()).unwrap();
    assert!(!r.paused, "{r:?}");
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
            },
        )
        .unwrap();

    // 第一片就被限流：这一轮照常成功，条目还在待传。
    relay
        .state()
        .faults
        .push(("PUT", "/v/".into(), 429, "RATE_LIMITED".into()));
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
    let mut per_round = vec![0usize];
    for r in &relay.state().requests {
        if r.method == "GET" && r.url.contains("prefix=") && r.url.contains("%2Fv%2F") {
            per_round.push(0);
        } else if r.method == "PUT" && r.key.as_deref().is_some_and(|k| k.contains("/v/")) {
            *per_round.last_mut().unwrap() += 1;
        }
    }
    let busy: Vec<usize> = per_round.into_iter().filter(|n| *n > 0).collect();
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

/// 删除放出名字之后，先放着的同名版本下一轮就落库，不需要别的写入（评审 R1-1）：
///
/// - 远端墓碑：A 删掉 X、再建同名的 Y，Y 在云端排在 X 的墓碑前面（按 V 的顺序）。B 这一轮先遇到 Y（名字被 X
///   占着，先放着）再落 X 的墓碑；下一轮 Y 就进来。
/// - 本机删除：B 自己有同名条目，A 的那一条先放着；B 删掉自己的那一条，下一轮 A 的就进来。
#[test]
fn a_held_version_lands_after_a_delete_frees_its_name() {
    let relay = MemoryRelay::new(false);
    let a = vault_world("desk-vault-free-a", &[]);
    let b = vault_world("desk-vault-free-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let x = create(&a, "TOKEN", "old", "");
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    let pairing = atm_sync_protocol::desk::pairing::decode(&code, 0).unwrap();
    let keys = atm_sync_protocol::desk::DeskKeys::derive(&pairing.space_secret).unwrap();
    db.join(&user(), &code, None).unwrap();
    assert_eq!(value_of(&b, "TOKEN").0, "old");

    // A 删掉 X，重建同名条目，直到新条目的 V 排在 X 的前面（每次一半的机会）。
    delete(&a, "TOKEN");
    let mut y = create(&a, "TOKEN", "new", "");
    let mut tries = 0;
    while keys.vault_item_hash(&y) > keys.vault_item_hash(&x) {
        tries += 1;
        assert!(tries < 64, "no ID sorted before X");
        delete(&a, "TOKEN");
        y = create(&a, "TOKEN", "new", "");
    }
    sync(&da);

    // 第一轮：Y 先到，名字被 X 占着；随后 X 的墓碑落库。
    sync(&db);
    assert!(item(&b, "TOKEN").is_none(), "{:?}", items(&b));
    // 下一轮：不需要任何写入，Y 进来。
    sync(&db);
    assert_eq!(value_of(&b, "TOKEN").0, "new");
    assert_eq!(item(&b, "TOKEN").unwrap()["id"], y.as_str());

    // 本机删除：B 建了自己的 OTHER，A 的 OTHER 进不来；B 删掉自己的，下一轮 A 的进来。
    create(&b, "OTHER", "from-b", "");
    let other_a = create(&a, "OTHER", "from-a", "");
    sync(&da);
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
    let id = item(&b, "cert.der").expect("received in the join round")["id"]
        .as_str()
        .unwrap()
        .to_owned();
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
