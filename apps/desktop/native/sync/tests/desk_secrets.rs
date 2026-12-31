//! 多台电脑同步的密钥与配对码（ADR-019 WI-10 最小，ATM-D-796）：
//!
//! - 中继 token、空间密钥、配对码只经 DPAPI 存在 `<数据目录>/sync/secrets.dpapi.json`：库里任何一张表（含事件、
//!   全局流、发件表、收件表、冲突记录）、库文件与 WAL 的原始字节、状态、一轮的结果里都没有；文件里也只有密文；
//! - 云端只看到密文：中继上的文档里没有任务正文、token 与空间密钥；
//! - 系统加密不可用时开启、加入都在第一个请求之前拒绝，绝不退回明文；
//! - 退出删掉本机的机器空间密钥，手机同步的密钥条目原样保留；
//! - 入口都先查能力（守卫：`desk_admin.rs`、`desk_lan.rs` 每个带主体的入口第一句就是 `capability::require`）。

mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use atm_domain::work::Operation;
use atm_service::work::{PatchItem, Target};
use atm_sync::desk_admin::{DeskAdmin, DeskAdminOptions, public_error, round_value};
use atm_sync::errors::Failure;
use atm_sync::secrets::{Dpapi, DpapiSecretStore, FILE_NAME, SecretName};
use rusqlite::types::ValueRef;
use serde_json::Value;
use support::world::{RELAY_URL, World, user, world};
use support::{MemoryRelay, TOKEN};

const TITLE: &str = "只该以密文出现在云端的任务正文";
const MOBILE_TOKEN: &str = "mobile-relay-token-0b5e";

fn manual(w: &World, relay: &MemoryRelay, name: &str) -> DeskAdmin {
    admin_with(
        w,
        relay,
        name,
        DpapiSecretStore::open(&w.dir.join("sync"), Some(Dpapi)),
    )
}

fn admin_with(
    w: &World,
    relay: &MemoryRelay,
    name: &str,
    secrets: DpapiSecretStore<Dpapi>,
) -> DeskAdmin {
    DeskAdmin::new(DeskAdminOptions {
        service: w.service.clone(),
        secrets,
        transport: Arc::new(relay.clone()),
        app_version: "3.0.0-test".into(),
        device_name: Some(name.into()),
        poll: Some(Duration::from_secs(600)),
        listen: None,
    })
}

/// 库里每一张表的每一格，文本与二进制按字节原样拼起来。
fn everything_in_the_database(w: &World) -> String {
    w.service
        .store()
        .read(|tx| {
            let tables: Vec<String> = tx
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut out = String::new();
            for table in tables {
                let mut statement = tx.prepare(&format!("SELECT * FROM \"{table}\""))?;
                let columns = statement.column_count();
                let mut rows = statement.query([])?;
                while let Some(row) = rows.next()? {
                    for i in 0..columns {
                        match row.get_ref(i)? {
                            ValueRef::Text(b) | ValueRef::Blob(b) => {
                                out.push_str(&String::from_utf8_lossy(b))
                            }
                            other => out.push_str(&format!("{other:?}")),
                        }
                        out.push('\n');
                    }
                }
            }
            Ok::<_, rusqlite::Error>(out)
        })
        .unwrap()
}

/// 库文件、WAL 的原始字节（删掉的页里也不许有）。
fn database_files(w: &World) -> Vec<u8> {
    let mut out = Vec::new();
    for name in ["atm.sqlite", "atm.sqlite-wal"] {
        if let Ok(bytes) = std::fs::read(w.dir.join(name)) {
            out.extend(bytes);
        }
    }
    out
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

/// 用例自己生成的隔离密钥文件：名字（明文）与密文（base64）。
fn secret_file(dir: &Path) -> serde_json::Map<String, Value> {
    match std::fs::read(dir.join("sync").join(FILE_NAME)) {
        Ok(bytes) => match serde_json::from_slice(&bytes).unwrap() {
            Value::Object(m) => m,
            other => panic!("{other}"),
        },
        Err(_) => serde_json::Map::new(),
    }
}

fn assert_clean(what: &str, text: &str, secrets: &[&str]) {
    for (i, secret) in secrets.iter().enumerate() {
        assert!(!text.contains(secret), "{what} 里出现了第 {i} 项秘密");
    }
}

/// 开启、加入、接力、退出走一遍：秘密只在 DPAPI 文件里，而且是密文；云端只看到密文；手机的密钥条目不受影响。
#[test]
fn desk_secrets_stay_in_the_dpapi_file_and_the_relay_only_sees_ciphertext() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-secrets-a", &[("PA", "PA", true)]);
    let b = world("desk-secrets-b", &[]);
    // A 上手机同步已经保存过自己的 token：多台电脑同步写、删自己的条目时不能碰它。
    DpapiSecretStore::open(&a.dir.join("sync"), Some(Dpapi))
        .write(SecretName::RelayToken, MOBILE_TOKEN)
        .unwrap();
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    a.seed_task("PA", TITLE);

    let on = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap();
    let code = on["pairingCode"].as_str().unwrap().to_owned();
    let pairing = atm_sync_protocol::desk::pairing::decode(&code, 0).unwrap();
    let space_secret = pairing.space_secret.clone();
    assert_eq!(pairing.relay_token, TOKEN);
    let secrets = [TOKEN, space_secret.as_str(), code.as_str()];

    let joined = db.join(&user(), &code, None).unwrap();
    assert_clean("加入的结果", &joined.to_string(), &secrets);
    let key = b.task_keys("PA")[0].clone();
    let version = b.task("PA", &key)["version"].as_i64().unwrap();
    b.service
        .patch_work_items(
            &user(),
            &Target::new("PA", None, "secrets-complete"),
            vec![PatchItem::new(&key, Operation::Complete).version(version)],
        )
        .unwrap();
    let rounds = [
        round_value(&db.sync_now(&user())),
        round_value(&da.sync_now(&user())),
    ];
    assert_eq!(rounds[1]["applied"], 1, "{}", rounds[1]);

    for (name, w, admin) in [("A", &a, &da), ("B", &b, &db)] {
        assert_clean(
            &format!("{name} 的库"),
            &everything_in_the_database(w),
            &secrets,
        );
        let raw = database_files(w);
        for (i, secret) in secrets.iter().enumerate() {
            assert!(
                !contains(&raw, secret),
                "{name} 的库文件里出现了第 {i} 项秘密"
            );
        }
        assert_clean(
            &format!("{name} 的状态"),
            &admin.status(&user()).unwrap().to_string(),
            &secrets,
        );
        // 密钥文件里只有名字与 DPAPI 密文：明文的 token、空间密钥都不在。
        let file = serde_json::to_string(&secret_file(&w.dir)).unwrap();
        assert!(file.contains("desk-space-secret"), "{name}: {file:?}");
        assert_clean(&format!("{name} 的密钥文件"), &file, &secrets);
    }
    for round in &rounds {
        assert_clean("一轮的结果", &round.to_string(), &secrets);
    }

    // 云端只看到密文：键名、修订号、时间之外，正文与秘密都读不出来。
    let cloud: String = relay
        .state()
        .docs
        .values()
        .map(|d| format!("{} {}\n", d.key, d.data))
        .collect();
    assert!(cloud.contains("atm2/"), "the desk space is on the relay");
    for (what, plain) in [("任务正文", TITLE), ("项目名", "项目 PA")] {
        assert!(!cloud.contains(plain), "云端看到了{what}");
    }
    assert_clean("云端", &cloud, &secrets);

    // 退出：本机的机器空间密钥（中继地址、token、空间密钥、未完成的加入）都删掉，手机同步的那一项还在。
    db.leave(&user()).unwrap();
    let left = secret_file(&b.dir);
    assert!(
        left.keys().all(|k| !k.starts_with("desk-")),
        "{:?}",
        left.keys().collect::<Vec<_>>()
    );
    da.leave(&user()).unwrap();
    let kept = DpapiSecretStore::open(&a.dir.join("sync"), Some(Dpapi));
    assert_eq!(
        kept.read(SecretName::RelayToken).as_deref(),
        Some(MOBILE_TOKEN)
    );
    for name in [
        SecretName::DeskRelayUrl,
        SecretName::DeskRelayToken,
        SecretName::DeskSpaceSecret,
        SecretName::DeskPendingJoin,
        SecretName::DeskLan,
    ] {
        assert_eq!(kept.read(name), None, "{}", name.as_str());
    }
}

/// 系统加密不可用：开启、加入都在第一个请求之前拒绝（`SECRET_STORE_UNAVAILABLE`），什么都没写——
/// 没有空间、没有名册、没有密钥文件，绝不退回明文。
#[test]
fn without_os_encryption_nothing_is_sent_and_nothing_is_saved() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-secrets-no-dpapi-a", &[("PA", "PA", true)]);
    let b = world("desk-secrets-no-dpapi-b", &[]);
    let broken = |w: &World| DpapiSecretStore::<Dpapi>::open(&w.dir.join("sync"), None);
    let da = admin_with(&a, &relay, "台式机", broken(&a));
    let refused = |r: Result<Value, Failure>| match r {
        Err(Failure::Command { code, message }) => {
            assert_eq!(code, "SECRET_STORE_UNAVAILABLE");
            assert!(!message.contains(TOKEN), "{message}");
        }
        other => panic!("{other:?}"),
    };
    refused(da.enable(&user(), RELAY_URL, TOKEN, None));
    assert_eq!(relay.request_count(), 0, "nothing reached the relay");

    // 一台正常的电脑开启，拿它的码在不可用的那台上加入。
    let good = manual(&b, &relay, "台式机");
    let code = good.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    // 开启之后后台轮询立刻跑一轮：停下等它做完，下面的计数只算加入的请求。
    good.stop();
    let sent = relay.request_count();
    refused(da.join(&user(), &code, None));
    assert_eq!(relay.request_count(), sent, "the join sent nothing");
    let spaces = a
        .service
        .store()
        .read(|tx| {
            tx.query_row("SELECT count(*) FROM sync_space", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(spaces, 0);
    assert!(!a.dir.join("sync").join(FILE_NAME).exists());
}

/// 错误文字里没有秘密：中继在错误正文里反射 token、配对码过期、配对码被改坏，设置页拿到的话都不含码、token
/// 与空间密钥（宿主日志记的也是这句话：`runtime/src/entries.rs` 的 `start_desk`）。
#[test]
fn error_text_never_carries_the_code_or_the_keys() {
    let relay = MemoryRelay::new(false);
    let a = world("desk-secrets-errors-a", &[("PA", "PA", true)]);
    let b = world("desk-secrets-errors-b", &[]);
    let (da, db) = (manual(&a, &relay, "台式机"), manual(&b, &relay, "笔记本"));
    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    let pairing = atm_sync_protocol::desk::pairing::decode(&code, 0).unwrap();
    let secrets = [TOKEN, pairing.space_secret.as_str(), code.as_str()];
    let check = |what: &str, f: Failure| {
        let (_, _, message) = public_error(&f);
        assert_clean(what, &message, &secrets);
        assert_clean(what, &f.to_string(), &secrets);
    };

    // 中继把 token 写进错误正文反射回来。
    relay
        .state()
        .faults
        .push(("GET", "roster".into(), 500, format!("echo {TOKEN} {code}")));
    check("中继反射", db.join(&user(), &code, None).unwrap_err());

    // 过期的码：时钟拨到 25 小时后解码。
    let later = pairing.expires_at_ms + 3_600_000;
    check(
        "过期的码",
        atm_sync_protocol::desk::pairing::decode(&code, later)
            .map(|_| ())
            .map_err(Failure::from)
            .unwrap_err(),
    );

    // 改坏的码。
    let mut broken = code.clone();
    broken.truncate(code.len() - 5);
    check("改坏的码", db.join(&user(), &broken, None).unwrap_err());
}

/// 守卫：`desk_admin.rs`、`desk_lan.rs` 里每个接收主体的公开入口，第一句都是 `capability::require`（USER_ONLY 在任何
/// 副作用之前）。
#[test]
fn every_desk_entry_checks_the_capability_first() {
    for (file, at_least) in [("desk_admin.rs", 7), ("desk_lan.rs", 3)] {
        let source =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file))
                .unwrap();
        let offenders = entries_without_a_first_check(&source);
        assert!(offenders.is_empty(), "{file}: {offenders:?}");
        let names = entry_names(&source);
        assert!(names.len() >= at_least, "{file}: {names:?}");
    }
}

#[test]
fn the_capability_guard_turns_red_on_each_way_round() {
    let ok = "    pub fn leave(&self, principal: &Principal) -> Result<Value, Failure> {\n        capability::require(principal, Capability::SyncConfigure)?;\n        x()\n    }\n";
    assert!(entries_without_a_first_check(ok).is_empty());
    assert_eq!(entry_names(ok), ["leave"]);
    let late = "    pub fn leave(&self, principal: &Principal) -> Result<Value, Failure> {\n        self.stop();\n        capability::require(principal, Capability::SyncConfigure)?;\n    }\n";
    assert_eq!(entries_without_a_first_check(late), ["leave"]);
    let none = "    pub fn join(\n        &self,\n        principal: &Principal,\n        code: &str,\n    ) -> Result<Value, Failure> {\n        let _admin = lock(&self.admin);\n    }\n";
    assert_eq!(entries_without_a_first_check(none), ["join"]);
}

/// `pub fn` 的名字，参数里带 `&Principal` 的。
fn entry_names(source: &str) -> Vec<String> {
    entries(source).into_iter().map(|(name, _)| name).collect()
}

fn entries_without_a_first_check(source: &str) -> Vec<String> {
    entries(source)
        .into_iter()
        .filter(|(_, first)| !first.starts_with("capability::require(principal,"))
        .map(|(name, _)| name)
        .collect()
}

/// `(名字, 函数体第一句)`：签名从 `pub fn` 到行尾的 `{`，第一句是之后第一行非空的代码。
fn entries(source: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = source.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_start();
        if let Some(rest) = line.strip_prefix("pub fn ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let mut signature = String::new();
            let mut j = i;
            while j < lines.len() {
                signature.push_str(lines[j]);
                if lines[j].trim_end().ends_with('{') {
                    break;
                }
                j += 1;
            }
            if signature.contains("principal: &Principal") {
                let first = lines[j + 1..]
                    .iter()
                    .map(|l| l.trim())
                    .find(|l| !l.is_empty() && !l.starts_with("//"))
                    .unwrap_or_default()
                    .to_owned();
                out.push((name, first));
            }
            i = j;
        }
        i += 1;
    }
    out
}

/// 密钥文件读不出来（这里被别的进程独占打开）：开启、加入在第一个请求之前拒绝，退出在提交之前拒绝
/// （`SECRET_STORE_UNREADABLE`），什么都没改；文件恢复后照常（评审 sync-tail R2-1）。
#[test]
#[cfg(windows)]
fn an_unreadable_secret_file_stops_enable_join_and_leave_before_anything_changes() {
    use std::os::windows::fs::OpenOptionsExt;
    let relay = MemoryRelay::new(false);
    let a = world("desk-secrets-locked-a", &[("PA", "PA", true)]);
    let b = world("desk-secrets-locked-b", &[]);
    let hold = |w: &World| {
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(w.dir.join("sync").join(FILE_NAME))
            .unwrap()
    };
    let refused = |r: Result<Value, Failure>| match r {
        Err(Failure::Command { code, message }) => {
            assert_eq!(code, "SECRET_STORE_UNREADABLE");
            assert!(!message.contains(TOKEN), "{message}");
        }
        other => panic!("{other:?}"),
    };
    // 手机同步先存了一项：文件在。
    let store = DpapiSecretStore::open(&a.dir.join("sync"), Some(Dpapi));
    store.write(SecretName::RelayToken, MOBILE_TOKEN).unwrap();
    let da = manual(&a, &relay, "台式机");
    let held = hold(&a);
    refused(da.enable(&user(), RELAY_URL, TOKEN, None));
    assert_eq!(relay.request_count(), 0, "nothing reached the relay");
    drop(held);

    let code = da.enable(&user(), RELAY_URL, TOKEN, None).unwrap()["pairingCode"]
        .as_str()
        .unwrap()
        .to_owned();
    da.stop();
    let db = manual(&b, &relay, "笔记本");
    DpapiSecretStore::open(&b.dir.join("sync"), Some(Dpapi))
        .write(SecretName::RelayToken, MOBILE_TOKEN)
        .unwrap();
    let held = hold(&b);
    let sent = relay.request_count();
    refused(db.join(&user(), &code, None));
    assert_eq!(relay.request_count(), sent, "the join sent nothing");
    drop(held);

    // 退出：读不出来时什么都不改，仍在空间里、密钥都在；恢复后退出照常，手机的那一项留着。
    let held = hold(&a);
    refused(da.leave(&user()));
    drop(held);
    assert_eq!(da.status(&user()).unwrap()["state"], "ACTIVE");
    assert!(store.read(SecretName::DeskSpaceSecret).is_some());
    da.leave(&user()).unwrap();
    assert_eq!(da.status(&user()).unwrap()["state"], "PAUSED");
    assert!(store.read(SecretName::DeskSpaceSecret).is_none());
    assert_eq!(
        store.read(SecretName::RelayToken).as_deref(),
        Some(MOBILE_TOKEN)
    );
}
