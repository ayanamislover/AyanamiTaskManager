//! 应用远端修改之后的派生重算（WI-05 最小，ATM-D-796）：两个世界各是一台电脑（同一个空间、不同 site、项目 PA
//! 在捕获），A 的发件表原样交给 B 的应用器。B 上的进度、复核生效状态、搜索文档要与 A 算出来的一致，与到达顺序
//! 无关。

mod support;

use atm_domain::work::Operation;
use atm_service::memory::{ProgressRequest, RecordRequest};
use atm_service::work::{CreateItem, NewChecklist};
use atm_store::sync::apply::{self, Ctx, Incoming, Report};
use atm_store::sync::outbox;
use support::*;

/// 加入空间（site 各不相同），项目 PA 开 base 与 records。
fn join(w: &World, site: u16) {
    w.exec(&format!(
        "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
           VALUES (1, 'SP', 'pc-00000000000{site}', {site}, '{:016x}', 1, '0000000000000000', 'ACTIVE', '{T0}');
         INSERT INTO sync_scope VALUES ('PA', 'base'), ('PA', 'records');",
        0x5a5a_0000_0000_0000u64 + u64::from(site)
    ));
}

/// 发件表里 `seq > after` 的记录 `(项目, stream, 记录)`，按 seq。
fn sent(w: &World, after: i64) -> Vec<(String, String, Incoming)> {
    let rows: Vec<(String, String, String)> = w
        .svc
        .store()
        .read(|tx| {
            tx.prepare(
                "SELECT project_id, stream, tx_json FROM sync_outbox WHERE seq > ?1 ORDER BY seq",
            )?
            .query_map([after], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()
        })
        .unwrap();
    rows.into_iter()
        .map(|(p, s, j)| {
            let (rec, blocks) = outbox::wire(&j).unwrap();
            let blocks = blocks.into_iter().map(Some).collect();
            (p, s, Incoming { rec, blocks })
        })
        .collect()
}

fn last_seq(w: &World) -> i64 {
    w.count("SELECT coalesce(max(seq), 0) FROM sync_outbox")
}

/// 交给 `to` 的应用器（另开一条注册了钩子的连接；投影函数是进程级的，服务构造时已经装上）。
fn deliver(to: &World, records: &[(String, String, Incoming)]) -> Report {
    let mut c = atm_store::open(&to.dir.join("atm.sqlite")).unwrap();
    let ctx = Ctx::now();
    let tx = c.transaction().unwrap();
    for (p, s, inc) in records {
        apply::receive(&tx, p, s, inc, &ctx).unwrap();
    }
    tx.commit().unwrap();
    apply::apply_ready(&mut c, &ctx).unwrap()
}

/// 派生数据：每个任务的 `(id, status, computed_progress, progress_source)`，与全部搜索文档（不含时间）。
fn derived(w: &World) -> (Vec<String>, Vec<String>) {
    w.svc
        .store()
        .read(|tx| {
            let tasks = tx
                .prepare(
                    "SELECT id || '|' || status || '|' || computed_progress || '|' || progress_source
                       FROM work_items WHERE project_id = 'PA' ORDER BY id",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let docs = tx
                .prepare(
                    "SELECT entity_type || '|' || entity_id || '|' || entity_key || '|' || title || '|' || body
                       FROM search_docs WHERE project_id = 'PA' ORDER BY entity_type, entity_id",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok::<_, rusqlite::Error>((tasks, docs))
        })
        .unwrap()
}

/// 全文索引里能搜到的 `(种类, 编号)`。
fn found(w: &World, phrase: &str) -> Vec<String> {
    let sql = format!(
        "SELECT d.entity_type || ' ' || d.entity_key FROM search_fts f JOIN search_docs d ON d.doc_id = f.rowid
          WHERE search_fts MATCH '\"{phrase}\"' AND d.project_id = 'PA' ORDER BY 1"
    );
    w.svc
        .store()
        .read(|tx| {
            tx.prepare(&sql)?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap()
}

fn child(title: &str, parent: &str) -> CreateItem {
    CreateItem {
        parent_key: Some(parent.into()),
        ..item(title)
    }
}

/// A 上：父任务带两个子任务，一个完成、一个带检查项开工了，另有一条进度与一条记录。
fn work_on_a(a: &World) {
    let parent = a.task("接力的父任务");
    let r = a
        .create_as(
            &agent(),
            Some("S1"),
            vec![
                child("先做完的子任务", &parent),
                CreateItem {
                    checklist: ["第一步", "第二步"]
                        .into_iter()
                        .map(|t| NewChecklist {
                            title: t.into(),
                            evidence_required: false,
                            weight: None,
                        })
                        .collect(),
                    ..child("做到一半的子任务", &parent)
                },
            ],
        )
        .unwrap();
    let done = r.result["items"][0]["key"].as_str().unwrap().to_owned();
    let half = r.result["items"][1]["key"].as_str().unwrap().to_owned();
    a.s1(p(&done, Operation::Complete)).unwrap();
    a.s1(p(&half, Operation::Start)).unwrap();
    a.svc
        .add_progress(
            &agent(),
            &a.target(Some("S1")),
            ProgressRequest::task(&half, "接力进度：数据库迁移写完了"),
        )
        .unwrap();
    a.svc
        .create_record(
            &agent(),
            &a.target(Some("S1")),
            RecordRequest {
                detail: "两台电脑接力时只用一台".into(),
                ..RecordRequest::new("DECISION", "接力决定", "按顺序接力")
            },
        )
        .unwrap();
}

/// 主路径：A 的修改交给 B，B 的进度、搜索文档与 A 逐行相同；正反两种到达顺序结果一样；重复交付什么都不变。
#[test]
fn derived_data_on_the_receiving_machine_matches_the_sender_in_any_arrival_order() {
    let a = world("sync-derive-a");
    let forward = world("sync-derive-b1");
    let reverse = world("sync-derive-b2");
    join(&a, 1);
    join(&forward, 2);
    join(&reverse, 3);
    work_on_a(&a);
    let records = sent(&a, 0);
    assert!(records.len() >= 5, "{}", records.len());

    let r = deliver(&forward, &records);
    assert_eq!((r.staged, r.paused), (0, false), "{r:?}");
    let mut backwards: Vec<_> = records.iter().rev().cloned().collect();
    // 倒序到达：建父任务的第一个事务最后到，在它之前到的、引用它的事务先因外键暂存，它到了再一起应用。
    let first = backwards.split_off(backwards.len() - 1);
    let r = deliver(&reverse, &backwards);
    assert!(
        r.staged > 0,
        "later transactions wait for what they refer to: {r:?}"
    );
    let r = deliver(&reverse, &first);
    assert_eq!(r.staged, 0, "{r:?}");

    let expected = derived(&a);
    assert!(
        expected.0.iter().any(|t| t.ends_with("|50.0|CHILDREN")),
        "the parent is half done on A: {:?}",
        expected.0
    );
    assert_eq!(derived(&forward), expected);
    assert_eq!(derived(&reverse), expected);
    for w in [&forward, &reverse] {
        assert_eq!(
            found(w, "做到一半"),
            ["PROGRESS ATM-T-0003", "WORK_ITEM ATM-T-0003"]
        );
        assert_eq!(found(w, "数据库迁移"), ["PROGRESS ATM-T-0003"]);
        assert_eq!(found(w, "只用一台"), ["RECORD ATM-D-001"]);
    }

    // 重复交付：已应用的跳过，派生数据不变。
    let r = deliver(&forward, &records);
    assert_eq!(r.applied, 0);
    assert_eq!(derived(&forward), expected);
}

/// 复核生效状态的投影关着（`GATE_PROJECTION`，ATM-D-796）：两台各自离线，A 把任务完成，B 同时在它上面记了一个
/// 阻塞。合并之后两边的原始头都是 A 的 DONE：两边的本机行都保持原始状态 DONE（不投成 VERIFYING），彼此一致，
/// 进度 100；B 记的阻塞照常到了 A。
#[test]
fn a_merged_done_with_an_active_blocker_keeps_its_raw_state_on_both_machines() {
    let a = world("sync-derive-gate-a");
    let b = world("sync-derive-gate-b");
    join(&a, 1);
    join(&b, 2);
    let key = a.task("两边各改一下");
    a.s1(p(&key, Operation::Start)).unwrap();
    let r = deliver(&b, &sent(&a, 0));
    assert_eq!(r.staged, 0, "{r:?}");
    let (a0, b0) = (last_seq(&a), last_seq(&b));
    // S1 是 A 的 session，同步到 B 之后在 B 上只读（评审 min-r2 R2-5）；B 用自己的 S2 写。
    b.svc
        .add_progress(
            &agent(),
            &b.target(Some("S2")),
            ProgressRequest {
                blocker: Some("等外部接口".into()),
                ..ProgressRequest::task(&key, "卡住了")
            },
        )
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    a.s1(p(&key, Operation::Complete)).unwrap();
    assert_eq!(status(&a, &key), "DONE");

    let r = deliver(&b, &sent(&a, a0));
    assert_eq!(r.staged, 0, "{r:?}");
    let r = deliver(&a, &sent(&b, b0));
    assert_eq!(r.staged, 0, "{r:?}");
    for w in [&a, &b] {
        assert_eq!(status(w, &key), "DONE");
        assert_eq!(w.col(&key, "phase"), "DONE");
        assert_ne!(w.col(&key, "completed_at"), serde_json::Value::Null);
        assert_eq!(w.col(&key, "computed_progress").as_f64(), Some(100.0));
        assert_eq!(
            w.count("SELECT count(*) FROM blockers WHERE project_id = 'PA' AND status = 'ACTIVE'"),
            1
        );
    }
    assert_eq!(derived(&a).0, derived(&b).0);
}

/// 评审 min-r1 R1-1：A 的 Agent 领取并开工、B 同步到；A 离线期间用户在 B 上把任务做完；回到 A，Agent 读一次
/// （读也续租）。纯续租不发新版本，所以合并之后两边都是 B 的 DONE、进度 100、领取已清除。
#[test]
fn a_lease_renewed_by_a_read_while_offline_does_not_undo_the_other_computers_done() {
    let a = world("sync-derive-lease-a");
    let b = world("sync-derive-lease-b");
    join(&a, 1);
    join(&b, 2);
    let key = a.task("离线续租的任务");
    a.s1(p(&key, Operation::Claim)).unwrap();
    a.s1(p(&key, Operation::Start)).unwrap();
    assert_eq!(deliver(&b, &sent(&a, 0)).staged, 0);
    let (a0, b0) = (last_seq(&a), last_seq(&b));
    let v = b.version(&key);
    b.patch_as(&user(), None, vec![p(&key, Operation::Complete).version(v)])
        .unwrap();
    assert_eq!(status(&b, &key), "DONE");
    std::thread::sleep(std::time::Duration::from_millis(5));
    let lease = a.col(&key, "claim_lease_until");
    a.svc.touch_session(&agent(), "S1").unwrap();
    assert_ne!(
        a.col(&key, "claim_lease_until"),
        lease,
        "the read renewed the lease"
    );
    assert_eq!(last_seq(&a), a0, "a pure renewal is not published");

    deliver(&a, &sent(&b, b0));
    deliver(&b, &sent(&a, a0));
    for w in [&a, &b] {
        assert_eq!(status(w, &key), "DONE");
        assert_eq!(w.col(&key, "computed_progress").as_f64(), Some(100.0));
        assert_eq!(
            w.col(&key, "claimed_by_session_id"),
            serde_json::Value::Null
        );
    }
}

/// 评审 min-r1 R1-5：超时扫描只关本机的 session。别的电脑同步过来的 session（`origin_site` 非空）没有本机心跳，
/// 本机不能判它超时、写关闭再同步回去。夹具里的 session 心跳都早就旧了：本机的照常关掉（对照），远端的不动。
#[test]
fn the_stale_session_sweep_leaves_sessions_from_other_computers_alone() {
    use atm_domain::principal::{JobId, Principal};
    let w = world("sync-derive-sweep");
    w.exec("UPDATE agent_sessions SET origin_site = 1 WHERE id = 'SX'");
    let report = w
        .svc
        .sweep_sessions(
            &Principal::system_job(JobId::StartupRecover),
            atm_service::session::SweepPolicy::default(),
            &|_: &str| None,
        )
        .unwrap();
    let closed: Vec<&str> = report.closed.iter().map(|c| c.1.as_str()).collect();
    assert!(closed.contains(&"S1"), "{closed:?}");
    assert!(!closed.contains(&"SX"), "{closed:?}");
    assert_eq!(w.session("SX", "connection_state"), "ONLINE");
    assert_eq!(w.session("SX", "closed_at"), serde_json::Value::Null);
}

/// 评审 min-r1 R1-6：Y 是在 X 的工作中发现的，Y 的搜索正文里写着 X 的标题。A 把 X 改名，B 收到之后 Y 的文档
/// 也要换成新标题：两台电脑用新、旧关键词搜到的结果相同。
#[test]
fn renaming_a_task_refreshes_the_search_text_of_what_was_discovered_from_it() {
    let a = world("sync-derive-rename-a");
    let b = world("sync-derive-rename-b");
    join(&a, 1);
    join(&b, 2);
    let x = a.task("旧接口迁移");
    let r = a
        .create_as(
            &agent(),
            Some("S1"),
            vec![CreateItem {
                discovered_from: Some(x.clone()),
                ..item("顺手发现的问题")
            }],
        )
        .unwrap();
    let y = r.result["items"][0]["key"].as_str().unwrap().to_owned();
    assert_eq!(deliver(&b, &sent(&a, 0)).staged, 0);
    let a0 = last_seq(&a);
    let v = a.version(&x);
    a.s1(edit(
        &x,
        v,
        atm_service::work::EditFields {
            title: Some("新协议迁移".into()),
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(deliver(&b, &sent(&a, a0)).staged, 0);
    for w in [&a, &b] {
        assert_eq!(
            found(w, "新协议迁移"),
            [format!("WORK_ITEM {x}"), format!("WORK_ITEM {y}")]
        );
        assert!(
            found(w, "旧接口迁移").is_empty(),
            "{:?}",
            found(w, "旧接口迁移")
        );
    }
}

/// 评审 min-r2 R2-4：A 的 Agent 领取并开工，B 同步到；用户在 B 上只改了标题；A 这边 Agent 读一次（续租，纯续租
/// 不发新版本）。B 的改名到了 A：标题换成新的，领取还是 A 本机的同一个 session，A 刚续的租约不能被退回去。
#[test]
fn a_title_change_from_the_other_computer_keeps_the_lease_this_computer_just_renewed() {
    let a = world("sync-derive-keep-lease-a");
    let b = world("sync-derive-keep-lease-b");
    join(&a, 1);
    join(&b, 2);
    let key = a.task("续租之后改标题");
    a.s1(p(&key, Operation::Claim)).unwrap();
    a.s1(p(&key, Operation::Start)).unwrap();
    assert_eq!(deliver(&b, &sent(&a, 0)).staged, 0);
    let b0 = last_seq(&b);
    let v = b.version(&key);
    b.patch_as(
        &user(),
        None,
        vec![edit(
            &key,
            v,
            atm_service::work::EditFields {
                title: Some("另一台电脑改的标题".into()),
                ..Default::default()
            },
        )],
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let lease = a.col(&key, "claim_lease_until");
    a.svc.touch_session(&agent(), "S1").unwrap();
    let renewed = a.col(&key, "claim_lease_until");
    assert_ne!(renewed, lease, "the read renewed the lease");

    let r = deliver(&a, &sent(&b, b0));
    assert_eq!(r.staged, 0, "{r:?}");
    assert_eq!(a.col(&key, "title"), "另一台电脑改的标题");
    assert_eq!(status(&a, &key), "IN_PROGRESS");
    assert_eq!(a.col(&key, "claimed_by_session_id"), "S1");
    assert_eq!(a.col(&key, "claim_lease_until"), renewed);
}

/// 评审 min-r2 R2-5：别的电脑同步过来的 session（`origin_site` 非空）在本机只是历史。同 agent、同目录的
/// `resume:true` 不会接回它；指名接回报 `REMOTE_SESSION`；指名接续开一个本机的新 session；拿它写入被拒；
/// 拿它读不续租。它的行一个字都不变（不写客户端身份、心跳、关闭），也就不会同步回它自己的电脑。
#[test]
fn a_session_from_the_other_computer_is_never_taken_over_here() {
    use atm_domain::error::ErrorCode;
    use atm_service::session::{BeginRequest, ProjectSelector, Resume};
    let w = world("sync-derive-remote-session");
    w.exec("UPDATE agent_sessions SET origin_site = 1 WHERE id = 'SX'");
    let before = |c: &str| w.session("SX", c);
    let row = [
        "connection_state",
        "heartbeat_at",
        "client_identity",
        "closed_at",
        "version",
    ]
    .map(before);
    let req = |edit: &dyn Fn(&mut BeginRequest)| {
        let mut r = BeginRequest {
            selector: ProjectSelector {
                code: Some("ATM".into()),
                ..ProjectSelector::default()
            },
            resume: Some(Resume::Yes),
            ..BeginRequest::new("codex")
        };
        edit(&mut r);
        r
    };
    let sid =
        |r: &atm_service::write::Written| r.result["session"]["id"].as_str().unwrap().to_owned();

    let resumed = w.svc.begin(&agent(), req(&|_| {})).unwrap();
    assert_ne!(sid(&resumed), "SX", "{}", resumed.result);

    let e = w
        .svc
        .begin(&agent(), req(&|r| r.session = Some("SX".into())))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::SESSION_NOT_FOUND);
    assert_eq!(e.details["reason"], "REMOTE_SESSION");

    let next = w
        .svc
        .begin(
            &agent(),
            req(&|r| r.predecessor_session_id = Some("SX".into())),
        )
        .unwrap();
    assert_ne!(sid(&next), "SX");
    assert_eq!(w.session(&sid(&next), "predecessor_session_id"), "SX");

    let e = w
        .create_as(&agent(), Some("SX"), vec![item("拿远端 session 写")])
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::SESSION_NOT_FOUND);
    assert_eq!(e.details["reason"], "REMOTE_SESSION");
    w.svc.touch_session(&agent(), "SX").unwrap();

    let after = [
        "connection_state",
        "heartbeat_at",
        "client_identity",
        "closed_at",
        "version",
    ]
    .map(|c| w.session("SX", c));
    assert_eq!(after, row);
}

/// 评审 min-r3 R3-2：A 的 Agent 领取并开工，B 同步到；用户在 B 上提交验收（IN_PROGRESS → VERIFYING，领取人不变）；
/// A 这边 Agent 读一次（续租，不发新版本）。B 的状态组到了 A：状态照常变成 VERIFYING，领取人还是 A 本机的 S1，
/// 本机刚续的更晚的租约不回退。改领取人的（远端完成清除领取）见上面的离线续租用例。
#[test]
fn a_verify_from_the_other_computer_keeps_the_later_local_lease() {
    let a = world("sync-derive-verify-lease-a");
    let b = world("sync-derive-verify-lease-b");
    join(&a, 1);
    join(&b, 2);
    let key = a.task("提交验收之后的租约");
    a.s1(p(&key, Operation::Claim)).unwrap();
    a.s1(p(&key, Operation::Start)).unwrap();
    assert_eq!(deliver(&b, &sent(&a, 0)).staged, 0);
    let b0 = last_seq(&b);
    let v = b.version(&key);
    b.patch_as(&user(), None, vec![p(&key, Operation::Verify).version(v)])
        .unwrap();
    assert_eq!(status(&b, &key), "VERIFYING");
    assert_eq!(b.col(&key, "claimed_by_session_id"), "S1");
    std::thread::sleep(std::time::Duration::from_millis(5));
    let lease = a.col(&key, "claim_lease_until");
    a.svc.touch_session(&agent(), "S1").unwrap();
    let renewed = a.col(&key, "claim_lease_until");
    assert_ne!(renewed, lease, "the read renewed the lease");

    let r = deliver(&a, &sent(&b, b0));
    assert_eq!(r.staged, 0, "{r:?}");
    assert_eq!(status(&a, &key), "VERIFYING");
    assert_eq!(a.col(&key, "claimed_by_session_id"), "S1");
    assert_eq!(a.col(&key, "claim_lease_until"), renewed);
}

/// 本机能看见的、远端会话守卫要保护的一切：任务的领取、会话行、事件、发件表与标脏。
fn untouched(w: &World) -> Vec<String> {
    let q = |sql: &str| -> Vec<String> {
        w.svc
            .store()
            .read(|tx| {
                tx.prepare(sql)?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
    };
    let mut out = q(
        "SELECT id || '|' || status || '|' || ifnull(claimed_by_session_id, '-') || '|'
                       || ifnull(claim_lease_until, '-') || '|' || version
                     FROM work_items WHERE project_id = 'PA' ORDER BY id",
    );
    out.extend(q(
        "SELECT id || '|' || connection_state || '|' || ifnull(closed_at, '-') || '|' || ifnull(close_reason, '-')
           || '|' || ifnull(git_branch, '-') || '|' || ifnull(heartbeat_at, '-') || '|' || version
         FROM agent_sessions WHERE project_id = 'PA' ORDER BY id",
    ));
    out.extend(q("SELECT 'events ' || count(*) FROM events"));
    out.extend(q("SELECT 'outbox ' || count(*) FROM sync_outbox"));
    out.extend(q("SELECT 'dirty ' || count(*) FROM sync_dirty"));
    out
}

/// 评审 min-r3 R3-1、R3-3：项目在同步中，SX、RV、RC 是别的电脑同步过来的会话，SX 持有一个 CLAIMED 的任务，RV
/// 持有一个 IN_PROGRESS 的任务，RC 什么都不持有。用户在这台电脑上强制关闭（带或不带释放）、刷新 Git 都被拒绝，
/// 报 `REMOTE_SESSION`；任务、会话、事件、发件表一个字都不变。本机会话照常能刷新、能强制关闭（对照）。
#[test]
fn the_user_cannot_close_or_refresh_a_session_from_the_other_computer() {
    use atm_domain::error::ErrorCode;
    use atm_service::session::GitContext;
    let w = world("sync-derive-remote-force-close");
    let claimed = w.task("远端会话领着的任务");
    let started = w.task("远端会话在做的任务");
    w.s1(p(&claimed, Operation::Claim)).unwrap();
    w.s1(p(&started, Operation::Claim)).unwrap();
    w.s1(p(&started, Operation::Start)).unwrap();
    w.exec(&format!(
        "UPDATE work_items SET claimed_by_session_id = 'SX' WHERE local_no = {};
         UPDATE work_items SET claimed_by_session_id = 'RV' WHERE local_no = {};
         UPDATE agent_sessions SET origin_site = 1, cwd = 'R:/repo', git_branch = 'feature-a'
          WHERE id IN ('SX', 'RV', 'RC');",
        claimed.rsplit('-').next().unwrap(),
        started.rsplit('-').next().unwrap(),
    ));
    join(&w, 2);
    assert_eq!(status(&w, &claimed), "CLAIMED");
    assert_eq!(status(&w, &started), "IN_PROGRESS");
    let before = untouched(&w);
    let refused = |e: atm_domain::error::DomainError| {
        assert_eq!(e.code, ErrorCode::SESSION_NOT_FOUND, "{e:?}");
        assert_eq!(e.details["reason"], "REMOTE_SESSION", "{e:?}");
    };
    for session in ["SX", "RV", "RC"] {
        for release in [true, false] {
            refused(
                w.svc
                    .force_close_session(&user(), &w.target(None), session, release)
                    .unwrap_err(),
            );
        }
        refused(
            w.svc
                .refresh_git_context(
                    &user(),
                    "PA",
                    session,
                    GitContext {
                        available: true,
                        branch: Some("main".into()),
                        ..GitContext::default()
                    },
                )
                .unwrap_err(),
        );
        refused(w.svc.ui_session_cwd(&user(), "ATM", session).unwrap_err());
    }
    assert_eq!(untouched(&w), before);

    // 对照：本机会话照常。
    let r = w
        .svc
        .refresh_git_context(
            &user(),
            "PA",
            "S1",
            GitContext {
                available: true,
                branch: Some("main".into()),
                ..GitContext::default()
            },
        )
        .unwrap();
    assert_eq!(r["updated"], true, "{r}");
    w.svc
        .force_close_session(&user(), &w.target(None), "S2", true)
        .unwrap();
    assert_eq!(w.session("S2", "connection_state"), "CLOSED");
}

/// 评审 min-r3：远端会话守卫只拦本机的写，应用器照常能更新远端会话。A 上 S1 被关掉，B 收到之后 B 上那一行
/// （B 上是远端会话、项目在同步中）跟着关上。
#[test]
fn the_applier_still_updates_a_session_from_the_other_computer() {
    let a = world("sync-derive-remote-apply-a");
    let b = world("sync-derive-remote-apply-b");
    join(&a, 1);
    join(&b, 2);
    a.task("让 S1 同步过去");
    assert_eq!(deliver(&b, &sent(&a, 0)).staged, 0);
    assert_eq!(b.session("S1", "origin_site"), 1);
    let a0 = last_seq(&a);
    a.svc
        .force_close_session(&user(), &a.target(None), "S1", false)
        .unwrap();
    let r = deliver(&b, &sent(&a, a0));
    assert_eq!(r.staged, 0, "{r:?}");
    assert!(!r.paused && r.applied > 0, "{r:?}");
    assert_ne!(b.session("S1", "closed_at"), serde_json::Value::Null);
    assert_eq!(b.session("S1", "connection_state"), "CLOSED");
}
