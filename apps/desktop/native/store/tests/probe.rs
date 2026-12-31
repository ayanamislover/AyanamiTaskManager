//! 安装探测（W8a，方案 §6 PROBE）：新版能不能打开这台机器上的数据，全程只读。
//!
//! `N` 用全新安装发布的空库；`L` 只看它在不在，用几个占位的文件。
//! 每条都核对：探测前后两个根里的文件（路径、大小、修改时间、内容）一个不差。例外只有库旁边的 `atm.sqlite-shm` 与空的
//! `atm.sqlite-wal`：SQLite 每次打开 WAL 库都会用到它们。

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
                // `-shm` 不是数据；别的程序还会在它旁边随建随删 `ATM.SQLITE-SHM.tmp`。
                let name = e.file_name().to_string_lossy().to_ascii_uppercase();
                if name == "ATM.SQLITE-SHM" || name == "ATM.SQLITE-SHM.TMP" {
                    continue;
                }
                let Ok(meta) = e.metadata() else {
                    continue;
                };
                if name == "ATM.SQLITE-WAL" && meta.len() == 0 {
                    continue;
                }
                if meta.is_dir() {
                    // 目录也记（只记在不在）：在 `N` 里多建一个目录，只看文件看不出来。
                    // 不比目录的修改时间：NTFS 目录索引里的时间是延迟更新的，读到的可能是旧值。
                    out.insert(e.path(), (0, SystemTime::UNIX_EPOCH, "dir".into()));
                    stack.push(e.path());
                } else {
                    use sha2::Digest;
                    let sha = match fs::read(e.path()) {
                        Ok(bytes) => sha2::Sha256::digest(bytes)
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect(),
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

/// 探测一次，并核对它没有改数据。
fn probe(n: &Path, l: &Path) -> Result<atm_store::probe::Report, Failure> {
    let before = files(&[n, l]);
    let result = run(n, l);
    assert_eq!(files(&[n, l]), before, "the probe wrote something");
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

/// 服务正常关掉的库：主文件留在 WAL 模式。
#[test]
fn a_published_store_left_in_wal_mode_is_read() {
    let d = dir("wal-mode-closed");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    cv::fresh_install(&layout, G, AT).unwrap();
    leave_in_wal_mode(&layout.database());
    let r = probe(&n, &l).unwrap();
    assert_eq!(r.startup, "PUBLISHED");
    assert_eq!(scopes(&r.databases), ["v3"]);
}

/// 服务被杀、`-wal` 里有已提交的帧（有没有 `-shm` 都试）：探测读到这些帧，库与 `-wal` 一个字节不动。
/// 帧里登记了一条这个构建不认得的迁移：读到了才会拒绝，所以这也证明读的不是过时的主文件。
#[test]
fn a_published_store_killed_with_frames_in_its_wal_is_read() {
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

/// 主文件里 generation 那一页读得出却是旧值，`-wal` 里同一页是对的：判定按 SQLite 正常打开时看到的已提交状态，不按单独的
/// 主文件，否则会以为清单记着另一代。
#[test]
fn a_generation_still_in_the_wal_is_the_one_that_counts() {
    let d = dir("generation-in-wal");
    let layout = Layout::new(d.join("n"));
    let m = cv::fresh_install(&layout, G, AT).unwrap();
    let db = layout.database();
    kill_with_frames(
        &db,
        "UPDATE app_meta SET instance_epoch = 'new-epoch'",
        true,
    );
    let mut bytes = fs::read(&db).unwrap();
    let at = bytes
        .windows(G.len())
        .position(|w| w == G.as_bytes())
        .unwrap();
    bytes[at + G.len() - 1] = b'H';
    fs::write(&db, bytes).unwrap();
    assert_eq!(cv::decide(&layout, false), cv::Startup::Published(m));
}

/// 主文件坏成空的、`-wal` 里还有内容：SQLite 打开空库会删掉 `-wal`，所以不打开它。报告坏库，两个文件原样留着。
#[test]
fn an_empty_main_file_does_not_cost_the_wal() {
    for len in [0usize, 1] {
        let d = dir(&format!("empty-main-{len}"));
        let (n, l) = (d.join("n"), d.join("l"));
        let layout = Layout::new(&n);
        cv::fresh_install(&layout, G, AT).unwrap();
        kill_with_frames(&layout.database(), FUTURE_V3, true);
        fs::write(layout.database(), vec![0; len]).unwrap();
        let wal = fs::read(with_suffix(&layout.database(), "-wal")).unwrap();
        assert!(!wal.is_empty());
        assert_eq!(probe(&n, &l).unwrap().startup, "DAMAGED");
        assert_eq!(
            fs::read(with_suffix(&layout.database(), "-wal")).unwrap(),
            wal
        );
    }
}

/// 坏掉的 `-journal` 旁边还有 `-wal`：为回滚而打开的那一次只回滚，不把 `-wal` 并回主文件。
#[test]
fn rolling_back_a_journal_leaves_the_wal_alone() {
    let d = dir("journal-and-wal");
    let layout = Layout::new(d.join("n"));
    let m = cv::fresh_install(&layout, G, AT).unwrap();
    let db = layout.database();
    kill_with_frames(
        &db,
        "UPDATE app_meta SET instance_epoch = 'new-epoch'",
        true,
    );
    fs::write(with_suffix(&db, "-journal"), [7; 600]).unwrap();
    let before = ["", "-wal"].map(|s| fs::read(with_suffix(&db, s)).unwrap());
    assert_eq!(cv::decide(&layout, false), cv::Startup::Published(m));
    assert!(!with_suffix(&db, "-journal").exists());
    let after = ["", "-wal"].map(|s| fs::read(with_suffix(&db, s)).unwrap());
    assert!(before == after);
}

/// 空的（冷的）`-journal` 不是没回滚的日志：什么都不动。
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

/// 清单缺失、损坏、记着另一代或停在半路，库读得出：切换过去照常服务（ATM-T-1378），探测放行，并照样查库里的迁移；旁边有没有 2.x
/// 数据都一样，`N`、`L` 逐文件不变（[`probe`] 核对）。只有丢弃后就只剩 2.x 数据的空库尝试在有 2.x 数据时拒绝。
#[test]
#[cfg(windows)]
fn a_manifest_that_does_not_match_passes_when_the_database_can_be_read() {
    type Break = fn(&Layout, &cv::Manifest);
    let cases: [(&str, Break); 4] = [
        ("corrupt", |n, _| fs::write(n.manifest(), b"{half").unwrap()),
        ("missing", |n, _| fs::remove_file(n.manifest()).unwrap()),
        ("other-generation", |n, m| {
            let m = cv::Manifest {
                generation: "01K0000000000000000000000X".into(),
                ..m.clone()
            };
            cv::write_manifest(n, &m).unwrap();
        }),
        ("publishing", |n, m| {
            let m = cv::Manifest {
                phase: cv::Phase::Publishing,
                published_at: None,
                publication_digest: Some("0".repeat(64)),
                ..m.clone()
            };
            cv::write_manifest(n, &m).unwrap();
        }),
    ];
    for (name, damage) in cases {
        let d = dir(&format!("manifest-{name}"));
        let (n, l) = (d.join("n"), d.join("l"));
        let layout = Layout::new(&n);
        let m = cv::fresh_install(&layout, G, AT).unwrap();
        damage(&layout, &m);
        for _ in 0..2 {
            let r = probe(&n, &l).unwrap();
            assert_eq!(r.startup, "FINISH_PUBLISHING", "{name}");
            assert_eq!(
                r.databases.len(),
                1,
                "{name}: the migrations were not checked"
            );
            legacy_root(&l);
        }
        // 更新的版本写的库：清单坏了也查得出来。
        rusqlite::Connection::open(layout.database())
            .unwrap()
            .execute_batch("UPDATE schema_migrations SET version = 99 WHERE version = (SELECT max(version) FROM schema_migrations)")
            .unwrap();
        let e = probe(&n, &l).unwrap_err();
        assert_eq!(
            (e.code, e.scope),
            ("V3_SCHEMA_UNKNOWN", "v3"),
            "{name}: {e:?}"
        );
    }

    let d = dir("manifest-fresh-attempt");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    let m = cv::fresh_install(&layout, G, AT).unwrap();
    fs::remove_dir_all(layout.data()).unwrap();
    let m = cv::Manifest {
        phase: cv::Phase::Publishing,
        published_at: None,
        ..m
    };
    cv::write_manifest(&layout, &m).unwrap();
    assert_eq!(probe(&n, &l).unwrap().startup, "RESTART");
    legacy_root(&l);
    let e = probe(&n, &l).unwrap_err();
    assert_eq!((e.code, e.scope), ("LEGACY_DATA_ONLY", "legacy"), "{e:?}");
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

/// 上次写到一半被杀、`N` 的库旁留着没回滚的日志：SQLite 照常回滚，探测读到的是被杀前已提交的状态。
#[test]
fn a_published_store_with_an_unrolled_journal_is_rolled_back_and_read() {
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

    // 库里的 generation 与清单对得上才是 PUBLISHED。
    let r = run(&n, &l).unwrap();
    assert_eq!(r.startup, "PUBLISHED");
    assert!(!with_suffix(&db, "-journal").exists());
    probe(&n, &l).unwrap();
}

/// 库坏了：按损坏放行（升级后由恢复页处理），坏掉的字节与 `-wal` 原样留着。
#[test]
fn a_damaged_store_is_reported_and_kept_as_it_is() {
    let d = dir("damaged");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    cv::fresh_install(&layout, G, AT).unwrap();
    kill_with_frames(&layout.database(), FUTURE_V3, false);
    let wal = with_suffix(&layout.database(), "-wal");
    for damaged in [layout.database(), wal] {
        let mut bytes = fs::read(&damaged).unwrap();
        let end = bytes.len().min(4096);
        bytes[..end].iter_mut().for_each(|b| *b ^= 0x5a);
        fs::write(&damaged, bytes).unwrap();
    }
    let r = probe(&n, &l).unwrap();
    assert_eq!(r.startup, "DAMAGED");
    assert!(r.databases.is_empty());
}

/// 旧版正写到一半（写事务开着）：探测不等它，读到的是已提交的内容，它接着写也不受影响。
#[test]
fn a_write_in_progress_does_not_stop_the_probe() {
    let d = dir("writing");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    cv::fresh_install(&layout, G, AT).unwrap();
    let writer = Connection::open(layout.database()).unwrap();
    writer
        .execute_batch(&format!(
            "PRAGMA journal_mode = WAL; PRAGMA cache_size = 1; BEGIN IMMEDIATE; {FUTURE_V3};"
        ))
        .unwrap();
    assert_eq!(run(&n, &l).unwrap().startup, "PUBLISHED");
    writer.execute_batch("COMMIT").unwrap();
    assert_eq!(run(&n, &l).unwrap_err().code, "V3_SCHEMA_UNKNOWN");
}

/// 有程序独占着库、等不到：拒绝，让 setup 稍后重来。不按损坏放行，那会跳过迁移检查。
#[test]
fn a_store_held_by_another_program_is_refused_as_busy() {
    let d = dir("held");
    let (n, l) = (d.join("n"), d.join("l"));
    let layout = Layout::new(&n);
    cv::fresh_install(&layout, G, AT).unwrap();
    let holder = Connection::open(layout.database()).unwrap();
    holder
        .execute_batch("PRAGMA journal_mode = DELETE; BEGIN EXCLUSIVE;")
        .unwrap();
    let e = run(&n, &l).unwrap_err();
    assert_eq!((e.code, e.scope), ("V3_BUSY", "v3"), "{e:?}");
    holder.execute_batch("ROLLBACK").unwrap();
    assert_eq!(probe(&n, &l).unwrap().startup, "PUBLISHED");
}
