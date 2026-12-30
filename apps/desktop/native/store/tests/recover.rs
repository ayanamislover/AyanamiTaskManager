//! 离线整库恢复（W6b；03 §2.5 R3、R4，05 §6，A4）：核对备份、先封存后恢复、账本取并集或标记丢失、
//! 换新 instance_epoch、固定选中的备份、中断后续做、服务启动时收尾。

use atm_store::backup::create_backup;
use atm_store::publication::{self as cv, Layout, ManifestState, Startup};
use atm_store::recover::{self, RecoverError, RecoverOptions, Step};
use atm_store::{Config, Store};
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const T0: &str = "2026-10-01T00:00:00.000Z";
const T1: &str = "2026-10-02T00:00:00.000Z";
const T2: &str = "2026-10-03T00:00:00.000Z";
const PIN: &str = "2026-11-02T00:00:00.000Z";
const GEN: &str = "01J000000000000000000RECOV";

fn dir(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .join("target")
        });
    let dir = target.join("store-tests").join(format!("recover-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn options() -> RecoverOptions<'static> {
    RecoverOptions {
        at: T2,
        pin_until: PIN,
    }
}

struct World {
    layout: Layout,
    backup: String,
    epoch_before: String,
}

/// 一个发布了的 `N`：项目、知识库、手机同步与派单账本、一个附件；做一份整库备份，之后再写一些。
fn world(name: &str) -> World {
    let layout = Layout::new(dir(name));
    cv::fresh_install(&layout, GEN, T0).unwrap();
    let store = Store::open(&layout.database(), Config::default()).unwrap();
    store
        .write(|tx| {
            tx.execute_batch(&format!(
                "UPDATE app_meta SET scope_gen_counter = 2;
                 INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at) VALUES
                   (1, 'PROJECT', 'PA', 'CREATED', 'EA', '{T0}'), (2, 'KNOWLEDGE', 'KDB', 'CREATED', 'EK', '{T0}');
                 INSERT INTO projects (id, code, name, lifecycle, health, meta_version, scope_gen, epoch, created_at, updated_at)
                   VALUES ('PA', 'ATM', '任务管理', 'ACTIVE', 'ON_TRACK', 0, 1, 'EA', '{T0}', '{T0}');
                 INSERT INTO knowledge_meta (singleton, database_id, generation, sequence, scope_gen) VALUES (1, 'KDB', 'KG', 0, 2);
                 INSERT INTO sync_state (singleton, v, enabled, app_id, device_id, device_name, cursor, updated_at)
                   VALUES (1, 1, 1, 'app', 'dev', '电脑', 'C-before', '{T0}');
                 INSERT INTO sync_processed (ord, command_id) VALUES (1, 'cmd-1');
                 INSERT INTO dispatch_meta (singleton, requests_since, lost_before) VALUES (1, '{T0}', NULL);
                 INSERT INTO dispatch_requests (id, at, rejected_code, rejected_message) VALUES ('req-1', '{T0}', 'X', 'm');
                 INSERT INTO vault_items (id, name, kind, size, mode, lk_ver, nonce, cipher, version, created_at, updated_at)
                   VALUES ('V1', 'TOKEN', 'env', 1, 'LOCAL', 1, x'00', x'00', 1, '{T0}', '{T0}');
                 INSERT INTO vault_project_access (project_id, granted_at, scope) VALUES ('PA', '{T0}', 'SELECTED');
                 INSERT INTO vault_project_items (project_id, item_id) VALUES ('PA', 'V1');
                 INSERT INTO vault_project_groups (project_id, grp) VALUES ('PA', 'G');"
            ))
        })
        .unwrap();
    let artifacts = layout.data().join("artifacts").join("PA");
    std::fs::create_dir_all(&artifacts).unwrap();
    std::fs::write(artifacts.join("a.txt"), "v1").unwrap();
    let backup = create_backup(&store, &layout.root.join("backups"), "MANUAL", T1)
        .unwrap()
        .id;
    // 本机钥匙（不在备份里）与运行留下的临时目录。
    let vault = layout.data().join("vault");
    std::fs::create_dir_all(vault.join("runs")).unwrap();
    std::fs::write(vault.join("runs").join("left"), "x").unwrap();
    std::fs::write(vault.join("keyring.dpapi"), "sealed keys").unwrap();
    // 备份点之后：撤销了密钥库授权；又处理了一条手机命令、收了一个派单请求、游标前进，附件也变了。
    store
        .write(|tx| {
            tx.execute_batch(&format!(
                "DELETE FROM vault_project_access;
                 INSERT INTO sync_processed (ord, command_id) VALUES (2, 'cmd-2');
                 INSERT INTO dispatch_requests (id, at, rejected_code, rejected_message) VALUES ('req-2', '{T1}', 'X', 'm');
                 UPDATE sync_state SET cursor = 'C-after';
                 UPDATE dispatch_meta SET requests_since = '{T1}';"
            ))
        })
        .unwrap();
    std::fs::write(artifacts.join("a.txt"), "v2").unwrap();
    std::fs::write(artifacts.join("b.txt"), "new").unwrap();
    let epoch_before: String = store
        .read(|tx| tx.query_row("SELECT instance_epoch FROM app_meta", [], |r| r.get(0)))
        .unwrap();
    drop(store);
    World {
        layout,
        backup,
        epoch_before,
    }
}

fn open(layout: &Layout) -> Connection {
    Connection::open(layout.database()).unwrap()
}

fn strings(c: &Connection, sql: &str) -> Vec<String> {
    c.prepare(sql)
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.insert(
                    p.strip_prefix(root).unwrap().to_string_lossy().into_owned(),
                    std::fs::read(&p).unwrap(),
                );
            }
        }
    }
    out
}

/// 恢复后本机钥匙还在，备份之后撤销的项目授权不会回来（密钥库规格 §13）。
fn keys_stay_and_access_does_not_return(data: &Path, c: &Connection) {
    let vault = data.join("vault");
    assert_eq!(
        std::fs::read_to_string(vault.join("keyring.dpapi")).unwrap(),
        "sealed keys"
    );
    assert!(!vault.join("runs").exists());
    assert_eq!(
        strings(
            c,
            "SELECT project_id FROM vault_project_access
             UNION ALL SELECT project_id FROM vault_project_items
             UNION ALL SELECT project_id FROM vault_project_groups"
        ),
        Vec::<String>::new()
    );
    assert_eq!(strings(c, "SELECT name FROM vault_items"), ["TOKEN"]);
}

#[test]
fn a_readable_store_is_recovered_with_its_ledgers() {
    let w = world("readable");
    let before = tree(&w.layout.data());
    let r = recover::recover(&w.layout, &w.backup, options()).unwrap();
    assert!(!r.ledgers_lost);
    // 原来的整代（库、-wal 与附件）原样进了隔离区。-shm 是共享内存索引，只读打开也会改写，不算数据。
    let data_files = |t: BTreeMap<String, Vec<u8>>| -> BTreeMap<String, Vec<u8>> {
        t.into_iter()
            .filter(|(k, _)| !k.ends_with("-shm"))
            .collect()
    };
    assert_eq!(
        data_files(tree(&r.quarantine.join("data"))),
        data_files(before)
    );
    let data = w.layout.data();
    assert_eq!(
        std::fs::read_to_string(data.join("artifacts/PA/a.txt")).unwrap(),
        "v1"
    );
    assert!(!data.join("artifacts/PA/b.txt").exists());
    assert!(!w.layout.root.join("recover-staging").exists());
    assert!(!w.layout.runtime().join(recover::INTENT).exists());
    assert!(w.layout.runtime().join(recover::MARKER).is_file());

    let c = open(&w.layout);
    keys_stay_and_access_does_not_return(&data, &c);
    // 账本：已处理的命令与派单请求取并集，游标保留当前的，水位取较新的。
    assert_eq!(
        strings(&c, "SELECT command_id FROM sync_processed ORDER BY ord"),
        ["cmd-1", "cmd-2"]
    );
    assert_eq!(
        strings(&c, "SELECT id FROM dispatch_requests ORDER BY id"),
        ["req-1", "req-2"]
    );
    assert_eq!(strings(&c, "SELECT cursor FROM sync_state"), ["C-after"]);
    assert_eq!(
        strings(&c, "SELECT requests_since FROM dispatch_meta"),
        [T1]
    );
    // 所有游标失效；选中的备份登记并固定（A4）。
    let epoch: String = c
        .query_row("SELECT instance_epoch FROM app_meta", [], |r| r.get(0))
        .unwrap();
    assert_ne!(epoch, w.epoch_before);
    let pinned: (String, String) = c
        .query_row(
            "SELECT pinned_until, verified_at FROM backups WHERE id = ?1",
            [&w.backup],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(pinned, (PIN.to_owned(), T2.to_owned()));
    drop(c);

    // 启动判定照常发布（同一 generation），服务收尾一次。
    assert!(matches!(
        cv::decide(&w.layout, false),
        Startup::Published(_)
    ));
    let store = Store::open(&w.layout.database(), Config::default()).unwrap();
    assert_eq!(
        recover::settle(&store, &w.layout, "2026-10-04T00:00:00.000Z").unwrap(),
        Some(w.backup.clone())
    );
    assert!(!w.layout.runtime().join(recover::MARKER).exists());
    let (events, project_gen, knowledge_gen, restored): (i64, i64, i64, i64) = store
        .read(|tx| {
            tx.query_row(
                "SELECT (SELECT count(*) FROM global_feed WHERE type = 'database.recovered'),
                        (SELECT scope_gen FROM projects WHERE id = 'PA'),
                        (SELECT scope_gen FROM knowledge_meta),
                        (SELECT count(*) FROM scope_generations WHERE reason = 'RESTORED' AND backup_id = ?1)",
                [&w.backup],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
        })
        .unwrap();
    assert_eq!(events, 1);
    assert!(
        project_gen > 2 && knowledge_gen > 2,
        "{project_gen} {knowledge_gen}"
    );
    assert_eq!(restored, 2);
    assert_eq!(
        recover::settle(&store, &w.layout, "2026-10-05T00:00:00.000Z").unwrap(),
        None
    );
    // 收尾提交了、删标记之前进程没了：标记还在，下次启动不会再记一条、也不再推进世代。
    std::fs::write(
        w.layout.runtime().join(recover::MARKER),
        format!(
            "{{\"backupId\":\"{}\",\"at\":\"{T2}\",\"ledgersLost\":false}}",
            w.backup
        ),
    )
    .unwrap();
    assert_eq!(
        recover::settle(&store, &w.layout, "2026-10-06T00:00:00.000Z").unwrap(),
        Some(w.backup.clone())
    );
    let (events_again, project_gen_again): (i64, i64) = store
        .read(|tx| {
            tx.query_row(
                "SELECT (SELECT count(*) FROM global_feed WHERE type = 'database.recovered'),
                        (SELECT scope_gen FROM projects WHERE id = 'PA')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .unwrap();
    assert_eq!((events_again, project_gen_again), (1, project_gen));
}

#[test]
fn a_corrupt_store_is_recovered_and_the_ledgers_are_marked_lost() {
    let w = world("corrupt");
    let db = w.layout.database();
    let mut bytes = std::fs::read(&db).unwrap();
    bytes[..100].fill(0x5a);
    std::fs::write(&db, &bytes).unwrap();
    // 宿主判定读不出时记下的损坏状态（W8h）：恢复完就不再成立。
    cv::enter_damaged(&w.layout, GEN, "file is not a database", T1, None).unwrap();
    let r = recover::recover(&w.layout, &w.backup, options()).unwrap();
    assert_eq!(
        cv::read_damaged(&w.layout),
        None,
        "recover clears the damaged state"
    );
    assert!(r.ledgers_lost);
    assert_eq!(
        std::fs::read(r.quarantine.join("data").join("atm.sqlite")).unwrap(),
        bytes,
        "the corrupt generation is kept as it was"
    );
    let c = open(&w.layout);
    keys_stay_and_access_does_not_return(&w.layout.data(), &c);
    assert_eq!(
        strings(&c, "SELECT command_id FROM sync_processed ORDER BY ord"),
        ["cmd-1"]
    );
    let cursor: Option<String> = c
        .query_row("SELECT cursor FROM sync_state", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        cursor, None,
        "the sync cursor is reset for the cursor rescue"
    );
    assert_eq!(strings(&c, "SELECT lost_before FROM dispatch_meta"), [T2]);
}

#[test]
fn unusable_backups_are_listed_with_the_reason_and_refused_without_changes() {
    let w = world("unusable");
    let backups = w.layout.root.join("backups");
    // 第二份：库文件被改了一个字节。
    let bad = "01J000000000000000000BADDB";
    copy_dir(&backups.join(&w.backup), &backups.join(bad));
    let manifest = std::fs::read_to_string(backups.join(bad).join("manifest.json")).unwrap();
    std::fs::write(
        backups.join(bad).join("manifest.json"),
        manifest.replace(&w.backup, bad),
    )
    .unwrap();
    let mut db = std::fs::read(backups.join(bad).join("atm.sqlite")).unwrap();
    let last = db.len() - 1;
    db[last] ^= 0xff;
    std::fs::write(backups.join(bad).join("atm.sqlite"), db).unwrap();
    // 第三份：manifest 说的是另一份备份。
    let alien = "01J00000000000000000ALIEN0";
    copy_dir(&backups.join(&w.backup), &backups.join(alien));

    let list = recover::candidates(&w.layout).unwrap();
    let problems: BTreeMap<String, Option<String>> = list
        .iter()
        .map(|c| (c.id.clone(), c.problem.clone()))
        .collect();
    assert_eq!(problems[&w.backup], None, "{list:?}");
    assert!(
        problems[bad]
            .as_deref()
            .unwrap()
            .contains("differs from the manifest"),
        "{list:?}"
    );
    assert!(
        problems[alien]
            .as_deref()
            .unwrap()
            .contains("does not describe"),
        "{list:?}"
    );

    let before = tree(&w.layout.root);
    for id in [bad, alien] {
        assert!(matches!(
            recover::recover(&w.layout, id, options()),
            Err(RecoverError::Unusable { .. })
        ));
    }
    assert!(matches!(
        recover::recover(&w.layout, "..", options()),
        Err(RecoverError::NoSuchBackup(_))
    ));
    assert_eq!(tree(&w.layout.root), before, "a refused recovery changed N");

    // 发布换了一代：同一份备份属于旧的一代，恢复过去会被启动判定整个隔离，所以不能用。
    let ManifestState::Present(mut m) = cv::read_manifest(&w.layout) else {
        panic!("no manifest")
    };
    m.generation = "01J0000000000000000OTHERGEN".into();
    cv::write_manifest(&w.layout, &m).unwrap();
    std::fs::remove_file(w.layout.authority()).unwrap();
    let list = recover::candidates(&w.layout).unwrap();
    let good = list.iter().find(|c| c.id == w.backup).unwrap();
    assert!(
        good.problem
            .as_deref()
            .unwrap()
            .contains("belongs to generation"),
        "{good:?}"
    );
}

/// Finder 打开附件目录会写进 `.DS_Store`：不进备份，也不让备份好的那份对不上清单。
#[test]
#[cfg(not(windows))]
fn finder_files_among_the_attachments_do_not_spoil_a_backup() {
    let w = world("finder");
    let litter = |artifacts: &Path| {
        for dir in [artifacts.to_path_buf(), artifacts.join("PA")] {
            std::fs::write(dir.join(".DS_Store"), "finder").unwrap();
        }
    };
    litter(&w.layout.data().join("artifacts"));
    let store = Store::open(&w.layout.database(), Config::default()).unwrap();
    let info = create_backup(&store, &w.layout.root.join("backups"), "MANUAL", T1).unwrap();
    let kept = info.dir.join("artifacts");
    let copied = tree(&kept);
    assert_eq!(copied.len(), 2, "{copied:?}");
    litter(&kept);
    atm_store::backup::verify_backup(&store, &info.id).unwrap();
    drop(store);
    let listed = recover::candidates(&w.layout).unwrap();
    assert!(listed.iter().all(|c| c.problem.is_none()), "{listed:?}");
    recover::recover(&w.layout, &info.id, options()).unwrap();
    assert_eq!(tree(&w.layout.data().join("artifacts")), copied);
}

#[test]
fn an_interrupted_recovery_resumes_with_the_same_backup() {
    for step in [Step::Staged, Step::Quarantined] {
        let w = world(&format!("resume-{step:?}"));
        let err =
            recover::recover_with(&w.layout, &w.backup, options(), &mut |s| s != step).unwrap_err();
        assert!(
            matches!(err, RecoverError::Interrupted(s) if s == step),
            "{err}"
        );
        assert_eq!(recover::interrupted(&w.layout), Some(w.backup.clone()));
        assert_eq!(
            recover::pending_backup(&w.layout).unwrap(),
            Some(w.backup.clone())
        );
        assert_eq!(w.layout.data().exists(), step == Step::Staged);
        // 换一份（同样可用的）备份续做：拒绝，先做完原来那次。
        let backups = w.layout.root.join("backups");
        let alias = "01J0000000000000000ALIAS00";
        copy_dir(&backups.join(&w.backup), &backups.join(alias));
        let manifest = std::fs::read_to_string(backups.join(alias).join("manifest.json")).unwrap();
        std::fs::write(
            backups.join(alias).join("manifest.json"),
            manifest.replace(&w.backup, alias),
        )
        .unwrap();
        let other = recover::recover(&w.layout, alias, options());
        assert!(
            matches!(&other, Err(RecoverError::Unusable { why, .. }) if why.contains("unfinished")),
            "{other:?}"
        );
        let r = recover::recover(&w.layout, &w.backup, options()).unwrap();
        // 账本在动当前库之前就采集好、记在意图里：续做时不会因为库已移走而当成丢失。
        assert!(!r.ledgers_lost, "{step:?}");
        assert_eq!(recover::interrupted(&w.layout), None);
        assert_eq!(
            std::fs::read_to_string(w.layout.data().join("artifacts/PA/a.txt")).unwrap(),
            "v1",
            "{step:?}"
        );
        assert!(r.quarantine.join("data").join("atm.sqlite").is_file());
        assert!(w.layout.runtime().join(recover::MARKER).is_file());
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

/// 清单损坏或缺失：按权威记录里的这一代恢复，换进来之后重写清单；中断在任何一步都续得完。权威记录也认不出这一代时
/// 拒绝，什么都不改。
#[test]
fn a_store_with_a_broken_manifest_is_recovered_by_its_authority_record() {
    for broken in [Some(&b"{half"[..]), None] {
        for step in [None, Some(Step::Staged), Some(Step::Quarantined)] {
            let name = format!("manifest-{}-{step:?}", broken.is_some());
            let w = world(&name);
            match broken {
                Some(bytes) => std::fs::write(w.layout.manifest(), bytes).unwrap(),
                None => std::fs::remove_file(w.layout.manifest()).unwrap(),
            }
            if let Some(step) = step {
                recover::recover_with(&w.layout, &w.backup, options(), &mut |s| s != step)
                    .unwrap_err();
                assert!(!matches!(
                    cv::read_manifest(&w.layout),
                    ManifestState::Present(_)
                ));
            }
            let r = recover::recover(&w.layout, &w.backup, options()).unwrap();
            assert!(!r.ledgers_lost, "{name}: the store itself was readable");
            assert_eq!(
                std::fs::read(r.quarantine.join("conversion.json"))
                    .ok()
                    .as_deref(),
                broken,
                "{name}"
            );
            for legacy in [false, true] {
                match cv::decide(&w.layout, legacy) {
                    Startup::Published(m) => assert_eq!(m.generation, GEN, "{name}"),
                    other => panic!("{name}: {other:?}"),
                }
            }
        }
    }

    let w = world("manifest-and-authority");
    std::fs::write(w.layout.manifest(), b"{half").unwrap();
    std::fs::remove_file(w.layout.authority()).unwrap();
    let before = tree(&w.layout.root);
    assert!(matches!(
        recover::recover(&w.layout, &w.backup, options()),
        Err(RecoverError::NotPublished(_))
    ));
    assert!(tree(&w.layout.root) == before);
}

/// 清单读得出、记的却是另一代，权威记录与库都是原来那一代：错的是清单。按库的这一代选备份，换进来之后改对清单，
/// 其余字段留着；中断在任何一步都续得完（评审 r2 R2-2）。
#[test]
fn a_manifest_of_another_generation_does_not_hide_the_right_backup() {
    for step in [None, Some(Step::Staged), Some(Step::Quarantined)] {
        let w = world(&format!("wrong-manifest-{step:?}"));
        let ManifestState::Present(mut m) = cv::read_manifest(&w.layout) else {
            panic!("no manifest")
        };
        m.generation = "01J0000000000000000OTHERGEN".into();
        m.source_root = Some(r"C:\old".into());
        cv::write_manifest(&w.layout, &m).unwrap();
        let wrong = std::fs::read(w.layout.manifest()).unwrap();
        let list = recover::candidates(&w.layout).unwrap();
        assert!(list.iter().all(|c| c.problem.is_none()), "{list:?}");
        if let Some(step) = step {
            recover::recover_with(&w.layout, &w.backup, options(), &mut |s| s != step).unwrap_err();
            let list = recover::candidates(&w.layout).unwrap();
            assert!(
                list.iter().all(|c| c.problem.is_none()),
                "{step:?} {list:?}"
            );
        }
        let r = recover::recover(&w.layout, &w.backup, options()).unwrap();
        assert_eq!(
            std::fs::read(r.quarantine.join("conversion.json")).unwrap(),
            wrong
        );
        match cv::decide(&w.layout, true) {
            Startup::Published(m) => {
                assert_eq!(
                    (m.generation.as_str(), m.source_root.as_deref()),
                    (GEN, Some(r"C:\old"))
                );
            }
            other => panic!("{step:?}: {other:?}"),
        }
    }
}

/// 有没做完的隔离：不恢复，什么都不改（启动会先续做它，把恢复出来的库移走）。
#[test]
fn an_unfinished_quarantine_is_not_recovered_over() {
    let w = world("seal-pending");
    std::fs::create_dir_all(w.layout.runtime()).unwrap();
    std::fs::write(w.layout.runtime().join("seal.json"), "{}").unwrap();
    let before = tree(&w.layout.root);
    assert!(matches!(
        recover::recover(&w.layout, &w.backup, options()),
        Err(RecoverError::NotPublished(_))
    ));
    assert!(tree(&w.layout.root) == before);
}

/// 当前库是另一代的：它的手机同步与派单账本不并进恢复出来的库，按丢失处理。
#[test]
fn ledgers_of_another_generation_are_not_merged() {
    let w = world("other-generation");
    open(&w.layout)
        .execute("UPDATE app_meta SET generation = 'OTHER'", [])
        .unwrap();
    let r = recover::recover(&w.layout, &w.backup, options()).unwrap();
    assert!(r.ledgers_lost);
    assert_eq!(
        strings(
            &open(&w.layout),
            "SELECT command_id FROM sync_processed ORDER BY ord"
        ),
        ["cmd-1"]
    );
}

/// W8h：`runtime\damaged.json` 的读写。同一 generation 再记保留最早的时间；换了 generation 重新计时；
/// 文件在却读不出或内容不对仍算损坏（原因写明），删掉之后才是没有；本来就没有时删也不算错。
#[test]
fn the_damaged_state_round_trips_and_a_broken_file_still_counts() {
    let layout = Layout::new(dir("damaged-state"));
    assert_eq!(cv::read_damaged(&layout), None);
    cv::clear_damaged(&layout).unwrap();
    let first = cv::enter_damaged(&layout, GEN, "file is not a database", T0, None).unwrap();
    assert_eq!(cv::read_damaged(&layout), Some(first.clone()));
    let again = cv::enter_damaged(&layout, GEN, "still unreadable", T1, None).unwrap();
    assert_eq!(
        (again.since.as_str(), again.reason.as_str()),
        (T0, "still unreadable")
    );
    let other = cv::enter_damaged(&layout, "01J000000000000000000OTHER", "x", T2, None).unwrap();
    assert_eq!(other.since, T2);
    let path = layout.runtime().join(cv::DAMAGED_STATE);
    for broken in [
        &b"{not json"[..],
        br#"{"state":"SOURCE_CONFLICT","since":"","generation":"","reason":""}"#,
    ] {
        std::fs::write(&path, broken).unwrap();
        assert_eq!(
            cv::read_damaged(&layout).map(|d| d.reason),
            Some("the damaged state is corrupt".to_owned())
        );
    }
    cv::clear_damaged(&layout).unwrap();
    assert_eq!(cv::read_damaged(&layout), None);
}

/// ATM-D-806：`runtime\legacy-data.json` 的读写，规则与损坏状态相同：再记保留最早的时间；文件在却读不出或内容不对
/// 仍算有；删掉之后才是没有。两份记录互不影响。
#[test]
fn the_legacy_data_record_round_trips_and_a_broken_file_still_counts() {
    let layout = Layout::new(dir("legacy-data-state"));
    assert_eq!(cv::read_legacy_data(&layout), None);
    cv::clear_legacy_data(&layout).unwrap();
    let first = cv::enter_legacy_data(&layout, "not converted", T0).unwrap();
    assert_eq!(cv::read_legacy_data(&layout), Some(first));
    let again = cv::enter_legacy_data(&layout, "stopped at IMPORT", T1).unwrap();
    assert_eq!(
        (again.since.as_str(), again.reason.as_str()),
        (T0, "stopped at IMPORT")
    );
    for broken in [&b"{not json"[..], b"[]", b""] {
        std::fs::write(layout.runtime().join(cv::LEGACY_DATA), broken).unwrap();
        assert!(cv::read_legacy_data(&layout).is_some());
    }
    cv::enter_damaged(&layout, GEN, "x", T0, None).unwrap();
    cv::clear_legacy_data(&layout).unwrap();
    assert_eq!(cv::read_legacy_data(&layout), None);
    assert!(cv::read_damaged(&layout).is_some());
}

/// W8 关口 peer r11 P2-01d：atm-mcp 的用例读同一批字节（`atm_damaged_state::corpus`），
/// 这里经读文件的路径读，两边的判定必须一致。
#[test]
fn the_damaged_state_reads_the_bytes_the_bridge_reads() {
    let layout = Layout::new(dir("damaged-differential"));
    cv::enter_damaged(&layout, GEN, "x", T0, None).unwrap();
    let path = layout.runtime().join(cv::DAMAGED_STATE);
    for (bytes, expect) in atm_damaged_state::corpus::cases(4242, 1_760_000_000_123) {
        std::fs::write(&path, &bytes).unwrap();
        let got = cv::read_damaged(&layout).expect("a file is there");
        let want = expect.map_or(("the damaged state is corrupt".to_owned(), None), |e| e);
        assert_eq!(
            (got.reason, got.writer.map(|w| (w.pid, w.started_at_ms))),
            want,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
    }
}

// ---------- 本程序之前的 schema 写的整库备份：先迁移再恢复（WI-02 的回归修复） ----------

/// 把备份目录里的库降回只应用了第一条迁移的 schema，并让 manifest 照旧描述它（上一个版本的程序写的备份就是这样）。
fn rewrite_backup(dir: &Path, edit: impl FnOnce(&Connection)) {
    let db = dir.join("atm.sqlite");
    {
        let c = Connection::open(&db).unwrap();
        edit(&c);
        c.execute_batch("VACUUM").unwrap();
    }
    let bytes = std::fs::read(&db).unwrap();
    let sha: String = {
        use sha2::Digest;
        sha2::Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let c = Connection::open(&db).unwrap();
    let migrations: String = c
        .query_row(
            "SELECT json_group_array(json_object('version', version, 'sha256', sha256))
               FROM (SELECT version, sha256 FROM schema_migrations ORDER BY version)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(c);
    let path = dir.join("manifest.json");
    let mut m: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    m["db"]["sha256"] = serde_json::json!(sha);
    m["db"]["sizeBytes"] = serde_json::json!(bytes.len());
    m["migrations"] = serde_json::from_str(&migrations).unwrap();
    std::fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
}

fn to_v1(c: &Connection) {
    let later: Vec<(String, String)> = c
        .prepare(
            "SELECT type, name FROM sqlite_master
              WHERE ((name LIKE 'sync\\_%' ESCAPE '\\'
                      AND name NOT IN ('sync_state', 'sync_processed', 'sync_published'))
                     -- 密钥库阶段 A 的表（迁移 3）。
                     OR name LIKE 'vault\\_%' ESCAPE '\\'
                     -- 搁置与回复（迁移 9、10）。
                     OR name LIKE 'work_item_shelf%' OR name LIKE 'work_item_replies%')
               AND type IN ('trigger', 'table') ORDER BY type = 'table', name NOT IN ('vault_project_items', 'vault_project_groups')",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    for (kind, name) in later {
        c.execute_batch(&format!("DROP {} {name}", kind.to_uppercase()))
            .unwrap();
    }
    c.execute_batch(
        "ALTER TABLE projects DROP COLUMN home_site;
         ALTER TABLE work_items DROP COLUMN assigned_site;
         ALTER TABLE agent_sessions DROP COLUMN origin_site;
         ALTER TABLE review_requests DROP COLUMN parent_checklist_digest;
         DELETE FROM schema_migrations WHERE version > 1;",
    )
    .unwrap();
}

#[test]
fn a_backup_from_the_previous_schema_is_migrated_then_recovered() {
    let w = world("previous-schema");
    rewrite_backup(&w.layout.root.join("backups").join(&w.backup), to_v1);
    let r = recover::recover(&w.layout, &w.backup, options()).unwrap();
    assert!(!r.ledgers_lost);
    let c = open(&w.layout);
    let versions: Vec<i64> = c
        .prepare("SELECT version FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let builtin: Vec<i64> = atm_store::MIGRATIONS.iter().map(|m| m.version).collect();
    assert_eq!(versions, builtin, "the recovered database is migrated");
    assert_eq!(
        strings(
            &c,
            "SELECT code || '|' || name || '|' || ifnull(home_site, 'NULL') FROM projects"
        ),
        ["ATM|任务管理|NULL"]
    );
    // 恢复的其余行为与当前 schema 的备份一样：账本取并集，选中的备份按它自己的 schema 版本登记并固定。
    assert_eq!(
        strings(&c, "SELECT command_id FROM sync_processed ORDER BY ord"),
        ["cmd-1", "cmd-2"]
    );
    let row: (i64, String) = c
        .query_row(
            "SELECT schema_version, pinned_until FROM backups WHERE id = ?1",
            [&w.backup],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, (1, PIN.to_owned()));
    drop(c);
    // 已经是最新：启动时不再需要 PRE_MIGRATION，照常打开与收尾。
    assert!(
        atm_store::backup_before_migration(
            &w.layout.database(),
            &w.layout.root.join("backups"),
            T2
        )
        .unwrap()
        .is_none()
    );
    let store = Store::open(&w.layout.database(), Config::default()).unwrap();
    assert_eq!(
        recover::settle(&store, &w.layout, "2026-10-04T00:00:00.000Z").unwrap(),
        Some(w.backup.clone())
    );
}

#[test]
fn a_backup_from_a_newer_schema_is_still_refused() {
    let w = world("newer-schema");
    rewrite_backup(&w.layout.root.join("backups").join(&w.backup), |c| {
        c.execute(
            "INSERT INTO schema_migrations VALUES (999, 'from_the_future', 'x', 't')",
            [],
        )
        .unwrap();
    });
    let before = tree(&w.layout.data());
    match recover::recover(&w.layout, &w.backup, options()) {
        Err(RecoverError::Unusable { why, .. }) => assert!(why.contains("schema"), "{why}"),
        other => panic!("{other:?}"),
    }
    let data_files = |t: BTreeMap<String, Vec<u8>>| -> BTreeMap<String, Vec<u8>> {
        t.into_iter()
            .filter(|(k, _)| !k.ends_with("-shm"))
            .collect()
    };
    assert_eq!(data_files(tree(&w.layout.data())), data_files(before));
}

// ---------- ADR-019 §2.1 出口表「整库恢复」（WI-03） ----------

/// 整库恢复不在事务里捕获：恢复出的库就是备份时的同步状态（发件表、范围、头版本），收尾不标脏；
/// 之后在恢复出的库上写入照常捕获。恢复后换新化身、编号相撞按 §9 处理（WI-09）。
#[test]
fn a_whole_store_recovery_restores_the_sync_log_as_backed_up_and_captures_nothing() {
    let w = world("synced");
    let store = Store::open(&w.layout.database(), Config::default()).unwrap();
    let capture = |store: &Store, name: &'static str| {
        store
            .write(move |tx| tx.execute("UPDATE projects SET name = ?1 WHERE id = 'PA'", [name]))
            .unwrap();
    };
    store
        .write(|tx| {
            tx.execute_batch(&format!(
                "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
                   VALUES (1, 'SP', 'pc-000000000001', 1, '0123456789abcdef', 1, '0000000000000000', 'ACTIVE', '{T0}');
                 INSERT INTO sync_scope VALUES ('PA', 'base');"
            ))
        })
        .unwrap();
    capture(&store, "first");
    let backup = create_backup(&store, &w.layout.root.join("backups"), "MANUAL", T1)
        .unwrap()
        .id;
    capture(&store, "second");
    drop(store);
    recover::recover(&w.layout, &backup, options()).unwrap();
    let c = open(&w.layout);
    assert_eq!(strings(&c, "SELECT name FROM projects"), ["first"]);
    assert_eq!(
        strings(&c, "SELECT CAST(q AS TEXT) FROM sync_outbox"),
        ["1"],
        "the outbox is the backed-up one"
    );
    assert!(strings(&c, "SELECT project_id FROM sync_dirty").is_empty());
    drop(c);
    let store = Store::open(&w.layout.database(), Config::default()).unwrap();
    capture(&store, "third");
    let n: i64 = store
        .read(|tx| tx.query_row("SELECT count(*) FROM sync_outbox", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 2);
}

/// 评审 R8-P2-02：整库恢复的收尾按标记只删自己多出来的那一行外部修改证据；备份里原有的证据（备份前外部工具改过库）
/// 原样留着，恢复出的库仍然暂停同步出站。
#[test]
fn a_whole_store_recovery_keeps_the_evidence_it_did_not_leave() {
    let w = world("synced-evidence");
    let store = Store::open(&w.layout.database(), Config::default()).unwrap();
    store
        .write(|tx| {
            tx.execute_batch(&format!(
                "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
                   VALUES (1, 'SP', 'pc-000000000001', 1, '0123456789abcdef', 1, '0000000000000000', 'ACTIVE', '{T0}');
                 INSERT INTO sync_scope VALUES ('PA', 'base');"
            ))
        })
        .unwrap();
    // 外部工具改了一张不复制的表：留下证据。
    rusqlite::Connection::open(w.layout.database())
        .unwrap()
        .execute(
            "INSERT INTO settings (key, value_json, updated_at) VALUES ('external', '1', '2026-12-10T00:00:00.000Z')",
            [],
        )
        .unwrap();
    let evidence = |store: &Store| {
        store
            .read(|tx| {
                tx.query_row("SELECT count(*), max(tbl) FROM sync_touch", [], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
                })
            })
            .unwrap()
    };
    assert_eq!(evidence(&store), (1, Some("settings".to_string())));
    let backup = create_backup(&store, &w.layout.root.join("backups"), "MANUAL", T1)
        .unwrap()
        .id;
    drop(store);
    recover::recover(&w.layout, &backup, options()).unwrap();
    let store = Store::open(&w.layout.database(), Config::default()).unwrap();
    assert_eq!(evidence(&store), (1, Some("settings".to_string())));
    assert!(store.read(|tx| atm_store::sync::paused(tx)).unwrap());
}
