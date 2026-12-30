//! 数据根的位置与钉住在 macOS 上的行为（Windows 的在 `late_links.rs`、`chain.rs`、`pin.rs`）。

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::backup::{attachments_lock, create_backup, verify_backup};
use crate::chain::{ChainError, Pinned, pin_inside};
use crate::{Config, Store, pin};

/// 真实路径：仓库或临时目录可能在链接后面（macOS 的 `/tmp`、`/var`）。
fn base(name: &str) -> PathBuf {
    let d = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"))
        .join("store-unit")
        .join(format!("posix-{name}"));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::canonicalize(d).unwrap()
}

/// `real/N` 里的一个库，经链接 `alias → real` 打开。
fn through_a_link(b: &Path) -> (Store, PathBuf, PathBuf) {
    let (real, alias) = (b.join("real"), b.join("alias"));
    fs::create_dir_all(real.join("N")).unwrap();
    symlink(&real, &alias).unwrap();
    let store = Store::open(&alias.join("N").join("atm.sqlite"), Config::default()).unwrap();
    (store, real.join("N"), alias.join("N"))
}

fn give_it_an_identity(store: &Store) {
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO app_meta (singleton, schema_version, data_root_id, generation, instance_epoch, scope_gen_counter, created_at, updated_at)
                 VALUES (1, 1, 'ROOT', 'G', 'E', 0, 't', 't')",
                [],
            )
        })
        .unwrap();
}

/// 数据根下的位置换算到它的真实位置，不管写法经过哪条链接、中间有没有 `..`；别处的原样返回。
#[test]
fn a_place_under_the_data_root_is_recognised_however_it_is_spelled() {
    let b = base("rebase");
    let (store, real, alias) = through_a_link(&b);
    fs::create_dir_all(real.join("exports")).unwrap();
    let second = b.join("second");
    symlink(&real, &second).unwrap();
    let to = |p: PathBuf| store.rebase(&p).unwrap();
    let want = real.join("backups");
    assert_eq!(to(alias.join("backups")), want);
    assert_eq!(to(real.join("backups")), want);
    assert_eq!(to(second.join("backups")), want);
    // `..` 留给系统解：前一段若是链接，按字面消去会落到别处。
    let dotted = to(alias.join("exports").join("..").join("backups"));
    assert_eq!(dotted, real.join("exports/../backups"));
    assert_eq!(
        to(alias.join("backups").join(".creating").join("x")),
        want.join(".creating/x")
    );
    assert_eq!(to(alias.clone()), real);
    for outside in [
        b.join("real").join("N2"),
        b.join("elsewhere"),
        b.join("real"),
    ] {
        assert_eq!(to(outside.clone()), outside);
    }
    #[cfg(target_os = "macos")]
    {
        let shouted = PathBuf::from(real.display().to_string().to_uppercase());
        // 不分大小写的卷上是同一个目录；分大小写的卷上不存在，原样返回。
        let same = shouted.is_dir();
        let given = shouted.join("backups");
        assert_eq!(to(given.clone()), if same { want } else { given });
    }
    assert!(store.rebase(Path::new("")).is_err());
    drop(store);
    fs::remove_dir_all(&b).unwrap();
}

/// 打开之后，数据根以上的链接换了方向：备份仍写进打开时的那个数据根，别处一个字节都不变。
#[test]
fn a_backup_stays_in_the_root_that_was_opened() {
    let b = base("backup");
    let (store, real, alias) = through_a_link(&b);
    give_it_an_identity(&store);
    let foreign = b.join("foreign");
    fs::create_dir_all(foreign.join("N")).unwrap();
    let link = alias.parent().unwrap();
    fs::remove_file(link).unwrap();
    symlink(&foreign, link).unwrap();
    let info = create_backup(
        &store,
        &alias.join("backups"),
        "MANUAL",
        "2026-12-30T00:00:00.000Z",
    )
    .unwrap();
    assert!(real.join("backups").join(&info.id).is_dir());
    assert_eq!(fs::read_dir(foreign.join("N")).unwrap().count(), 0);
    verify_backup(&store, &info.id).unwrap();
    drop(store);
    fs::remove_dir_all(&b).unwrap();
}

/// 钉住数据根之后、打开连接之前链接换向：连接从钉住的真实位置打开。
#[test]
fn connections_open_in_the_root_that_was_pinned() {
    let b = base("open-window");
    let (store, real, alias) = through_a_link(&b);
    give_it_an_identity(&store);
    drop(store);
    let foreign = b.join("foreign");
    fs::create_dir_all(foreign.join("N")).unwrap();
    let db = alias.join("atm.sqlite");
    let (link, to) = (alias.parent().unwrap().to_path_buf(), foreign.clone());
    crate::engine::on_next_open_after_pin(&db, move || {
        fs::remove_file(&link).unwrap();
        symlink(&to, &link).unwrap();
    });
    let store = Store::open(&db, Config::default()).unwrap();
    let id: String = store
        .read(|tx| tx.query_row("SELECT data_root_id FROM app_meta", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(id, "ROOT");
    assert_eq!(store.real_path(), real.join("atm.sqlite"));
    assert_eq!(fs::read_dir(foreign.join("N")).unwrap().count(), 0);
    drop(store);
    fs::remove_dir_all(&b).unwrap();
}

/// 数据根被换成了别的目录（这里伪造身份）：在任何副作用之前拒绝。
#[test]
fn another_directory_under_the_same_name_is_refused() {
    let b = base("identity");
    let (mut store, real, alias) = through_a_link(&b);
    give_it_an_identity(&store);
    store.forge_root_identity();
    assert!(matches!(
        attachments_lock(&store, "posix_tests"),
        Err(crate::backup::BackupError::LinkedPath(_))
    ));
    let made = create_backup(&store, &alias.join("backups"), "MANUAL", "t");
    assert!(made.is_err());
    assert!(!real.join("backups").exists());
    drop(store);
    fs::remove_dir_all(&b).unwrap();
}

/// 数据根以上是链接照常；以下的任何一层是链接（含悬空的）都拒绝。
#[test]
fn links_below_the_root_are_refused_and_links_above_it_are_not() {
    let b = base("chain");
    let real = b.join("real");
    fs::create_dir_all(real.join("N").join("exports").join(".staging")).unwrap();
    let (moved, outside) = (b.join("moved"), b.join("outside"));
    fs::create_dir_all(&outside).unwrap();
    symlink(&real, &moved).unwrap();
    let n = moved.join("N");
    let guarded = pin_inside(&n, &[Path::new("exports/.staging")]).unwrap();
    assert_eq!(guarded.root(), real.join("N"));
    for (link, to) in [("artifacts", &outside), ("dangling", &b.join("gone"))] {
        symlink(to, real.join("N").join(link)).unwrap();
        match pin_inside(&n, &[Path::new(link)]) {
            Err(ChainError::Linked(p)) => assert_eq!(p, n.join(link)),
            other => panic!("{link}: {:?}", other.err()),
        }
    }
    fs::write(real.join("N").join("file"), b"x").unwrap();
    assert!(matches!(
        Pinned::open(&real.join("N").join("file")),
        Err(ChainError::NotADirectory(_))
    ));
    drop(guarded);
    fs::remove_dir_all(&b).unwrap();
}

/// 同一个目录经哪条路打开都是同一个身份，别的目录不是；新建从不沿用已有的名字。
#[test]
fn a_directory_has_one_identity_and_a_name_is_never_reused() {
    let b = base("pin");
    let (a, other, link) = (b.join("a"), b.join("other"), b.join("link"));
    fs::create_dir(&a).unwrap();
    fs::create_dir(&other).unwrap();
    symlink(&a, &link).unwrap();
    let id = |p: &Path| pin::open(p).unwrap().id();
    assert_eq!(id(&a), id(&link));
    assert_ne!(id(&a), id(&other));
    assert_eq!(pin::open(&link).unwrap().path(), a);
    fs::write(b.join("file"), b"x").unwrap();
    let outer = pin::open(&b).unwrap();
    for taken in ["a", "link", "file"] {
        let e = pin::create(&outer, OsStr::new(taken)).err();
        assert_eq!(
            e.map(|e| e.kind()),
            Some(std::io::ErrorKind::AlreadyExists),
            "{taken}"
        );
    }
    for name in ["..", "a/b", ".", ""] {
        assert!(pin::create(&outer, OsStr::new(name)).is_err(), "{name:?}");
    }
    let fresh = pin::create(&outer, OsStr::new("fresh")).unwrap();
    assert!(fresh.is(&b.join("fresh")) && !fresh.is(&a) && !fresh.is(&b.join("missing")));
    fs::remove_dir_all(&b).unwrap();
}

/// 断电时 checkpoint 的先后靠 F_FULLFSYNC。
#[test]
#[cfg(target_os = "macos")]
fn every_configured_connection_flushes_the_disk_cache() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::configure(&conn).unwrap();
    for pragma in ["checkpoint_fullfsync", "fullfsync"] {
        let on: i64 = conn.pragma_query_value(None, pragma, |r| r.get(0)).unwrap();
        assert_eq!(on, 1, "{pragma}");
    }
}
