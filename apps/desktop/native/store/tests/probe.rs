//! 安装探测（W8a，方案 §6 PROBE）：新版能不能打开这台机器上的数据，全程只读。
//!
//! `N` 用全新安装发布的空库；`L` 只看它在不在，用几个占位的文件。
//! 每条都核对：探测前后两个根里的文件（路径、大小、修改时间、内容）一个不差，没有多出 `-shm` 之类的文件，
//! 放副本的暂存目录读完即删。

use atm_store::probe::{Checked, Failure, run};
use atm_store::publication::{self as cv, Layout};
use rusqlite::{Connection, params};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const AT: &str = "2026-10-11T00:00:00.000Z";
const G: &str = "01K0000000000000000000000G";

fn dir(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"));
    let d = target.join("store-tests").join("probe").join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// 一个 2.x 数据根：探测不读内容。
fn legacy_root(l: &Path) {
    for file in [
        "registry/registry.sqlite",
        "knowledge/knowledge.sqlite",
        "projects/P1/project.sqlite",
    ] {
        let path = l.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"2.x data").unwrap();
    }
}

/// 两个根里的每个文件：(相对路径, 大小, 修改时间)。
fn files(roots: &[&Path]) -> BTreeMap<PathBuf, (u64, SystemTime, String)> {
    let mut out = BTreeMap::new();
    for root in roots {
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            let Ok(entries) = fs::read_dir(&d) else {
                continue;
            };
            for e in entries {
                let e = e.unwrap();
                // 库旁边会冒出别的程序的临时文件（实测有 `ATM.SQLITE-SHM.tmp`，随建随删，见 `publication.rs` 的
                // `publication_digest`）：不属于探测，不记。列出后又消失的同理。
                if e.file_name()
                    .to_string_lossy()
                    .to_ascii_uppercase()
                    .ends_with("-SHM.TMP")
                {
                    continue;
                }
                let Ok(meta) = e.metadata() else {
                    continue;
                };
                if meta.is_dir() {
                    // 目录也记（只记在不在）：在 `N` 里建暂存目录会连带建出 `N\runtime`，文件看不出来。
                    // 不比目录的修改时间：NTFS 目录索引里的时间是延迟更新的，读到的可能是旧值。
                    out.insert(e.path(), (0, SystemTime::UNIX_EPOCH, "dir".into()));
                    stack.push(e.path());
                } else {
                    use sha2::Digest;
                    // 开着写事务的连接独占着 `-shm` 上的写锁字节，别人读不了那里（ERROR_LOCK_VIOLATION）：只比大小与时间。
                    let sha = match fs::read(e.path()) {
                        Ok(bytes) => sha2::Sha256::digest(bytes)
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect(),
                        Err(err) if err.raw_os_error() == Some(33) => "locked".into(),
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(err) => panic!("{}: {err}", e.path().display()),
                    };
                    out.insert(e.path(), (meta.len(), meta.modified().unwrap(), sha));
                }
            }
        }
    }
    out
}

/// 探测一次，并核对它什么都没写、暂存目录没留下东西。
fn probe(n: &Path, l: &Path) -> Result<atm_store::probe::Report, Failure> {
    let scratch = n.parent().unwrap().join("probe-scratch");
    let before = files(&[n, l]);
    let result = run(n, l, &scratch);
    assert_eq!(files(&[n, l]), before, "the probe wrote something");
    assert!(!scratch.exists(), "the probe left its copies behind");
    result
}

fn with_suffix(db: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", db.display()))
}

/// 把 `db` 切成 WAL、跑 `sql`（不 checkpoint），趁连接开着把主文件与 `-wal`（`keep_shm` 时连 `-shm`）拷出来，
/// 关掉连接后再拷回去：等于服务在这一刻被杀。
fn kill_with_frames(db: &Path, sql: &str, keep_shm: bool) {
    // 拷出来的文件放在两个根之外：放在库旁边的话，库旁别的程序的临时文件（见 `files`）会让收尾删不掉这个目录
    // （peer r3 P2-03 那次还原后复跑失败就在这里）。
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let side = dir(&format!(
        "killed-side-{}",
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let c = Connection::open(db).unwrap();
    c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;")
        .unwrap();
    c.execute_batch(sql).unwrap();
    let mut parts = vec!["", "-wal"];
    if keep_shm {
        parts.push("-shm");
    }
    for part in &parts {
        fs::copy(with_suffix(db, part), side.join(format!("db{part}"))).unwrap();
    }
    drop(c);
    for part in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(with_suffix(db, part));
    }
    for part in &parts {
        fs::rename(side.join(format!("db{part}")), with_suffix(db, part)).unwrap();
    }
    let _ = fs::remove_dir_all(&side);
    assert!(fs::metadata(with_suffix(db, "-wal")).unwrap().len() > 0);
}

/// 把 `db` 切成 WAL 并正常关掉：主文件留在 WAL 模式，`-wal` / `-shm` 都不在。
fn leave_in_wal_mode(db: &Path) {
    let c = Connection::open(db).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode = WAL; CREATE TABLE wal_probe(x); INSERT INTO wal_probe VALUES (1);",
    )
    .unwrap();
    drop(c);
    assert!(!with_suffix(db, "-wal").exists() && !with_suffix(db, "-shm").exists());
}

const FUTURE_V3: &str = "INSERT INTO schema_migrations (version, name, sha256, applied_at) VALUES (9999, 'future', 'ab', '2026-10-11T00:00:00.000Z')";

/// W8 关口 peer r1 P1-01：只读连接遇到 WAL 库会建 `-shm`、空的 `-wal`。探测按 `immutable` 读正常关掉的 WAL 库。
#[test]
fn a_published_store_left_in_wal_mode_is_read_without_creating_sidecars() {
    let d = dir("wal-mode-closed");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    cv::fresh_install(&layout, G, AT).unwrap();
    leave_in_wal_mode(&layout.database());
    let r = probe(&n, &l).unwrap();
    assert_eq!(r.startup, "PUBLISHED");
    assert_eq!(scopes(&r.databases), ["v3"]);
}

/// 服务被杀、`-wal` 里有已提交的帧（有没有 `-shm` 都试）：探测在副本上读到这些帧，源文件一个字节不动。
/// 帧里登记了一条这个构建不认得的迁移：读到了才会拒绝，所以这也证明读的不是过时的主文件。
#[test]
fn a_published_store_killed_with_frames_in_its_wal_is_read_from_a_copy() {
    for keep_shm in [false, true] {
        let d = dir(&format!("wal-frames-shm-{keep_shm}"));
        let (n, l) = (d.join("n"), d.join("l"));
        let layout = Layout::new(&n);
        cv::fresh_install(&layout, G, AT).unwrap();
        kill_with_frames(&layout.database(), FUTURE_V3, keep_shm);
        assert_eq!(with_suffix(&layout.database(), "-shm").exists(), keep_shm);
        let e = probe(&n, &l).unwrap_err();
        assert_eq!((e.code, e.scope), ("V3_SCHEMA_UNKNOWN", "v3"), "{e:?}");
    }
}

/// 空的（冷的）`-journal` 不是热日志：照样按 `immutable` 读，什么都不动。
#[test]
fn a_cold_journal_beside_a_published_store_is_ignored() {
    let d = dir("cold-journal");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    cv::fresh_install(&layout, G, AT).unwrap();
    fs::write(with_suffix(&layout.database(), "-journal"), b"").unwrap();
    let r = probe(&n, &l).unwrap();
    assert_eq!(r.startup, "PUBLISHED");
}

fn scopes(databases: &[Checked]) -> Vec<&'static str> {
    databases.iter().map(|d| d.scope).collect()
}

fn add_migration(db: &Path, sql: &str) {
    let c = Connection::open(db).unwrap();
    c.execute_batch(sql).unwrap();
}

#[test]
fn a_machine_without_data_is_a_fresh_install() {
    let d = dir("fresh");
    let r = probe(&d.join("n"), &d.join("l")).unwrap();
    assert_eq!(r.startup, "FRESH_INSTALL");
    assert!(r.databases.is_empty());
}

/// 只有 2.x 的数据（ATM-D-806）：拒绝，`N` 不建、`L` 不动（[`probe`] 逐文件核对）。转换到一半的、回退到 2.x 之后
/// 以 2.x 为准的同样。空的 `L`、只有 setup 的 `current` 的 `L` 不算在（07 §1），是全新安装（W8b）。
#[test]
#[cfg(windows)]
fn only_2x_data_is_refused() {
    let d = dir("legacy-only");
    let (n, l) = (d.join("n"), d.join("l"));
    fs::create_dir_all(l.join("current")).unwrap();
    assert_eq!(probe(&n, &l).unwrap().startup, "FRESH_INSTALL");
    legacy_root(&l);
    let refused = |n: &Path| {
        let e = probe(n, &l).unwrap_err();
        assert_eq!((e.code, e.scope), ("LEGACY_DATA_ONLY", "legacy"), "{e:?}");
        e.detail
    };
    refused(&n);
    assert!(!n.exists());

    let layout = Layout::new(&n);
    let done = cv::fresh_install(&layout, G, AT).unwrap();
    assert_eq!(probe(&n, &l).unwrap().startup, "PUBLISHED");
    let authority = match cv::read_authority(&layout) {
        cv::AuthorityState::Present(a) => a,
        other => panic!("{other:?}"),
    };
    cv::write_authority(
        &layout,
        &cv::Authority {
            authority: "legacy".into(),
            by: "setup-rollback".into(),
            ..authority
        },
    )
    .unwrap();
    assert!(refused(&n).contains("rollback"));

    fs::remove_dir_all(layout.data()).unwrap();
    cv::write_manifest(
        &layout,
        &cv::Manifest {
            phase: cv::Phase::Import,
            published_at: None,
            source_root: Some(l.to_string_lossy().into_owned()),
            ..done
        },
    )
    .unwrap();
    assert!(refused(&n).contains("IMPORT"));
}

/// 切换过去必然服务不了的组合在探测时就拒绝，`N`、`L` 逐文件不变（[`probe`] 核对）：旁边有 2.x 数据时，3.x 的清单
/// 损坏、缺失、代际对不上，隔离做到一半，以及丢弃后只剩 2.x 数据的空库尝试。没有 2.x 数据时这些都自己收得了场，放行。
#[test]
#[cfg(windows)]
fn data_that_would_leave_only_2x_behind_is_refused_before_the_switch() {
    type Break = fn(&Layout, &cv::Manifest);
    let cases: [(&str, Break, (&str, &str), &str); 6] = [
        (
            "manifest-corrupt",
            |n, _| fs::write(n.manifest(), b"{half").unwrap(),
            ("V3_DATA_UNTRUSTED", "v3"),
            "QUARANTINE",
        ),
        (
            "manifest-missing",
            |n, _| fs::remove_file(n.manifest()).unwrap(),
            ("V3_DATA_UNTRUSTED", "v3"),
            "QUARANTINE",
        ),
        (
            "other-generation",
            |n, m| {
                let m = cv::Manifest {
                    generation: "01K0000000000000000000000X".into(),
                    ..m.clone()
                };
                cv::write_manifest(n, &m).unwrap();
            },
            ("V3_DATA_UNTRUSTED", "v3"),
            "QUARANTINE",
        ),
        (
            "published-files-differ",
            |n, m| {
                let m = cv::Manifest {
                    phase: cv::Phase::Publishing,
                    published_at: None,
                    publication_digest: Some("0".repeat(64)),
                    ..m.clone()
                };
                cv::write_manifest(n, &m).unwrap();
            },
            ("LEGACY_DATA_ONLY", "legacy"),
            "QUARANTINE",
        ),
        (
            "seal-interrupted",
            |n, _| {
                cv::seal_with(n, cv::Seal::Quarantine, AT, &mut |s| {
                    s != cv::SealStep::Moved
                })
                .unwrap_err();
            },
            ("LEGACY_DATA_ONLY", "legacy"),
            "RESUME_SEAL",
        ),
        (
            "fresh-attempt",
            |n, m| {
                fs::remove_dir_all(n.data()).unwrap();
                let m = cv::Manifest {
                    phase: cv::Phase::Publishing,
                    published_at: None,
                    ..m.clone()
                };
                cv::write_manifest(n, &m).unwrap();
            },
            ("LEGACY_DATA_ONLY", "legacy"),
            "RESTART",
        ),
    ];
    for (name, damage, refusal, alone) in cases {
        let d = dir(&format!("untrusted-{name}"));
        let (n, l) = (d.join("n"), d.join("l"));
        let layout = Layout::new(&n);
        let m = cv::fresh_install(&layout, G, AT).unwrap();
        damage(&layout, &m);
        assert_eq!(probe(&n, &l).unwrap().startup, alone, "{name}");
        legacy_root(&l);
        let e = probe(&n, &l).unwrap_err();
        assert_eq!((e.code, e.scope), refusal, "{name}: {e:?}");
    }
}

/// 之前的版本转换到一半、旧根已经不在：切换过去也停在 LegacyOnly，探测同样拒绝。
#[test]
fn a_half_done_conversion_without_its_2x_root_is_refused() {
    let d = dir("half-converted-no-root");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    let done = cv::fresh_install(&layout, G, AT).unwrap();
    fs::remove_dir_all(layout.data()).unwrap();
    cv::write_manifest(
        &layout,
        &cv::Manifest {
            phase: cv::Phase::Publishing,
            published_at: None,
            source_root: Some(l.to_string_lossy().into_owned()),
            ..done
        },
    )
    .unwrap();
    let e = probe(&n, &l).unwrap_err();
    assert_eq!((e.code, e.scope), ("LEGACY_DATA_ONLY", "legacy"), "{e:?}");
}

/// 已发布的 3.0 库：迁移都认得才行；更新的 3.x 写过的库（多出这个构建没有的迁移）拒绝。旁边留着旧的 `L` 不碍事。
#[test]
fn a_published_store_must_carry_only_migrations_this_build_knows() {
    let d = dir("published");
    let (n, l) = (d.join("n"), d.join("l"));
    legacy_root(&l);
    let layout = Layout::new(&n);
    cv::fresh_install(&layout, G, AT).unwrap();
    let r = probe(&n, &l).unwrap();
    assert_eq!(r.startup, "PUBLISHED");
    assert_eq!(scopes(&r.databases), ["v3"]);
    assert_eq!(
        r.databases[0].version,
        atm_store::MIGRATIONS.last().map(|m| m.version)
    );

    add_migration(
        &layout.database(),
        "INSERT INTO schema_migrations (version, name, sha256, applied_at) VALUES (9999, 'future', 'ab', '2026-10-11T00:00:00.000Z')",
    );
    let e = probe(&n, &l).unwrap_err();
    assert_eq!((e.code, e.scope), ("V3_SCHEMA_UNKNOWN", "v3"), "{e:?}");

    // 同一个版本号、文本不同（别的构建写的）：同样拒绝。
    add_migration(
        &layout.database(),
        "DELETE FROM schema_migrations WHERE version = 9999;
         UPDATE schema_migrations SET sha256 = 'ab' WHERE version = 1",
    );
    let e = probe(&n, &l).unwrap_err();
    assert_eq!((e.code, e.scope), ("V3_SCHEMA_UNKNOWN", "v3"), "{e:?}");
    assert!(e.detail.contains("differs"), "{e:?}");
}

/// 上次写到一半被杀、`N` 的库旁留着热回滚日志：探测不许替它回滚（那是写 `N`），在副本上回滚了再读，
/// 读到的是被杀前已提交的状态；源库与日志原样留给新版启动时回滚（W8 关口）。
#[test]
fn a_published_store_with_an_unrolled_journal_is_left_as_it_is() {
    let d = dir("hot-journal");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    cv::fresh_install(&layout, G, AT).unwrap();
    let db = layout.database();
    let side = d.join("side.sqlite");
    fs::copy(&db, &side).unwrap();
    let c = Connection::open(&side).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode = DELETE; CREATE TABLE hot_journal_probe(x);
         PRAGMA cache_size = 1; BEGIN IMMEDIATE; UPDATE app_meta SET generation = 'NOT-COMMITTED';",
    )
    .unwrap();
    for _ in 0..2000 {
        c.execute(
            "INSERT INTO hot_journal_probe VALUES (?1)",
            params!["y".repeat(500)],
        )
        .unwrap();
    }
    fs::copy(&side, &db).unwrap();
    fs::copy(
        d.join("side.sqlite-journal"),
        format!("{}-journal", db.display()),
    )
    .unwrap();
    drop(c);

    let r = probe(&n, &l).unwrap();
    assert_eq!(r.startup, "PUBLISHED");
    assert!(PathBuf::from(format!("{}-journal", db.display())).exists());
}

/// W8 关口 peer r2：旧版一直占着写锁（写事务开着不提交），探测冻结不了库，就拒绝（`*_BUSY`），让 setup 稍后重来。
/// `N` 不按损坏放行（那会跳过迁移检查），也不读冻结不了的内容。等待期限是 `detached::PATIENCE`。
/// 写者与读者在同一个进程里，只有 Windows 的字节锁能让它们互相挡住；探测也只有 Windows 的安装器用。
#[test]
#[cfg(windows)]
fn a_database_that_is_written_without_pause_is_refused_as_busy() {
    let d = dir("busy-v3");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    cv::fresh_install(&layout, G, AT).unwrap();
    let writer = Connection::open(layout.database()).unwrap();
    writer
        .execute_batch(
            "PRAGMA journal_mode = WAL; BEGIN IMMEDIATE; UPDATE app_meta SET instance_epoch = 'busy';",
        )
        .unwrap();
    let e = probe(&n, &l).unwrap_err();
    assert_eq!((e.code, e.scope), ("V3_BUSY", "v3"), "{e:?}");
    writer.execute_batch("ROLLBACK").unwrap();
    assert_eq!(probe(&n, &l).unwrap().startup, "PUBLISHED");
    drop(writer);
}

/// 探测的副本放在调用方给的暂存目录（安装根下），不放 `N` 里：判定若用 runtime 自己的 `N\runtime\detached-read\`，
/// 读完会连同新建的上级一起拿掉，前后快照看不出它写过 `N`。这里让 `N\runtime` 被一个文件占着、在 `N` 里建不出目录：
/// 探测照样读到 `-wal` 里那条不认得的迁移、拒绝；在 `N` 里放副本的话读不出，会按损坏放行。
#[test]
fn the_probe_keeps_its_copies_out_of_n() {
    let d = dir("scratch-outside-n");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    cv::fresh_install(&layout, G, AT).unwrap();
    kill_with_frames(&layout.database(), FUTURE_V3, false);
    let _ = fs::remove_dir_all(layout.runtime());
    fs::write(layout.runtime(), b"not a directory").unwrap();
    let e = probe(&n, &l).unwrap_err();
    assert_eq!((e.code, e.scope), ("V3_SCHEMA_UNKNOWN", "v3"), "{e:?}");
}
