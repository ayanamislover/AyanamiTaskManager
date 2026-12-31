//! 进程内的启动顺序（W4i，07 §2–§7，W3 peer r1 P2-02）：入口只在判定放行之后按 lease → HTTP → daemon.json →
//! 调度器的顺序开放。

mod support;

use atm_domain::principal::{Principal, UiSurface};
use atm_runtime::{BootError, Event};
use atm_store::publication::{self as cv, AuthorityState, Layout};
use serde_json::Value;
use support::*;

const ENTRIES: [Event; 4] = [
    Event::Lease,
    Event::Http,
    Event::Descriptor,
    Event::Scheduler,
];

fn user() -> Principal {
    Principal::trusted_ui(UiSurface::WebView {
        generation: 1,
        epoch: 1,
    })
}

fn descriptor(n: &std::path::Path) -> Option<Value> {
    std::fs::read(n.join("runtime/daemon.json"))
        .ok()
        .map(|b| serde_json::from_slice(&b).unwrap())
}

fn authority(n: &std::path::Path) -> cv::Authority {
    match cv::read_authority(&Layout::new(n)) {
        AuthorityState::Present(a) => a,
        other => panic!("{other:?}"),
    }
}

/// 每次启动换新的 Agent token（docs/security-model.md）。
#[test]
fn a_restart_rotates_the_agent_token() {
    let n = dir("restart-token").join("N");
    let token = || {
        let s = atm_runtime::start(&options(&n, &Events::default())).unwrap();
        let token = descriptor(&n).unwrap()["token"].clone();
        s.stop(&|_| {});
        assert!(token.is_string());
        token
    };
    assert_ne!(token(), token());
}

/// S1：建空库后开放入口，顺序固定；`/health` 与 daemon.json、lease 对得上。
#[test]
fn a_fresh_install_opens_the_entries_in_order() {
    let d = dir("fresh");
    let n = d.join("N");
    let events = Events::default();
    let s = atm_runtime::start(&options(&n, &events)).unwrap();
    assert_eq!(
        events.take(),
        [vec![Event::Admitted, Event::Published], ENTRIES.to_vec()].concat()
    );
    let published = descriptor(&n).unwrap();
    assert_eq!(published["layout"], "single");
    assert_eq!(published["pid"], std::process::id());
    assert_eq!(
        published["endpoint"],
        format!("http://127.0.0.1:{}", s.port())
    );
    assert_eq!(published["instanceId"], s.instance_id());
    assert_eq!(published["generation"], s.lease_generation());
    assert_eq!(published["token"].as_str().unwrap().len(), 64);
    let (status, body) = get(s.port(), "/health").unwrap();
    assert_eq!(status, 200, "{body}");
    let health: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(health["instanceId"], s.instance_id());
    assert_eq!(health["generation"], s.lease_generation());
    // 不要令牌的入口只答这三项（peer W4 r1 P2-01），多一项都是红。
    let mut keys: Vec<&str> = health
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["generation", "instanceId", "pid"], "{body}");
    assert_eq!(health["pid"], published["pid"], "{body}");
    // 没有令牌的业务请求照样被挡。
    assert_eq!(get(s.port(), "/api/v1/projects").unwrap().0, 401);
    // 带令牌的 status（06 #1、07 §7）：单库，转换状态是这份发布物；界面版拿的是同一份（`Serving::conversion`）。
    let token = published["token"].as_str().unwrap();
    let (code, body) = get_authorized(s.port(), "/api/v1/system/status", token).unwrap();
    assert_eq!(code, 200, "{body}");
    let status: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(status["layout"], "single", "{body}");
    assert_eq!(status["conversion"]["phase"], "PUBLISHED", "{body}");
    assert_eq!(status["conversion"]["generation"], s.generation(), "{body}");
    assert!(!s.generation().is_empty());
    assert_eq!(status["conversion"], s.conversion());
    let lease: Value =
        serde_json::from_slice(&std::fs::read(n.join("runtime/daemon.lock")).unwrap()).unwrap();
    assert_eq!(lease["nonce"], s.instance_id());
    assert_eq!(lease["layout"], "single");

    let port = s.port();
    s.stop(&*events.observer());
    assert_eq!(events.take(), [Event::Withdrawn]);
    assert!(descriptor(&n).is_none(), "the descriptor is withdrawn");
    assert!(get(port, "/health").is_none(), "nothing listens any more");

    // 第二次启动：lease 序号加一。
    let again = atm_runtime::start(&options(&n, &events)).unwrap();
    assert_eq!(again.lease_generation(), s_generation_plus_one(&lease));
    again.stop(&|_| {});
}

fn s_generation_plus_one(lease: &Value) -> u64 {
    lease["generation"].as_u64().unwrap() + 1
}

const INTERRUPTED: &str = "01J000000000000000000GEN01";

fn published_manifest(n: &std::path::Path) -> cv::Manifest {
    match cv::read_manifest(&Layout::new(n)) {
        cv::ManifestState::Present(m) => m,
        other => panic!("{other:?}"),
    }
}

/// 新装在写下 PUBLISHING 的 `M` 之后、把 staging 改名发布之前被杀（ATM-T-1239，ADR-018 r4 P2-02）：
/// 下次启动判定为 S3 `Restart`。这次尝试没有来源（`source_root` 为空），丢弃后按 S1 重新建空库。
/// 先断言真的进入了服务、发布完成，再断言来源仍是新装。
#[test]
fn a_fresh_install_killed_before_the_rename_is_installed_afresh() {
    let d = dir("fresh-before-rename");
    let n = d.join("N");
    let layout = Layout::new(&n);
    // 照 `fresh_install` 的步骤留下它在 `write_manifest` 与改名发布之间的样子：
    // 建好的空库还在 staging，`M` 停在 PUBLISHING，发布物与 `A` 都还没有。
    let done = cv::fresh_install(&layout, INTERRUPTED, T).unwrap();
    std::fs::create_dir_all(layout.staging(INTERRUPTED)).unwrap();
    std::fs::rename(layout.data(), layout.staging(INTERRUPTED).join("data")).unwrap();
    std::fs::remove_file(layout.authority()).unwrap();
    cv::write_manifest(
        &layout,
        &cv::Manifest {
            phase: cv::Phase::Publishing,
            published_at: None,
            ..done
        },
    )
    .unwrap();
    assert_eq!(
        cv::decide(&layout),
        cv::Startup::Restart {
            generation: INTERRUPTED.into()
        }
    );

    let events = Events::default();
    let s = atm_runtime::start(&options(&n, &events)).unwrap();
    // 1. 恢复后真的在服务，而且发布完成：入口按顺序开放，这一代是 PUBLISHED。
    assert_eq!(
        events.take(),
        [vec![Event::Admitted, Event::Published], ENTRIES.to_vec()].concat()
    );
    assert_eq!(s.conversion()["phase"], "PUBLISHED");
    assert_ne!(s.generation(), INTERRUPTED, "the attempt is discarded");
    let m = published_manifest(&n);
    assert_eq!(m.phase, cv::Phase::Published);
    assert_eq!(m.generation, s.generation());
    assert_eq!(cv::decide(&layout), cv::Startup::Published(m.clone()));
    assert!(descriptor(&n).is_some());
    // 2. 来源仍是新装。
    assert_eq!(m.source_root, None);
    let a = authority(&n);
    assert_eq!((a.authority.as_str(), a.by.as_str()), ("v3", "publish"));
    assert_eq!(a.generation.as_deref(), Some(s.generation()));
    assert!(!layout.staging(INTERRUPTED).exists());
    s.stop(&|_| {});
}

/// setup 拉起的启动：daemon.json 之后、调度器之前写下绑定这个事务的 SERVICE_HEALTHY 见证。
#[test]
fn a_start_from_setup_leaves_its_witness() {
    let d = dir("witness");
    let n = d.join("N");
    let events = Events::default();
    let mut o = options(&n, &events);
    o.handoff = Some(atm_runtime::Handoff {
        txn: "T1".into(),
        install_root: d.join("install"),
    });
    let s = atm_runtime::start(&o).unwrap();
    assert_eq!(
        events.take(),
        [
            Event::Admitted,
            Event::Published,
            Event::Lease,
            Event::Http,
            Event::Descriptor,
            Event::Witness,
            Event::Scheduler
        ]
    );
    let witness: Value = serde_json::from_slice(
        &std::fs::read(d.join("install/state/health/service-T1.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(witness["core"]["instanceId"], s.instance_id());
    assert_eq!(witness["generation"], s.lease_generation());
    s.stop(&|_| {});
}

/// 3.5.0 及更早的转换停在半路：另建一代照常服务，它的暂存（可能是仅存的一份）逐字节不变。
#[test]
fn a_half_done_conversion_is_a_fresh_install_that_keeps_its_staging() {
    for phase in [
        cv::Phase::Snapshot,
        cv::Phase::Import,
        cv::Phase::Verify,
        cv::Phase::Publishing,
        cv::Phase::Failed,
    ] {
        let n = dir(&format!("half-converted-{}", phase.as_str())).join("N");
        let layout = Layout::new(&n);
        let done = cv::fresh_install(&layout, INTERRUPTED, T).unwrap();
        let staged = layout.staging(INTERRUPTED);
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::rename(layout.data(), staged.join("data")).unwrap();
        std::fs::create_dir_all(staged.join("data/artifacts/P1")).unwrap();
        std::fs::write(staged.join("data/artifacts/P1/only.txt"), "the only copy").unwrap();
        std::fs::remove_file(layout.authority()).unwrap();
        cv::write_manifest(
            &layout,
            &cv::Manifest {
                phase,
                published_at: None,
                source_root: Some(r"C:\old".into()),
                ..done
            },
        )
        .unwrap();
        let before = tree(&staged);
        for _ in 0..2 {
            let s = atm_runtime::start(&options(&n, &Events::default())).unwrap();
            assert_ne!(s.generation(), INTERRUPTED);
            let m = published_manifest(&n);
            assert_eq!((m.phase, m.source_root), (cv::Phase::Published, None));
            s.stop(&|_| {});
            assert!(tree(&staged) == before, "{phase:?}: the staging changed");
        }
    }
}

/// 一个用过的数据根：建了一个项目，正常退出。返回这一代。
fn used_root(n: &std::path::Path) -> String {
    let s = atm_runtime::start(&options(n, &Events::default())).unwrap();
    let (svc, _) = s.service().unwrap();
    let project = atm_service::project::CreateProjectRequest {
        code: Some("KEEP".into()),
        ..atm_service::project::CreateProjectRequest::new("用户的项目")
    };
    svc.create_project(&user(), project).unwrap();
    drop(svc);
    let generation = s.generation().to_owned();
    s.stop(&|_| {});
    generation
}

fn has_project(s: &atm_runtime::Serving) -> bool {
    let (svc, _) = s.service().unwrap();
    svc.ui_project(&user(), "KEEP").is_ok()
}

/// 弄坏清单的几种样子（ATM-T-1378）；`seal` 是之前的版本隔离到一半留下的意图，库还没移走。
fn damage_manifest(layout: &Layout, case: &str) {
    match case {
        "missing" => std::fs::remove_file(layout.manifest()).unwrap(),
        "corrupt" => std::fs::write(layout.manifest(), b"{half").unwrap(),
        "other-generation" => {
            let m = cv::Manifest {
                generation: "01K0000000000000000000000X".into(),
                ..published_manifest(&layout.root)
            };
            cv::write_manifest(layout, &m).unwrap();
        }
        "never-published" => {
            let m = cv::Manifest {
                phase: cv::Phase::Import,
                published_at: None,
                ..published_manifest(&layout.root)
            };
            cv::write_manifest(layout, &m).unwrap();
        }
        "seal" => {
            let intent = serde_json::json!({"kind": "quarantine", "name": "unknown-x"});
            std::fs::write(layout.runtime().join("seal.json"), intent.to_string()).unwrap();
        }
        _ => {}
    }
}

/// ATM-T-1378：账本完好就服务它。清单缺失、损坏、记着另一代或停在半路都一样：不挪走、不建空库，按库把清单与权威记录写回来。
#[test]
fn a_readable_ledger_is_served_whatever_its_manifest_says() {
    for case in [
        "missing",
        "corrupt",
        "other-generation",
        "never-published",
        "seal",
    ] {
        let n = dir(&format!("manifest-{case}")).join("N");
        let generation = used_root(&n);
        let layout = Layout::new(&n);
        damage_manifest(&layout, case);

        let events = Events::default();
        let s = atm_runtime::start(&options(&n, &events)).unwrap_or_else(|e| panic!("{case}: {e}"));
        assert_eq!(s.generation(), generation, "{case}");
        assert!(has_project(&s), "{case}: the project is gone");
        let mut expected = vec![Event::Admitted];
        expected.extend((case != "seal").then_some(Event::Published));
        expected.extend(ENTRIES);
        assert_eq!(events.take(), expected, "{case}");
        s.stop(&|_| {});

        assert!(!n.join("quarantine").exists(), "{case}");
        let m = published_manifest(&n);
        assert_eq!(
            (m.phase, &m.generation),
            (cv::Phase::Published, &generation)
        );
        let a = authority(&n);
        assert_eq!((&*a.authority, a.generation), ("v3", Some(generation)));
        assert_eq!(cv::decide(&layout), cv::Startup::Published(m));
    }
}

/// 清单写不进去（被别的程序占着）不挡服务；下次启动写回来。
#[test]
fn a_manifest_that_cannot_be_written_does_not_stop_the_service() {
    use atm_install_state::durable::{Op, inject};
    let d = dir("manifest-locked");
    let n = d.join("N");
    let generation = used_root(&n);
    let layout = Layout::new(&n);
    damage_manifest(&layout, "missing");
    let target = layout.manifest();
    let locked = Box::new(move |op: &Op| match op {
        Op::Move { to, .. } if *to == target => Some(std::io::Error::other("in use")),
        _ => None,
    });
    let s = inject(locked, || {
        atm_runtime::start(&options(&n, &Events::default()))
    })
    .unwrap();
    assert_eq!(s.generation(), generation);
    assert!(has_project(&s));
    s.stop(&|_| {});
    assert_eq!(cv::read_manifest(&layout), cv::ManifestState::Missing);
    let s = atm_runtime::start(&options(&n, &Events::default())).unwrap();
    assert!(has_project(&s));
    s.stop(&|_| {});
    assert_eq!(published_manifest(&n).generation, generation);
}

/// F7：同一个 `N` 只有一个实例拿得到准入。
#[test]
fn a_second_instance_is_refused() {
    let d = dir("second");
    let n = d.join("N");
    let events = Events::default();
    let s = atm_runtime::start(&options(&n, &events)).unwrap();
    assert!(matches!(
        atm_runtime::start(&options(&n, &Events::default())),
        Err(BootError::AlreadyRunning)
    ));
    s.stop(&|_| {});
}

/// W4i peer r1 P1-02：直接丢弃 `Serving`（不调 `stop`，例如作用域退出、错误返回）：丢弃返回时旧的 `/health` 已经
/// 不答、daemon.json 已撤、准入已放，下一个实例这时才能起来，两个实例不会同时服务。
#[test]
fn dropping_a_serving_closes_everything_before_the_admission_goes() {
    let d = dir("boot-drop");
    let n = d.join("N");
    let first = atm_runtime::start(&options(&n, &Events::default())).unwrap();
    let port = first.port();
    assert_eq!(get(port, "/health").map(|r| r.0), Some(200));
    drop(first);
    assert!(admission_released(&n));
    assert_eq!(get(port, "/health"), None, "the old HTTP still answers");
    assert!(!n.join("runtime").join("daemon.json").exists());

    let next = atm_runtime::start(&options(&n, &Events::default())).unwrap();
    if next.port() != port {
        assert_eq!(get(port, "/health"), None);
    }
    next.stop(&|_| {});
}

/// W4i peer r2 补查：入口发布到一半（HTTP 已开、daemon.json 已写）出错或 panic 时，`start` 返回之前就把
/// 已开的入口撤干净：旧端口不再答 `/health`，daemon.json 不留给 Agent，准入随之释放，下一个实例照常起来。
/// 出错用安装根的 `state` 是个文件（写不了见证）；panic 用 observe 在 `Descriptor` 时 panic。
#[test]
fn a_publish_that_fails_halfway_leaves_no_entry_behind() {
    use std::sync::{Arc, Mutex};
    for panics in [false, true] {
        let d = dir(if panics {
            "boot-half-panic"
        } else {
            "boot-half-error"
        });
        let n = d.join("N");
        let install = d.join("install");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(
            install.join(atm_install_state::STATE_DIR),
            b"not a directory",
        )
        .unwrap();
        let port = Arc::new(Mutex::new(None));
        let mut o = options(&n, &Events::default());
        o.handoff = (!panics).then(|| atm_runtime::Handoff {
            txn: "T1".into(),
            install_root: install.clone(),
        });
        let (seen, nn) = (port.clone(), n.clone());
        o.observe = Arc::new(move |e| {
            if e == Event::Descriptor {
                let endpoint = descriptor(&nn).unwrap()["endpoint"]
                    .as_str()
                    .unwrap()
                    .to_string();
                let p: u16 = endpoint.rsplit(':').next().unwrap().parse().unwrap();
                assert_eq!(get(p, "/health").map(|r| r.0), Some(200));
                *seen.lock().unwrap() = Some(p);
                if panics {
                    panic!("observer fails after the descriptor");
                }
            }
        });
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| atm_runtime::start(&o)));
        match (&result, panics) {
            (Err(_), true) => {}
            (Ok(Err(BootError::Failed(_))), false) => {}
            _ => panic!("panics={panics}: unexpected outcome"),
        }
        drop(result);
        let p = port.lock().unwrap().expect("the descriptor was written");
        assert_eq!(
            get(p, "/health"),
            None,
            "panics={panics}: the HTTP still answers"
        );
        assert!(
            descriptor(&n).is_none(),
            "panics={panics}: daemon.json left behind"
        );
        assert!(admission_released(&n));
        let next = atm_runtime::start(&options(&n, &Events::default())).unwrap();
        next.stop(&|_| {});
    }
}

/// W4i peer r3 P1-01：持久状态里拼进路径的名字不是单独一层时不跟随，写入、移动都留在 N 里。
/// `M` 的 generation 是 `..\..\outside`：`M` 按损坏处理，照常服务原来的库，不会拿它拼路径；N 外面什么也没有多出来。
#[test]
fn names_persisted_in_n_never_lead_outside_it() {
    let d = dir("boot-names-generation");
    let n = d.join("N");
    let outside = d.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let generation = used_root(&n);
    let layout = Layout::new(&n);
    let mut m: Value = serde_json::from_slice(&std::fs::read(layout.manifest()).unwrap()).unwrap();
    m["generation"] = Value::from(r"..\..\outside");
    std::fs::write(layout.manifest(), m.to_string()).unwrap();
    let beside = || -> Vec<_> {
        std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect()
    };
    let before = beside();
    let s = atm_runtime::start(&options(&n, &Events::default())).unwrap();
    assert_eq!(s.generation(), generation);
    assert!(has_project(&s));
    s.stop(&|_| {});
    assert_eq!(beside(), before, "something was written next to N");
    assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
    assert_eq!(published_manifest(&n).generation, generation);
}

/// W4i peer r3 P1-01：进程内的 `start` 在任何写入之前核对 txn：不是单独一层就失败，N 都不建。
#[test]
fn a_txn_that_is_not_one_name_is_refused_before_admission() {
    let d = dir("boot-bad-txn");
    let n = d.join("N");
    for txn in [r"x\..\..\outside", "..", r"C:\x", "CON"] {
        let mut o = options(&n, &Events::default());
        o.handoff = Some(atm_runtime::Handoff {
            txn: txn.into(),
            install_root: d.join("install"),
        });
        assert!(
            matches!(atm_runtime::start(&o), Err(BootError::Failed(_))),
            "{txn}"
        );
        assert!(!n.exists() && !d.join("install").exists(), "{txn}");
    }
}

/// W6b（03 §2.5 R3、R4）：离线恢复做到一半（意图文件在）时不启动、一个入口都不开；做完之后的第一次启动
/// 先收尾——推进范围世代、记一条 `database.recovered`、删掉标记——再开放入口。
#[test]
fn an_offline_recovery_is_settled_before_serving() {
    use atm_store::recover::{self, RecoverOptions, Step};
    let d = dir("offline-recovery");
    let n = d.join("N");
    atm_runtime::start(&options(&n, &Events::default()))
        .unwrap()
        .stop(&|_| {});
    let layout = Layout::new(&n);
    let store = atm_store::Store::open(&layout.database(), atm_store::Config::default()).unwrap();
    let id = atm_store::backup::create_backup(
        &store,
        &n.join("backups"),
        "MANUAL",
        "2026-10-10T00:00:00.000Z",
    )
    .unwrap()
    .id;
    drop(store);
    let o = RecoverOptions {
        at: "2026-10-10T01:00:00.000Z",
        pin_until: "2026-11-10T01:00:00.000Z",
    };
    recover::recover_with(&layout, &id, o, &mut |s| s != Step::Quarantined).unwrap_err();

    let events = Events::default();
    match atm_runtime::start(&options(&n, &events)) {
        Err(BootError::Failed(why)) => {
            assert!(why.contains("unfinished") && why.contains(&id), "{why}")
        }
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("started with an unfinished recovery"),
    }
    assert_eq!(events.take(), [Event::Admitted]);
    assert!(descriptor(&n).is_none());

    recover::recover(&layout, &id, o).unwrap();
    assert!(n.join("runtime").join(recover::MARKER).is_file());
    let s = atm_runtime::start(&options(&n, &Events::default())).unwrap();
    assert!(!n.join("runtime").join(recover::MARKER).exists());
    let (svc, _) = s.service().unwrap();
    let recovered: i64 = svc
        .store()
        .read(|tx| {
            tx.query_row(
                "SELECT count(*) FROM global_feed WHERE type = 'database.recovered' AND aggregate_id = ?1",
                [&id],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(recovered, 1);
    drop(svc);
    s.stop(&|_| {});
}

/// 服务第一次打开发布物（DELETE 切 WAL）时被杀，留下热回滚日志：下次启动拿到准入后先回滚，照常服务，
/// 不判成 Damaged（W8 关口第 3 次完整发布链之后的掉电复现）。
#[test]
fn a_hot_journal_is_rolled_back_before_the_publication_is_judged() {
    let d = dir("hot-journal");
    let n = d.join("N");
    atm_runtime::start(&options(&n, &Events::default()))
        .unwrap()
        .stop(&|_| {});
    let layout = Layout::new(&n);
    let generation = match cv::read_manifest(&layout) {
        cv::ManifestState::Present(m) => m.generation,
        other => panic!("{other:?}"),
    };
    let db = layout.database();
    {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode = DELETE;")
            .unwrap();
    }
    // 副本上开一个不提交的写事务，脏页溢写进主文件；趁事务还开着把主文件与日志拷回，等于这一刻被杀。
    let side = d.join("side.sqlite");
    std::fs::copy(&db, &side).unwrap();
    let c = rusqlite::Connection::open(&side).unwrap();
    c.execute_batch(
        "PRAGMA cache_size = 1; BEGIN IMMEDIATE; CREATE TABLE hot_journal_probe(x);
         UPDATE app_meta SET generation = 'NOT-COMMITTED';",
    )
    .unwrap();
    for _ in 0..2000 {
        c.execute(
            "INSERT INTO hot_journal_probe VALUES (?1)",
            [&"y".repeat(500)],
        )
        .unwrap();
    }
    let journal = std::path::PathBuf::from(format!("{}-journal", db.display()));
    std::fs::copy(&side, &db).unwrap();
    std::fs::copy(d.join("side.sqlite-journal"), &journal).unwrap();
    drop(c);

    let s = atm_runtime::start(&options(&n, &Events::default())).unwrap();
    assert!(!journal.exists(), "the hot journal was rolled back");
    assert!(descriptor(&n).is_some());
    s.stop(&|_| {});
    let c = rusqlite::Connection::open(&db).unwrap();
    let g: String = c
        .query_row("SELECT generation FROM app_meta", [], |r| r.get(0))
        .unwrap();
    assert_eq!(g, generation);
    let probe: i64 = c
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'hot_journal_probe'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(probe, 0, "the uncommitted write survived");
}

/// W8f-3 掉电演练：已发布的库读不出时不服务、不隔离、不建空库（否则 3.0 的写入悄悄消失，备份也因 generation
/// 换了而用不上）。启动以 Damaged 结束、放掉准入，再启动还是一样；`atm recover --offline` 从这一代的备份恢复后照常服务。
///
/// 清单完好、缺失、损坏都一样（ATM-T-1378）。
#[test]
fn a_damaged_database_waits_for_an_offline_recovery() {
    use atm_store::recover::{self, RecoverOptions};
    for case in ["intact", "missing", "corrupt"] {
        let d = dir(&format!("damaged-database-{case}"));
        let n = d.join("N");
        let generation = used_root(&n);
        let layout = Layout::new(&n);
        let store =
            atm_store::Store::open(&layout.database(), atm_store::Config::default()).unwrap();
        let backups = n.join("backups");
        let id = atm_store::backup::create_backup(&store, &backups, "MANUAL", T)
            .unwrap()
            .id;
        drop(store);
        let mut bytes = std::fs::read(layout.database()).unwrap();
        bytes[..100].fill(0x5a);
        std::fs::write(layout.database(), &bytes).unwrap();
        damage_manifest(&layout, case);
        let manifest = std::fs::read(layout.manifest()).ok();

        for _ in 0..2 {
            let events = Events::default();
            match atm_runtime::start(&options(&n, &events)) {
                Err(BootError::Damaged {
                    generation: g,
                    reason,
                }) => {
                    assert_eq!(g, generation, "{case}");
                    assert!(reason.contains("cannot be read"), "{case}: {reason}");
                }
                Err(other) => panic!("{case}: {other}"),
                Ok(_) => panic!("{case}: served a database that cannot be read"),
            }
            assert_eq!(events.take(), [Event::Admitted], "{case}");
            assert!(descriptor(&n).is_none(), "{case}");
            assert!(!n.join("quarantine").exists(), "{case}: it was moved away");
            assert_eq!(std::fs::read(layout.database()).unwrap(), bytes, "{case}");
            assert_eq!(std::fs::read(layout.manifest()).ok(), manifest, "{case}");
            assert_eq!(cv::read_damaged(&layout), None, "only the host records it");
        }

        let o = RecoverOptions {
            at: "2026-12-02T01:00:00.000Z",
            pin_until: "2027-01-02T01:00:00.000Z",
        };
        recover::recover(&layout, &id, o).unwrap();
        let s = atm_runtime::start(&options(&n, &Events::default())).unwrap();
        assert_eq!(s.generation(), generation, "{case}");
        assert!(has_project(&s), "{case}");
        s.stop(&|_| {});
        assert_eq!(published_manifest(&n).generation, generation, "{case}");
    }
}

/// W8h：宿主判定读不出时留下的 `runtime\damaged.json`，在这一代又能读时由启动删掉。运行时自己判定 Damaged 时不写它（宿主重试过还不行才写）。
#[test]
fn a_leftover_damaged_state_is_cleared_once_the_generation_is_readable() {
    let d = dir("damaged-cleared");
    let n = d.join("N");
    let layout = Layout::new(&n);
    atm_runtime::start(&options(&n, &Events::default()))
        .unwrap()
        .stop(&|_| {});
    cv::enter_damaged(
        &layout,
        "G",
        "file is not a database",
        "2026-10-14T00:00:00.000Z",
        None,
    )
    .unwrap();
    atm_runtime::start(&options(&n, &Events::default()))
        .unwrap()
        .stop(&|_| {});
    assert_eq!(cv::read_damaged(&layout), None, "serving clears it");
}

/// 宿主正在退出（`may_open` 答 false）：入口一样都不开——没有 lease、HTTP、daemon.json，也没有观察到 Lease；
/// 启动以失败结束、放掉准入，下一次照常开放（peer W6 r9 P2-01）。
#[test]
fn a_host_that_is_exiting_opens_no_entry() {
    let d = dir("may-open-refused");
    let n = d.join("N");
    let events = Events::default();
    let mut o = options(&n, &events);
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = asked.clone();
    o.may_open = Some(std::sync::Arc::new(move || {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        false
    }));
    match atm_runtime::start(&o) {
        Err(BootError::Failed(why)) => assert!(why.contains("exiting"), "{why}"),
        Ok(_) => panic!("the entries opened"),
        Err(other) => panic!("{other}"),
    }
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(descriptor(&n).is_none(), "daemon.json written");
    let files = runtime_files(&n);
    assert!(
        !files
            .iter()
            .any(|f| f == "daemon.json" || f == "daemon.lock"),
        "{files:?}"
    );
    assert!(!events.seen().contains(&Event::Lease));
    o.may_open = None;
    let s = atm_runtime::start(&o).unwrap();
    assert!(descriptor(&n).is_some());
    s.stop(&|_| {});
}
