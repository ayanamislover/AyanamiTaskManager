//! 加密密钥库的本机存储（ADR-020 §2；规格 docs/secrets-vault.md §3.1～§3.2、§4.4、§5.1 `LOCAL`、§6.1；WI-01）。
//!
//! - 条目的新建、修改、删除：旧值进历史，版本号全库只增，上限与同名，用户路由的乐观并发；
//! - keyring 的两步（先落盘、再由库事务激活）；LK 轮换一个事务完成，失败整体回滚，重试换新版本号；
//! - DPAPI 不可用、keyring 解不开、库引用的 LK 不在 keyring 里：整个密钥库不可用，什么都不写；
//! - Agent 碰每个入口都是 `USER_AUTHORIZATION_REQUIRED`，什么都不写；
//! - 每个写事务末尾的 I6 / E7 检查会拦下违反者（阳性对照）。
//!
//! DPAPI 用假的（异或）：真实 DPAPI 的往返在 `atm-runtime` 的接线用例里，带测试专用的用途。

mod support;

use atm_domain::error::{DomainError, ErrorCode};
use atm_service::vault::Vault;
use atm_service::vault::hooks::SyncHooks;
use atm_service::vault::items::{ItemPatch, NewItem};
use atm_vault::keyfile::{KeyringFile, Sealer};
use atm_vault::limits::{ENV_MAX, ITEMS_LOCAL_MAX, NOTE_MAX};
use atm_vault::local::{Kind, Sealed, open_item};
use atm_vault::secret::{SecretBytes, SecretText};
use rusqlite::Transaction;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use support::*;

/// 假 DPAPI：前缀加逐字节异或。`broken` 置位后一律失败。
#[derive(Clone, Default)]
pub struct Fake {
    pub mask: u8,
    pub broken: Arc<AtomicBool>,
}

impl Sealer for Fake {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        if self.broken.load(Ordering::SeqCst) {
            return None;
        }
        let mut out = b"FAKE".to_vec();
        out.extend(data.iter().map(|b| b ^ (0x5a ^ self.mask)));
        Some(out)
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        if self.broken.load(Ordering::SeqCst) {
            return None;
        }
        let body = sealed.strip_prefix(b"FAKE")?;
        Some(body.iter().map(|b| b ^ (0x5a ^ self.mask)).collect())
    }
}

/// 记下 E2 的调用；`fail_rotate` 时让轮换事务失败。
#[derive(Default)]
struct Recorder {
    rotations: Mutex<Vec<(u32, u32)>>,
    fail_rotate: AtomicBool,
}

impl SyncHooks for Recorder {
    fn sync_on_lk_rotate(
        &self,
        _: &Transaction<'_>,
        old: u32,
        new: u32,
    ) -> Result<(), DomainError> {
        if self.fail_rotate.load(Ordering::SeqCst) {
            return Err(DomainError::new(ErrorCode::INTERNAL_ERROR, "injected"));
        }
        self.rotations.lock().unwrap().push((old, new));
        Ok(())
    }
}

/// 假剪贴板：记下放上去的；`refuse` 时放不上去。
#[derive(Default)]
struct Board {
    put: Mutex<Vec<Vec<u8>>>,
    refuse: bool,
}

impl atm_vault::clipboard::SecretClipboard for Board {
    fn put(&self, text: &SecretBytes) -> bool {
        self.put.lock().unwrap().push(text.expose_secret().to_vec());
        !self.refuse
    }
}

fn vault_dir(dir: &Path) -> PathBuf {
    dir.join("vault")
}

fn vault_world(name: &str) -> World {
    world_built(name, None, None, |svc, dir| {
        svc.with_vault(Vault::open(&vault_dir(dir), Box::new(Fake::default())))
    })
}

fn hooked_world(name: &str, hooks: Arc<Recorder>) -> World {
    world_built(name, None, None, move |svc, dir| {
        svc.with_vault(Vault::open_with_hooks(
            &vault_dir(dir),
            Box::new(Fake::default()),
            hooks,
        ))
    })
}

fn new_item(name: &str, value: &[u8], note: &str) -> NewItem {
    NewItem {
        name: name.to_owned(),
        kind: Kind::Env,
        value: SecretBytes::new(value.to_vec()),
        note: SecretText::copy_from(note),
        sync: false,
        group: String::new(),
    }
}

fn q<T: rusqlite::types::FromSql + Send + 'static>(w: &World, sql: &str) -> T {
    let sql = sql.to_owned();
    w.svc
        .store()
        .read(move |tx| tx.query_row(&sql, [], |r| r.get(0)))
        .unwrap()
}

fn qs(w: &World, sql: &str) -> Vec<String> {
    let sql = sql.to_owned();
    w.svc
        .store()
        .read(move |tx| {
            tx.prepare(&sql)?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap()
}

/// 用 keyring 文件独立解开库里的一行（不经服务），返回（值，备注）。
fn open_row(w: &World, table: &str, id: &str) -> Result<(Vec<u8>, String), String> {
    let keyring = KeyringFile::new(&vault_dir(&w.dir), Box::new(Fake::default()))
        .load()
        .unwrap()
        .unwrap();
    let item_col = if table == "vault_items" {
        "id"
    } else {
        "item_id"
    };
    let sql = format!("SELECT {item_col}, kind, lk_ver, nonce, cipher FROM {table} WHERE id = ?1");
    let id = id.to_owned();
    let (item_id, kind, lk_ver, nonce, cipher): (String, String, u32, Vec<u8>, Vec<u8>) = w
        .svc
        .store()
        .read(move |tx| {
            tx.query_row(&sql, [&id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
        })
        .unwrap();
    let lk = keyring.lk(lk_ver).ok_or("lk missing")?;
    let plain = open_item(
        lk,
        &item_id,
        lk_ver,
        Kind::parse(&kind).unwrap(),
        &Sealed { nonce, cipher },
    )
    .map_err(|e| e.to_string())?;
    Ok((
        plain.value.expose_secret().to_vec(),
        plain.note.expose_secret().to_owned(),
    ))
}

fn code(e: DomainError) -> ErrorCode {
    e.code
}

#[test]
fn the_first_write_lands_the_key_then_activates_it() {
    let w = vault_world("vault-first-write");
    let keyring = vault_dir(&w.dir).join("keyring.dpapi");
    assert!(!keyring.exists(), "opening the vault writes nothing");
    assert!(w.svc.vault_list_items(&user()).unwrap().is_empty());
    assert!(!keyring.exists(), "a read writes nothing");
    let a = w
        .svc
        .vault_create_item(&user(), new_item("DEPLOY_TOKEN", b"tok-1", "first"))
        .unwrap();
    assert!(keyring.exists());
    assert_eq!(q::<u32>(&w, "SELECT lk_active FROM vault_local"), 1);
    assert_eq!(
        open_row(&w, "vault_items", &a.id).unwrap(),
        (b"tok-1".to_vec(), "first".to_owned())
    );
    let list = w.svc.vault_list_items(&user()).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["name"], "DEPLOY_TOKEN");
    assert_eq!(list[0]["state"], "LOCAL");
    assert_eq!(list[0]["size"], 5);
    assert_eq!(list[0]["version"], a.version);
    assert!(!list[0].to_string().contains("tok-1"));
    // E7：阶段 A 只写 LOCAL 与 NULL。
    assert_eq!(
        qs(
            &w,
            "SELECT mode || '|' || ifnull(vrev, 'NULL') FROM vault_items"
        ),
        vec!["LOCAL|NULL"]
    );
}

/// §3.2：keyring 里有、库没引用的 LK（上次激活前崩溃留下的）不沿用；初始化取下一个版本号。
#[test]
fn an_unreferenced_key_from_a_crashed_activation_is_not_reused() {
    let w = world_built("vault-crashed-init", None, None, |svc, dir| {
        let mut k = atm_vault::keyring::Keyring::empty();
        k.add_lk(atm_vault::secret::Key32::from_bytes([9; 32]));
        KeyringFile::new(&vault_dir(dir), Box::new(Fake::default()))
            .save(&k)
            .unwrap();
        svc.with_vault(Vault::open(&vault_dir(dir), Box::new(Fake::default())))
    });
    w.svc
        .vault_create_item(&user(), new_item("A", b"v", ""))
        .unwrap();
    assert_eq!(q::<u32>(&w, "SELECT lk_active FROM vault_local"), 2);
}

#[test]
fn updates_and_deletes_keep_the_old_value_in_history() {
    let w = vault_world("vault-history");
    let a = w
        .svc
        .vault_create_item(&user(), new_item("API_KEY", b"old-value", "note-1"))
        .unwrap();
    // 只改备注：值不变，旧的一份进历史。
    let b = w
        .svc
        .vault_update_item(
            &user(),
            &a.id,
            ItemPatch {
                version: a.version,
                note: Some(SecretText::copy_from("note-2")),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(b.version > a.version);
    assert_eq!(
        open_row(&w, "vault_items", &a.id).unwrap(),
        (b"old-value".to_vec(), "note-2".into())
    );
    // 改值与名字。
    let c = w
        .svc
        .vault_update_item(
            &user(),
            &a.id,
            ItemPatch {
                version: b.version,
                name: Some("API_KEY_V2".into()),
                value: Some(SecretBytes::new(b"new-value".to_vec())),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        open_row(&w, "vault_items", &a.id).unwrap(),
        (b"new-value".to_vec(), "note-2".into())
    );
    // 拿旧版本号的请求被拒，什么都不改。
    let stale = w.svc.vault_update_item(
        &user(),
        &a.id,
        ItemPatch {
            version: b.version,
            value: Some(SecretBytes::new(b"x".to_vec())),
            ..Default::default()
        },
    );
    assert_eq!(code(stale.unwrap_err()), ErrorCode::VERSION_CONFLICT);
    assert_eq!(
        code(
            w.svc
                .vault_delete_item(&user(), &a.id, b.version)
                .unwrap_err()
        ),
        ErrorCode::VERSION_CONFLICT
    );
    w.svc.vault_delete_item(&user(), &a.id, c.version).unwrap();
    assert!(w.svc.vault_list_items(&user()).unwrap().is_empty());
    let history = w.svc.vault_item_history(&user(), &a.id).unwrap();
    let reasons: Vec<&str> = history
        .iter()
        .map(|h| h["reason"].as_str().unwrap())
        .collect();
    assert_eq!(reasons, vec!["DELETED", "OVERWRITTEN", "OVERWRITTEN"]);
    assert!(
        history
            .iter()
            .all(|h| h["vrev"].is_null() && h["sourceSite"].is_null())
    );
    let hids: Vec<String> = history
        .iter()
        .map(|h| h["historyId"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        open_row(&w, "vault_item_history", &hids[0]).unwrap().0,
        b"new-value"
    );
    assert_eq!(
        open_row(&w, "vault_item_history", &hids[2]).unwrap(),
        (b"old-value".to_vec(), "note-1".into())
    );
    // 删除后重建同名条目：版本号比删除前的任何值都大（version_seq 全库只增）。
    let d = w
        .svc
        .vault_create_item(&user(), new_item("API_KEY_V2", b"again", ""))
        .unwrap();
    assert!(d.version > c.version);
    assert_eq!(
        code(
            w.svc
                .vault_delete_item(&user(), &a.id, c.version)
                .unwrap_err()
        ),
        ErrorCode::NOT_FOUND
    );
    // 成功的与被拒绝的都有使用记录（§6.14；评审 r1 P2-01）：拒绝的只有动作、条目 ID 与错误码。
    let actions = qs(
        &w,
        "SELECT action || ' ' || result || ' ' || item_ids_json FROM vault_audit ORDER BY rowid",
    );
    let a_ids = format!("[\"{}\"]", a.id);
    assert_eq!(
        actions,
        vec![
            format!("ITEM_CREATE OK {a_ids}"),
            format!("ITEM_UPDATE OK {a_ids}"),
            format!("ITEM_UPDATE OK {a_ids}"),
            format!("ITEM_UPDATE REFUSED:VERSION_CONFLICT {a_ids}"),
            format!("ITEM_DELETE REFUSED:VERSION_CONFLICT {a_ids}"),
            format!("ITEM_DELETE OK {a_ids}"),
            format!("ITEM_CREATE OK [\"{}\"]", d.id),
            format!("ITEM_DELETE REFUSED:NOT_FOUND {a_ids}"),
        ]
    );
}

/// 阳性对照：可用时，同一组不合格写入各留一条 `REFUSED:` 记录（不可用时的「什么都不写」才有意义）。
#[test]
fn invalid_writes_are_recorded_while_the_vault_is_available() {
    let w = vault_world("vault-invalid-recorded");
    let n = invalid_writes(&w.svc, "01JFZ8M2Q4G7R5T6Y8V9W0X1V1").len() as i64;
    assert_eq!(
        q::<i64>(
            &w,
            "SELECT count(*) FROM vault_audit WHERE result LIKE 'REFUSED:%'"
        ),
        n
    );
}

#[test]
fn limits_and_names_are_checked_before_anything_is_written() {
    let w = vault_world("vault-limits");
    let refused = |item: NewItem| code(w.svc.vault_create_item(&user(), item).unwrap_err());
    assert_eq!(
        refused(new_item("bad name", b"v", "")),
        ErrorCode::INVALID_ARGUMENT
    );
    assert_eq!(refused(new_item("", b"v", "")), ErrorCode::INVALID_ARGUMENT);
    assert_eq!(
        refused(new_item(&"N".repeat(129), b"v", "")),
        ErrorCode::INVALID_ARGUMENT
    );
    assert_eq!(
        refused(new_item("A", b"has\0nul", "")),
        ErrorCode::VAULT_ITEM_TOO_LARGE
    );
    assert_eq!(
        refused(new_item("A", &[0xff, 0xfe], "")),
        ErrorCode::VAULT_ITEM_TOO_LARGE
    );
    assert_eq!(
        refused(new_item("A", &vec![b'x'; ENV_MAX + 1], "")),
        ErrorCode::VAULT_ITEM_TOO_LARGE
    );
    assert_eq!(
        refused(new_item("A", b"v", &"n".repeat(NOTE_MAX + 1))),
        ErrorCode::VAULT_ITEM_TOO_LARGE
    );
    let mut synced = new_item("A", b"v", "");
    synced.sync = true;
    assert_eq!(refused(synced), ErrorCode::INVALID_ARGUMENT);
    assert!(
        !vault_dir(&w.dir).join("keyring.dpapi").exists(),
        "refused before any side effect"
    );
    assert_eq!(q::<i64>(&w, "SELECT count(*) FROM vault_local"), 0);
    // 边界值可以；`file` 值不是 UTF-8 时 binary = 1。
    w.svc
        .vault_create_item(
            &user(),
            new_item(
                &"N".repeat(128),
                &vec![b'x'; ENV_MAX],
                &"n".repeat(NOTE_MAX),
            ),
        )
        .unwrap();
    let mut file = new_item("signing.jks", &[0xff, 0x00, 0x01], "");
    file.kind = Kind::File;
    w.svc.vault_create_item(&user(), file).unwrap();
    assert_eq!(
        q::<i64>(
            &w,
            "SELECT binary FROM vault_items WHERE name = 'signing.jks'"
        ),
        1
    );
    // 同名。
    assert_eq!(
        refused(new_item("signing.jks", b"v", "")),
        ErrorCode::VAULT_NAME_TAKEN
    );
    let e = w
        .svc
        .vault_create_item(&user(), new_item("signing.jks", b"v", ""))
        .unwrap_err();
    assert_eq!(e.details["item"], "signing.jks");
}

#[test]
fn the_item_count_is_capped() {
    let w = vault_world("vault-full");
    let first = w
        .svc
        .vault_create_item(&user(), new_item("A0", b"v", ""))
        .unwrap();
    // 其余的行直接写进库（复制第一行的密文，换 ID）：只量条目数的上限。
    w.svc
        .store()
        .write(move |tx| {
            for i in 1..ITEMS_LOCAL_MAX {
                tx.execute(
                    "INSERT INTO vault_items (id, name, kind, size, binary, mode, lk_ver, nonce, cipher, version, created_at, updated_at)
                     SELECT ?1, ?2, kind, size, binary, mode, lk_ver, nonce, cipher, version, created_at, updated_at
                     FROM vault_items WHERE id = ?3",
                    rusqlite::params![format!("X{i:05}"), format!("A{i}"), first.id],
                )?;
            }
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
    let e = w
        .svc
        .vault_create_item(&user(), new_item("ONE_MORE", b"v", ""))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::VAULT_ITEMS_FULL);
    assert_eq!(
        q::<i64>(&w, "SELECT count(*) FROM vault_items"),
        ITEMS_LOCAL_MAX as i64
    );
}

#[test]
fn rotating_the_local_key_reencrypts_everything_in_one_transaction() {
    let hooks = Arc::new(Recorder::default());
    let w = hooked_world("vault-rotate", hooks.clone());
    let a = w
        .svc
        .vault_create_item(&user(), new_item("A", b"value-a", "na"))
        .unwrap();
    w.svc
        .vault_update_item(
            &user(),
            &a.id,
            ItemPatch {
                version: a.version,
                value: Some(SecretBytes::new(b"value-a2".to_vec())),
                ..Default::default()
            },
        )
        .unwrap();
    let b = w
        .svc
        .vault_create_item(&user(), new_item("B", b"value-b", ""))
        .unwrap();
    w.svc.vault_delete_item(&user(), &b.id, b.version).unwrap();
    let before_versions = qs(
        &w,
        "SELECT id || ':' || version FROM vault_items ORDER BY id",
    );
    let old_cipher = qs(&w, "SELECT hex(cipher) FROM vault_items ORDER BY id");

    assert_eq!(w.svc.vault_rotate_lk(&user()).unwrap(), 2);
    assert_eq!(q::<u32>(&w, "SELECT lk_active FROM vault_local"), 2);
    assert_eq!(
        q::<i64>(&w, "SELECT count(*) FROM vault_items WHERE lk_ver <> 2"),
        0
    );
    assert_eq!(
        q::<i64>(
            &w,
            "SELECT count(*) FROM vault_item_history WHERE lk_ver <> 2"
        ),
        0
    );
    assert_ne!(
        qs(&w, "SELECT hex(cipher) FROM vault_items ORDER BY id"),
        old_cipher
    );
    assert_eq!(
        open_row(&w, "vault_items", &a.id).unwrap(),
        (b"value-a2".to_vec(), "na".into())
    );
    for hid in qs(&w, "SELECT id FROM vault_item_history") {
        open_row(&w, "vault_item_history", &hid).unwrap();
    }
    // 轮换不改用户看得到的内容：版本号不动。
    assert_eq!(
        qs(
            &w,
            "SELECT id || ':' || version FROM vault_items ORDER BY id"
        ),
        before_versions
    );
    // keyring 保留全部版本（恢复旧备份要用旧 LK）。
    let keyring = KeyringFile::new(&vault_dir(&w.dir), Box::new(Fake::default()))
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(keyring.lk_versions(), vec![1, 2]);
    // E2 在同一事务里被调用（WI-11 在这里重做 LK 的恢复封装）。
    assert_eq!(*hooks.rotations.lock().unwrap(), vec![(1, 2)]);
    assert_eq!(
        qs(
            &w,
            "SELECT action FROM vault_audit ORDER BY rowid DESC LIMIT 1"
        ),
        vec!["LK_ROTATE"]
    );
    // 轮换之后照常写。
    w.svc
        .vault_create_item(&user(), new_item("C", b"value-c", ""))
        .unwrap();
    assert_eq!(
        q::<i64>(&w, "SELECT count(*) FROM vault_items WHERE lk_ver <> 2"),
        0
    );
}

/// §4.4：轮换事务里任何一步失败，整体回滚，库仍全部是旧版本；keyring 留下一把不被引用的；重试换新版本号。
#[test]
fn a_failed_rotation_rolls_back_and_a_retry_takes_a_new_version() {
    let hooks = Arc::new(Recorder::default());
    let w = hooked_world("vault-rotate-fail", hooks.clone());
    let a = w
        .svc
        .vault_create_item(&user(), new_item("A", b"value-a", ""))
        .unwrap();
    let before = qs(
        &w,
        "SELECT hex(nonce) || hex(cipher) || lk_ver FROM vault_items",
    );
    hooks.fail_rotate.store(true, Ordering::SeqCst);
    assert!(w.svc.vault_rotate_lk(&user()).is_err());
    assert_eq!(q::<u32>(&w, "SELECT lk_active FROM vault_local"), 1);
    assert_eq!(
        qs(
            &w,
            "SELECT hex(nonce) || hex(cipher) || lk_ver FROM vault_items"
        ),
        before
    );
    assert_eq!(
        qs(&w, "SELECT action FROM vault_audit"),
        vec!["ITEM_CREATE"]
    );
    let keyring = KeyringFile::new(&vault_dir(&w.dir), Box::new(Fake::default()))
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(
        keyring.lk_versions(),
        vec![1, 2],
        "the new key was written first"
    );
    hooks.fail_rotate.store(false, Ordering::SeqCst);
    assert_eq!(w.svc.vault_rotate_lk(&user()).unwrap(), 3);
    assert_eq!(open_row(&w, "vault_items", &a.id).unwrap().0, b"value-a");
}

fn every_entry(w: &World, p: &atm_domain::principal::Principal) -> Vec<(&'static str, ErrorCode)> {
    every_entry_of(&w.svc, p)
}

/// 密钥库的每个业务入口（状态接口除外：它用来报告不可用）。
fn every_entry_of(
    s: &atm_service::write::Service,
    p: &atm_domain::principal::Principal,
) -> Vec<(&'static str, ErrorCode)> {
    vec![
        (
            "create",
            code(s.vault_create_item(p, new_item("A", b"v", "")).unwrap_err()),
        ),
        (
            "update",
            code(
                s.vault_update_item(
                    p,
                    "X",
                    ItemPatch {
                        version: 1,
                        ..Default::default()
                    },
                )
                .unwrap_err(),
            ),
        ),
        ("delete", code(s.vault_delete_item(p, "X", 1).unwrap_err())),
        ("reveal", code(s.vault_reveal_item(p, "X").unwrap_err())),
        (
            "copy",
            code(s.vault_copy_item(p, "X", &Board::default()).unwrap_err()),
        ),
        ("list", code(s.vault_list_items(p).unwrap_err())),
        ("history", code(s.vault_item_history(p, "X").unwrap_err())),
        ("rotate", code(s.vault_rotate_lk(p).unwrap_err())),
        ("deleted", code(s.vault_deleted_items(p).unwrap_err())),
        (
            "restore",
            code(
                s.vault_restore_history(
                    p,
                    "01JFZ8M2Q4G7R5T6Y8V9W0X1V1",
                    "01JFZ8M2Q4G7R5T6Y8V9W0X1V2",
                    atm_service::vault::restore::RestoreWhen::Absent,
                )
                .unwrap_err(),
            ),
        ),
        ("audit", code(s.vault_audit(p, None).unwrap_err())),
    ]
}

/// 参数不合格的写入（名字、备注、值、同步标记、修改的名字与备注）。这些校验可能先于可用性检查失败；不可用时
/// 也一律不写库（评审 r2 P1-01）。返回每一次的错误码（不可用时是哪个码都行，要紧的是什么都没写）。
fn invalid_writes(s: &atm_service::write::Service, id: &str) -> Vec<ErrorCode> {
    let p = user();
    let mut synced = new_item("A", b"v", "");
    synced.sync = true;
    let mut out: Vec<ErrorCode> = [
        new_item("bad name", b"v", ""),
        new_item("A", b"v", &"n".repeat(NOTE_MAX + 1)),
        new_item("A", &vec![b'x'; ENV_MAX + 1], ""),
        new_item("A", b"has\0nul", ""),
        synced,
    ]
    .into_iter()
    .map(|item| code(s.vault_create_item(&p, item).unwrap_err()))
    .collect();
    for patch in [
        ItemPatch {
            version: 1,
            name: Some("bad name".into()),
            ..Default::default()
        },
        ItemPatch {
            version: 1,
            note: Some(SecretText::copy_from(&"n".repeat(NOTE_MAX + 1))),
            ..Default::default()
        },
        ItemPatch {
            version: 1,
            value: Some(SecretBytes::new(vec![b'x'; ENV_MAX + 1])),
            ..Default::default()
        },
    ] {
        out.push(code(s.vault_update_item(&p, id, patch).unwrap_err()));
    }
    out.push(code(s.vault_delete_item(&p, "not-an-id", 1).unwrap_err()));
    out
}

/// 密钥库全部表（`vault_*`）的内容快照：逐表、逐行、全部列，按全部列排序（评审 r3 P3-01：「库不变」比的是
/// 内容，不只是总行数——原行被改、等量替换、跨表数量抵消都会被看出来）。
fn vault_rows(w: &World) -> Vec<(String, Vec<String>)> {
    w.svc
        .store()
        .read(|tx| {
            let tables: Vec<String> = tx
                .prepare(
                    "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'vault\\_%' ESCAPE '\\'
                     ORDER BY name",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut out = Vec::new();
            for table in tables {
                let mut st = tx.prepare(&format!("SELECT * FROM \"{table}\""))?;
                let n = st.column_count();
                let mut rows = st
                    .query_map([], |r| {
                        (0..n)
                            .map(|i| r.get_ref(i).map(|v| format!("{v:?}")))
                            .collect::<rusqlite::Result<Vec<_>>>()
                            .map(|cols| cols.join("|"))
                    })?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                rows.sort();
                out.push((table, rows));
            }
            Ok::<_, rusqlite::Error>(out)
        })
        .unwrap()
}

/// 快照里每张表都是空的。
fn all_empty(snapshot: &[(String, Vec<String>)]) -> bool {
    !snapshot.is_empty() && snapshot.iter().all(|(_, rows)| rows.is_empty())
}

/// DPAPI 不可用时整个密钥库不可用：每个入口都是 `VAULT_UNAVAILABLE`，库与磁盘都不变（绝不退回明文）。
#[test]
fn without_dpapi_the_whole_vault_is_unavailable() {
    let broken = Fake::default();
    broken.broken.store(true, Ordering::SeqCst);
    let w = world_built("vault-no-dpapi", None, None, move |svc, dir| {
        svc.with_vault(Vault::open(&vault_dir(dir), Box::new(broken)))
    });
    for (entry, c) in every_entry(&w, &user()) {
        assert_eq!(c, ErrorCode::VAULT_UNAVAILABLE, "{entry}");
    }
    invalid_writes(&w.svc, "01JFZ8M2Q4G7R5T6Y8V9W0X1V1");
    let e = w.svc.vault_list_items(&user()).unwrap_err();
    assert_eq!(e.reason, Some("VAULT_DPAPI_UNAVAILABLE"));
    assert!(e.details.is_empty(), "{:?}", e.details);
    assert!(all_empty(&vault_rows(&w)), "{:?}", vault_rows(&w));
    assert!(!vault_dir(&w.dir).exists());
    assert!(w.svc.vault_unavailable().is_some());

    // 没接上密钥库（不是 Windows、宿主没配）也一样。
    let bare = world("vault-not-configured");
    for (entry, c) in every_entry(&bare, &user()) {
        assert_eq!(c, ErrorCode::VAULT_UNAVAILABLE, "{entry}");
    }
    invalid_writes(&bare.svc, "01JFZ8M2Q4G7R5T6Y8V9W0X1V1");
    assert!(all_empty(&vault_rows(&bare)), "{:?}", vault_rows(&bare));
}

/// keyring 在、但这个 Windows 账户解不开（另一个用户的 DPAPI），或库引用的 LK 不在 keyring 里：同样不可用，
/// 库里的密文与 keyring 文件都不动（不覆盖成一把新钥匙）。
#[test]
fn a_keyring_that_does_not_open_or_lacks_the_active_key_makes_the_vault_unavailable() {
    let w = vault_world("vault-unsealable");
    let a = w
        .svc
        .vault_create_item(&user(), new_item("A", b"value-a", ""))
        .unwrap();
    let keyring = vault_dir(&w.dir).join("keyring.dpapi");
    let sealed = std::fs::read(&keyring).unwrap();
    let rows = vault_rows(&w);
    let reopen = |sealer: Fake| {
        // 同一个库，换一个 Vault（相当于宿主重启）。
        let store = atm_store::Store::open(&w.dir.join("atm.sqlite"), atm_store::Config::default())
            .unwrap();
        atm_service::write::Service::new(store)
            .with_vault(Vault::open(&vault_dir(&w.dir), Box::new(sealer)))
    };
    let other_user = reopen(Fake {
        mask: 0x33,
        ..Fake::default()
    });
    let e = other_user.vault_list_items(&user()).unwrap_err();
    assert_eq!(e.code, ErrorCode::VAULT_UNAVAILABLE);
    assert!(
        matches!(
            e.reason,
            Some("VAULT_KEYRING_UNSEALABLE" | "VAULT_KEYRING_CORRUPT")
        ),
        "{:?}",
        e.reason
    );
    assert_eq!(
        code(
            other_user
                .vault_create_item(&user(), new_item("B", b"v", ""))
                .unwrap_err()
        ),
        ErrorCode::VAULT_UNAVAILABLE
    );
    // 每个入口（含轮换）都不可用；keyring 文件一个字节都不变（评审 r1 P1-01：轮换不先落盘一把新钥匙）。
    for (entry, c) in every_entry_of(&other_user, &user()) {
        assert_eq!(c, ErrorCode::VAULT_UNAVAILABLE, "{entry}");
    }
    invalid_writes(&other_user, &a.id);
    drop(other_user);
    assert_eq!(std::fs::read(&keyring).unwrap(), sealed);
    assert_eq!(vault_rows(&w), rows);

    // keyring 没了（换了数据目录、被删）：库还引用 LK 1。
    std::fs::remove_file(&keyring).unwrap();
    let missing = reopen(Fake::default());
    let e = missing.vault_list_items(&user()).unwrap_err();
    assert_eq!(
        (e.code, e.reason),
        (ErrorCode::VAULT_UNAVAILABLE, Some("VAULT_KEY_MISSING"))
    );
    let e = missing
        .vault_update_item(
            &user(),
            &a.id,
            ItemPatch {
                version: a.version,
                ..Default::default()
            },
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::VAULT_UNAVAILABLE);
    assert_eq!(
        code(
            missing
                .vault_create_item(&user(), new_item("B", b"v", ""))
                .unwrap_err()
        ),
        ErrorCode::VAULT_UNAVAILABLE
    );
    // 轮换也不可用，而且不落盘：keyring 丢了时，先落盘的新钥匙会拿到库里正在用的版本号 1（评审 r1 P1-01）。
    for (entry, c) in every_entry_of(&missing, &user()) {
        assert_eq!(c, ErrorCode::VAULT_UNAVAILABLE, "{entry}");
    }
    invalid_writes(&missing, &a.id);
    assert!(!keyring.exists(), "a rotation wrote a new keyring");
    drop(missing);
    assert_eq!(vault_rows(&w), rows);
}

#[test]
fn an_agent_reaches_no_user_entry_and_changes_nothing() {
    let w = vault_world("vault-agent");
    w.svc
        .vault_create_item(&user(), new_item("A", b"v", ""))
        .unwrap();
    let rows = vault_rows(&w);
    for (entry, c) in every_entry(&w, &agent()) {
        assert_eq!(c, ErrorCode::USER_AUTHORIZATION_REQUIRED, "{entry}");
    }
    assert_eq!(vault_rows(&w), rows);
}

/// 每个写事务末尾的 I6 / E7 检查（阳性对照：把违反者直接写进库，下一次写入被拦下并回滚）。
#[test]
fn the_invariant_check_stops_a_write_on_a_broken_database() {
    for (name, corrupt, which) in [
        ("i6", "UPDATE vault_items SET lk_ver = 9", "I6"),
        ("e7-mode", "UPDATE vault_items SET mode = 'DETACHED'", "E7"),
        // S1（上云，ATM-D-797）：SYNCED 却没有对应的同步行；同步行说删了、条目却还在。
        (
            "s1-synced",
            "UPDATE vault_items SET mode = 'SYNCED', vrev = '0000000000010000-0001'",
            "S1",
        ),
        (
            "s1-tomb",
            "INSERT INTO vault_sync (item_id, vrev, deleted, pending, updated_at)
             SELECT id, '0000000000010000-0001', 1, 0, created_at FROM vault_items",
            "S1",
        ),
        (
            "e7-history",
            "INSERT INTO vault_item_history (id, item_id, name, kind, reason, lk_ver, nonce, cipher, bytes, created_at, expires_at)
             SELECT 'H', id, name, kind, 'REKEY', lk_ver, nonce, cipher, 1, created_at, created_at FROM vault_items",
            "E7",
        ),
    ] {
        let w = vault_world(&format!("vault-invariant-{name}"));
        w.svc.vault_create_item(&user(), new_item("A", b"v", "")).unwrap();
        let sql = corrupt.to_owned();
        w.svc.store().write(move |tx| tx.execute_batch(&sql)).unwrap();
        let before = vault_rows(&w);
        let e = w.svc.vault_create_item(&user(), new_item("B", b"v", "")).unwrap_err();
        assert_eq!((e.code, e.details["invariant"].as_str()), (ErrorCode::INTERNAL_ERROR, Some(which)), "{name}");
        assert_eq!(vault_rows(&w), before, "{name}: rolled back");
    }
}

/// 规格 §6.12：显示与复制先记使用记录；记录写不进去就不解密、不给值。
#[test]
fn reveal_and_copy_are_recorded_before_the_value_is_used() {
    let w = vault_world("vault-reveal");
    let p = user();
    let made = w
        .svc
        .vault_create_item(&p, new_item("A", "键-value".as_bytes(), "a note"))
        .unwrap();
    let shown = w.svc.vault_reveal_item(&p, &made.id).unwrap();
    assert_eq!(
        shown,
        serde_json::json!({ "value": "键-value", "revealSeconds": 30 })
    );
    let board = Board::default();
    let copied = w.svc.vault_copy_item(&p, &made.id, &board).unwrap();
    assert_eq!(copied, serde_json::json!({ "clearAfterSeconds": 30 }));
    assert_eq!(*board.put.lock().unwrap(), ["键-value".as_bytes()]);
    let audit = |w: &World| {
        qs(
            w,
            "SELECT action || ' ' || result || ' ' || item_ids_json FROM vault_audit ORDER BY rowid",
        )
    };
    let ids = format!("[\"{}\"]", made.id);
    assert_eq!(
        audit(&w),
        [
            format!("ITEM_CREATE OK {ids}"),
            format!("ITEM_REVEAL OK {ids}"),
            format!("ITEM_COPY OK {ids}"),
        ]
    );
    // 只更新「最近使用」，不推进版本：界面手里的 version 还能用来改、删。
    assert_eq!(
        q::<i64>(
            &w,
            "SELECT version FROM vault_items WHERE last_used_at IS NOT NULL"
        ),
        made.version
    );

    // 剪贴板放不上去。
    let refusing = Board {
        refuse: true,
        ..Default::default()
    };
    let e = w.svc.vault_copy_item(&p, &made.id, &refusing).unwrap_err();
    assert_eq!(e.code, ErrorCode::VAULT_CLIPBOARD_UNAVAILABLE);
    // 没复制成的那一条不说成功（评审 r1 R1-3）。
    assert_eq!(
        audit(&w).last().unwrap(),
        &format!("ITEM_COPY REFUSED:VAULT_CLIPBOARD_UNAVAILABLE {ids}")
    );
    // 不是文本：显示给 base64url，复制拒绝，剪贴板没碰。
    let binary = w
        .svc
        .vault_create_item(
            &p,
            NewItem {
                kind: Kind::File,
                ..new_item("der", &[0, 0xff, 3], "")
            },
        )
        .unwrap();
    assert_eq!(
        w.svc.vault_reveal_item(&p, &binary.id).unwrap(),
        serde_json::json!({ "valueBase64": "AP8D", "revealSeconds": 30 })
    );
    let untouched = Board::default();
    let e = w
        .svc
        .vault_copy_item(&p, &binary.id, &untouched)
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::INVALID_ARGUMENT);
    assert!(untouched.put.lock().unwrap().is_empty());
    assert_eq!(
        audit(&w).last().unwrap(),
        &format!("ITEM_COPY REFUSED:INVALID_ARGUMENT [\"{}\"]", binary.id)
    );

    // 没有这个条目：拒绝也留记录。
    let gone = "01JFZ8M2Q4G7R5T6Y8V9W0X1V1";
    let e = w.svc.vault_reveal_item(&p, gone).unwrap_err();
    assert_eq!(e.code, ErrorCode::NOT_FOUND);
    assert_eq!(
        audit(&w).last().unwrap(),
        &format!("ITEM_REVEAL REFUSED:NOT_FOUND [\"{gone}\"]")
    );

    // 使用记录写不进去：两条路都拒绝，值没有出来，「最近使用」也一起回滚。
    w.svc
        .store()
        .write(|tx| {
            tx.execute_batch(
                "UPDATE vault_items SET last_used_at = NULL;
                 CREATE TRIGGER no_audit BEFORE INSERT ON vault_audit
                 BEGIN SELECT RAISE(ABORT, 'full'); END;",
            )
        })
        .unwrap();
    let e = w.svc.vault_reveal_item(&p, &made.id).unwrap_err();
    assert_eq!(e.code, ErrorCode::VAULT_AUDIT_UNAVAILABLE);
    let e = w.svc.vault_copy_item(&p, &made.id, &untouched).unwrap_err();
    assert_eq!(e.code, ErrorCode::VAULT_AUDIT_UNAVAILABLE);
    assert!(untouched.put.lock().unwrap().is_empty());
    assert_eq!(
        q::<i64>(
            &w,
            "SELECT count(*) FROM vault_items WHERE last_used_at IS NOT NULL"
        ),
        0
    );
}
