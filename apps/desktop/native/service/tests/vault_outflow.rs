//! 守卫①「明文只在允许的位置」的本机部分（ADR-020 §9 第 1 条；规格 §3.3；WI-01）。
//!
//! 一个已知值走遍新建、修改、删除、轮换 LK、整库备份、项目导出（三种格式），然后逐字节搜索原文与
//! base64 / base64url / hex（大小写）：
//! - `<世界目录>` 下全部文件（库、WAL、备份、导出包与解开的包库、导出的 JSON / CSV），`keyring.dpapi` 除外；
//! - 事件、全局流、搜索、幂等回执：密钥库服务一行都不写；
//! - 错误：值不出现在任何错误里。
//!
//! 静态守卫：密钥库服务不调用事件与搜索的写入函数；明文类型只在密钥库模块里解包。都有阳性对照。

mod support;

use atm_domain::error::ErrorCode;
use atm_service::exchange::ExchangeConfig;
use atm_service::vault::Vault;
use atm_service::vault::items::{ItemPatch, NewItem};
use atm_vault::codec::{to_base64url, to_hex};
use atm_vault::keyfile::Sealer;
use atm_vault::limits::ENV_MAX;
use atm_vault::local::Kind;
use atm_vault::secret::{SecretBytes, SecretText};
use std::io::Read;
use std::path::{Path, PathBuf};
use support::*;

const VALUE: &str = "tok_vault_sentinel_0123456789XYZ";
const VALUE2: &str = "tok_vault_second_sentinel_ABCDEFG";
const NOTE: &str = "note-sentinel-QWERTYUIOP";

struct Fake;
impl Sealer for Fake {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        let mut out = b"FAKE".to_vec();
        out.extend(data.iter().map(|b| b ^ 0x5a));
        Some(out)
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        Some(
            sealed
                .strip_prefix(b"FAKE")?
                .iter()
                .map(|b| b ^ 0x5a)
                .collect(),
        )
    }
}

fn base64_std(bytes: &[u8]) -> String {
    to_base64url(bytes).replace('-', "+").replace('_', "/")
}

/// 一个秘密的各种写法。base64 按三种对齐各取中间一段（值嵌在更长的字节串里时也能认出来）。
fn needles(secret: &str) -> Vec<Vec<u8>> {
    let b = secret.as_bytes();
    let mut out = vec![
        b.to_vec(),
        to_hex(b).into_bytes(),
        to_hex(b).to_uppercase().into_bytes(),
    ];
    for pad in 0..3usize {
        let mut shifted = vec![b'#'; pad];
        shifted.extend_from_slice(b);
        for text in [to_base64url(&shifted), base64_std(&shifted)] {
            let inner = &text[4..text.len() - 4];
            out.push(inner.as_bytes().to_vec());
        }
    }
    out
}

fn find(hay: &[u8], needles: &[Vec<u8>]) -> Option<String> {
    needles
        .iter()
        .find(|n| hay.windows(n.len()).any(|w| w == n.as_slice()))
        .map(|n| String::from_utf8_lossy(n).into_owned())
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn unzip_all(zip: &Path) -> Vec<(String, Vec<u8>)> {
    let mut a = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    (0..a.len())
        .map(|i| {
            let mut e = a.by_index(i).unwrap();
            let mut b = Vec::new();
            e.read_to_end(&mut b).unwrap();
            (e.name().unwrap().into_owned(), b)
        })
        .collect()
}

fn ledger_counts(w: &World) -> Vec<i64> {
    w.svc
        .store()
        .read(|tx| {
            [
                "events",
                "global_feed",
                "search_docs",
                "idempotency_receipts",
            ]
            .iter()
            .map(|t| tx.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0)))
            .collect::<rusqlite::Result<Vec<i64>>>()
        })
        .unwrap()
}

fn item(name: &str, value: &str) -> NewItem {
    NewItem {
        name: name.to_owned(),
        kind: Kind::Env,
        value: SecretBytes::new(value.as_bytes().to_vec()),
        note: SecretText::copy_from(NOTE),
        sync: false,
        group: String::new(),
    }
}

#[test]
fn a_known_value_is_found_nowhere_but_in_ciphertext() {
    let w = world_built("vault-outflow", None, None, |svc, dir| {
        svc.with_exchange(ExchangeConfig {
            exports: dir.join("exports"),
            app_version: "3.0.0-test".into(),
        })
        .with_vault(Vault::open(&dir.join("data").join("vault"), Box::new(Fake)))
    });
    let ledger_before = ledger_counts(&w);
    let mut errors = Vec::new();

    let a = w
        .svc
        .vault_create_item(&user(), item("DEPLOY_TOKEN", VALUE))
        .unwrap();
    // 错误分支：值出现在入参里，不得出现在错误里。
    errors.push(
        w.svc
            .vault_create_item(&user(), item("DEPLOY_TOKEN", VALUE))
            .unwrap_err(),
    );
    errors.push(
        w.svc
            .vault_create_item(
                &user(),
                item("TOO_LONG", &format!("{VALUE}{}", "x".repeat(ENV_MAX))),
            )
            .unwrap_err(),
    );
    errors.push(
        w.svc
            .vault_create_item(&user(), item("NUL", &format!("{VALUE}\0")))
            .unwrap_err(),
    );
    errors.push(
        w.svc
            .vault_update_item(
                &user(),
                &a.id,
                ItemPatch {
                    version: a.version + 100,
                    value: Some(SecretBytes::new(VALUE2.as_bytes().to_vec())),
                    note: Some(SecretText::copy_from(NOTE)),
                    ..Default::default()
                },
            )
            .unwrap_err(),
    );
    errors.push(
        w.svc
            .vault_create_item(&agent(), item("AGENT", VALUE))
            .unwrap_err(),
    );
    let b = w
        .svc
        .vault_update_item(
            &user(),
            &a.id,
            ItemPatch {
                version: a.version,
                value: Some(SecretBytes::new(VALUE2.as_bytes().to_vec())),
                ..Default::default()
            },
        )
        .unwrap();
    let c = w
        .svc
        .vault_create_item(&user(), item("OTHER", VALUE))
        .unwrap();
    w.svc.vault_delete_item(&user(), &c.id, c.version).unwrap();
    w.svc.vault_rotate_lk(&user()).unwrap();
    w.svc
        .vault_create_item(&user(), item("AFTER_ROTATE", VALUE))
        .unwrap();
    assert!(b.version > a.version);
    // 列表与历史只有元数据。
    let listed = serde_json::to_string(&w.svc.vault_list_items(&user()).unwrap()).unwrap();
    let history =
        serde_json::to_string(&w.svc.vault_item_history(&user(), &a.id).unwrap()).unwrap();
    // 外流路径：整库备份、三种导出。
    w.svc.create_manual_backup(&user()).unwrap();
    let mut exported = Vec::new();
    for format in ["aytproj", "json", "csv"] {
        let out = w.svc.export_project(&user(), "ATM", format).unwrap();
        exported.push(PathBuf::from(out["path"].as_str().unwrap()));
    }

    let all: Vec<Vec<u8>> = [VALUE, VALUE2, NOTE]
        .iter()
        .flat_map(|s| needles(s))
        .collect();
    // 1. 世界目录下的全部文件（库、WAL、备份、导出），keyring 除外。
    let mut paths = Vec::new();
    files(&w.dir, &mut paths);
    let keyring = w.dir.join("data").join("vault").join("keyring.dpapi");
    assert!(paths.contains(&keyring));
    assert!(paths.iter().any(|p| p.ends_with("atm.sqlite")));
    assert!(
        paths.iter().any(|p| p.starts_with(w.dir.join("backups"))),
        "{paths:?}"
    );
    for p in paths.iter().filter(|p| **p != keyring) {
        // 库正开着：碰上 SQLite 加锁的那一瞬读不到，等一下再读。
        let bytes = (0..40)
            .find_map(|_| {
                std::fs::read(p)
                    .map_err(|_| std::thread::sleep(std::time::Duration::from_millis(50)))
                    .ok()
            })
            .unwrap_or_else(|| std::fs::read(p).unwrap());
        assert_eq!(find(&bytes, &all), None, "{}", p.display());
    }
    // 2. 项目包解开之后（zip 是压缩的，按条目逐个查）。
    for (name, body) in unzip_all(&exported[0]) {
        assert_eq!(find(&body, &all), None, "{name}");
    }
    // 3. 库里的密钥库内容只有密文：解开前就能读的列里没有值。
    assert_eq!(find(listed.as_bytes(), &all), None);
    assert_eq!(find(history.as_bytes(), &all), None);
    // 4. 事件、全局流、搜索、幂等回执：一行都没有多。
    assert_eq!(ledger_counts(&w), ledger_before);
    // 5. 错误里没有值（守卫⑤ 的本机条目部分）。
    let codes: Vec<ErrorCode> = errors.iter().map(|e| e.code).collect();
    assert_eq!(
        codes,
        vec![
            ErrorCode::VAULT_NAME_TAKEN,
            ErrorCode::VAULT_ITEM_TOO_LARGE,
            ErrorCode::VAULT_ITEM_TOO_LARGE,
            ErrorCode::VERSION_CONFLICT,
            ErrorCode::USER_AUTHORIZATION_REQUIRED,
        ]
    );
    for e in &errors {
        let text = format!(
            "{} {} {:?}",
            e.message,
            serde_json::Value::Object(e.details.clone()),
            e.reason
        );
        assert_eq!(find(text.as_bytes(), &all), None, "{text}");
    }
}

/// 阳性对照：搜索本身能找到各种写法（防止守卫空转）。
#[test]
fn the_search_finds_every_encoding() {
    let all = needles(VALUE);
    for hay in [
        format!("xx{VALUE}yy"),
        format!("{{\"v\":\"{}\"}}", to_base64url(VALUE.as_bytes())),
        base64_std(format!("ab{VALUE}").as_bytes()),
        to_hex(format!("z{VALUE}").as_bytes()).to_uppercase(),
    ] {
        assert!(find(hay.as_bytes(), &all).is_some(), "{hay}");
    }
    assert_eq!(find(b"nothing to see", &all), None);
}

fn native_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rust_sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// 去掉 `#[cfg(test)]` 之后的部分（单元用例不算生产代码）。
fn production(text: &str) -> &str {
    text.split("#[cfg(test)]").next().unwrap_or(text)
}

/// §3.3：密钥库服务不调用事件、全局流、搜索、幂等回执的写入（各自的模块与表名都不许出现）。
fn ledger_violations(text: &str) -> Vec<&'static str> {
    const FORBIDDEN: &[&str] = &[
        "events::append",
        "append_event",
        "search::",
        "upsert_doc",
        "global_feed",
        "search_docs",
        "idempotency_receipts",
        "INSERT INTO events",
        "receipts::",
        "store_receipt",
    ];
    FORBIDDEN
        .iter()
        .copied()
        .filter(|f| production(text).contains(f))
        .collect()
}

#[test]
fn the_vault_service_never_writes_events_search_or_receipts() {
    let mut sources = Vec::new();
    rust_sources(
        &native_root().join("service").join("src").join("vault"),
        &mut sources,
    );
    rust_sources(&native_root().join("vault").join("src"), &mut sources);
    assert!(sources.len() >= 8, "{sources:?}");
    for path in &sources {
        let text = std::fs::read_to_string(path).unwrap();
        assert_eq!(
            ledger_violations(&text),
            Vec::<&str>::new(),
            "{}",
            path.display()
        );
    }
    // 阳性对照。
    assert_eq!(
        ledger_violations("fn f(tx: &T) { atm_store::events::append_event(tx, e); }"),
        vec!["events::append", "append_event"]
    );
    assert_eq!(
        ledger_violations("tx.execute(\"INSERT INTO global_feed ...\")"),
        vec!["global_feed"]
    );
    assert!(ledger_violations("#[cfg(test)]\nmod t { fn f() { upsert_doc(); } }").is_empty());
}

/// ADR-020 §2.3：明文类型只在密钥库模块里解包（`expose_secret`）。运行器（WI-03）落在 `vault/src` 里。
#[test]
fn plaintext_is_unwrapped_only_inside_the_vault_modules() {
    let allowed = |p: &Path| {
        let p = p.to_string_lossy().replace('\\', "/");
        p.contains("/vault/src/") || p.contains("/service/src/vault/")
    };
    let mut offenders = Vec::new();
    for krate in std::fs::read_dir(native_root()).unwrap() {
        let src = krate.unwrap().path().join("src");
        if !src.is_dir() {
            continue;
        }
        let mut sources = Vec::new();
        rust_sources(&src, &mut sources);
        for path in sources {
            let text = std::fs::read_to_string(&path).unwrap();
            if production(&text).contains("expose_secret(") && !allowed(&path) {
                offenders.push(path);
            }
        }
    }
    assert_eq!(offenders, Vec::<PathBuf>::new());
    // 阳性对照：同样的判定对一条在别处的路径给出「不许」。
    assert!(!allowed(Path::new("R:/x/native/http/src/rest.rs")));
    assert!(allowed(Path::new("R:/x/native/service/src/vault/items.rs")));
}
