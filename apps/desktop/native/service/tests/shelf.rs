//! 搁置（ATM-T-1336）：不改状态，不再占「等你处理」、next / stale 与计数；一动就回来；长期没动的自动搁置。

mod support;

use atm_domain::error::DomainError;
use atm_domain::principal::{JobId, Principal};
use atm_domain::time::Timestamp;
use atm_domain::work::Operation;
use atm_service::read::{BriefRequest, ReconcileRequest, TaskListRequest, TaskSort};
use atm_service::session::{EndRequest, Outcome};
use atm_service::work::{
    AUTO_SHELVE_DAYS, CreateItem, PatchItem, ReplyRequest, ShelveRequest, VerifyAndComplete,
};
use atm_service::write::Written;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use support::*;

fn under(w: &World, parent: &str, title: &str) -> String {
    let r = w
        .create_as(
            &agent(),
            Some("S1"),
            vec![CreateItem {
                parent_key: Some(parent.into()),
                ..item(title)
            }],
        )
        .unwrap();
    r.result["items"][0]["key"].as_str().unwrap().to_owned()
}

fn shelve(w: &World, key: &str, on: bool) -> Written {
    let req = ShelveRequest {
        task_key: key.into(),
        shelve: on,
        until: None,
        note: None,
    };
    w.svc
        .shelve_work_item(&user(), &w.target(None), req)
        .unwrap()
}

fn shelved(w: &World) -> BTreeSet<String> {
    let list = w.scalar(
        "SELECT json_group_array(w.title) FROM work_item_shelf s JOIN work_items w ON w.id = s.work_item_id WHERE s.state = 'SHELVED'",
    );
    serde_json::from_str(list.as_str().unwrap()).unwrap()
}

fn titles(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn brief(w: &World) -> Value {
    let r = BriefRequest {
        max_chars: 5000,
        ..BriefRequest::default()
    };
    w.svc.brief(&agent(), "ATM", &r).unwrap()
}

/// 全部任务都当成 `days` 天前动过的。
fn age(w: &World, title: &str, days: i64) {
    let at = now().plus_minutes(-days * 24 * 60);
    w.exec(&format!(
        "UPDATE work_items SET updated_at = '{at}' WHERE title = '{title}'"
    ));
}

fn now() -> Timestamp {
    let since = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap();
    Timestamp::from_millis(i64::try_from(since.as_millis()).unwrap())
}

fn sweep(w: &World) -> usize {
    w.svc
        .shelve_idle(&Principal::system_job(JobId::StartupRecover))
        .unwrap()
        .values()
        .sum()
}

/// 搁置整条线：状态不变，各处不再出现；拿回来原样恢复。
#[test]
fn shelving_a_line_hides_it_everywhere_and_keeps_every_status() {
    let w = world("shelf-line");
    let top = w.task("整条线");
    let (a, b, c) = (
        under(&w, &top, "在等"),
        under(&w, &top, "就绪"),
        under(&w, &top, "做完"),
    );
    w.s1(wait(&a, Operation::WaitUser, "选哪个？")).unwrap();
    w.s1(p(&c, Operation::Complete)).unwrap();
    w.exec("UPDATE work_items SET claimed_by_session_id = NULL, claim_lease_until = NULL");
    let other = w.task("别的");
    let before = brief(&w);
    assert_eq!(
        (&before["open"], &before["waitingUser"]),
        (&json!(4), &json!(1))
    );
    assert!(before.get("shelved").is_none());

    let r = shelve(&w, &top, true);
    assert_eq!(r.result["count"], 3);
    assert!(r.result["items"][0]["shelvedAt"].is_string());
    assert_eq!(shelved(&w), titles(&["整条线", "在等", "就绪"]));
    assert_eq!(
        (status(&w, &a), status(&w, &b)),
        ("WAITING_USER".into(), "READY".into())
    );
    let after = brief(&w);
    assert_eq!(
        (&after["open"], &after["waitingUser"], &after["shelved"]),
        (&json!(1), &json!(0), &json!(3))
    );
    assert_eq!(after["next"], json!([other]));
    assert_eq!(after["stale"], json!([]));
    let flags = |project: &str| -> Vec<(String, bool)> {
        let r = TaskListRequest {
            status: Some("open".into()),
            limit: 20,
            sort: TaskSort::UpdatedDesc,
            ..TaskListRequest::default()
        };
        let list = if project == "*" {
            w.svc.task_list_all(&agent(), &r)
        } else {
            w.svc.task_list(&agent(), project, &r)
        }
        .unwrap();
        let mut v: Vec<(String, bool)> = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                (
                    t["title"].as_str().unwrap().to_owned(),
                    t["shelved"] == true,
                )
            })
            .collect();
        v.sort();
        v
    };
    for project in ["ATM", "*"] {
        assert_eq!(
            flags(project),
            [
                ("别的", false),
                ("在等", true),
                ("就绪", true),
                ("整条线", true)
            ]
            .map(|(t, s)| (t.to_owned(), s))
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
        );
    }
    let open = ReconcileRequest {
        limit: 50,
        ..ReconcileRequest::default()
    };
    let left = w.svc.reconcile(&agent(), "ATM", &open).unwrap();
    assert!(!left.to_string().contains(&a), "{left}");

    shelve(&w, &top, false);
    assert!(shelved(&w).is_empty());
    let back = brief(&w);
    assert_eq!(
        (&back["open"], &back["waitingUser"]),
        (&json!(4), &json!(1))
    );
    assert!(
        w.svc
            .shelve_work_item(
                &user(),
                &w.target(None),
                ShelveRequest {
                    task_key: c,
                    shelve: true,
                    until: None,
                    note: None
                }
            )
            .is_err()
    );
}

/// 任何一种写入都让它回来；子任务动了，上面跟着回来，旁边的不动。
#[test]
fn any_write_brings_a_task_back() {
    let w = world("shelf-wake");
    let top = w.task("线");
    let (a, _b) = (under(&w, &top, "甲"), under(&w, &top, "乙"));
    shelve(&w, &top, true);
    w.s1(p(&a, Operation::Start)).unwrap();
    assert_eq!(shelved(&w), titles(&["乙"]));
    // 只记一条进展，任务版本不变也算。
    let r = ShelveRequest {
        task_key: a.clone(),
        shelve: true,
        until: None,
        note: None,
    };
    w.svc
        .shelve_work_item(&agent(), &w.target(Some("S1")), r)
        .unwrap();
    assert_eq!(shelved(&w), titles(&["甲", "乙"]));
    assert!(
        w.col(&a, "claimed_by_session_id").is_null(),
        "自己领着的一并放手"
    );
    assert_eq!(status(&w, &a), "IN_PROGRESS");
    w.exec(&format!(
        "INSERT INTO progress_updates (project_id, id, work_item_id, summary, summary_hash, completed_json, next_json, actor, created_at, evidence_json)
         VALUES ('PA', 'U1', (SELECT id FROM work_items WHERE title = '甲'), '进展', 'h', '[]', '[]', 'x', '{}', '[]')",
        now()
    ));
    assert_eq!(shelved(&w), titles(&["乙"]));
    // 新加子任务，父任务回来。
    shelve(&w, &top, true);
    under(&w, &top, "丙");
    assert!(!shelved(&w).contains("线"));
}

/// 别人正领着的不许 Agent 搁置；搁置父任务时，有在线会话领着的子任务留下。
#[test]
fn work_in_someone_elses_hands_is_left_alone() {
    let w = world("shelf-owner");
    let top = w.task("线");
    let a = under(&w, &top, "别人在做");
    under(&w, &top, "没人做");
    w.patch_as(&agent(), Some("SX"), vec![p(&a, Operation::Start)])
        .unwrap();
    let r = ShelveRequest {
        task_key: a,
        shelve: true,
        until: None,
        note: None,
    };
    let e = w
        .svc
        .shelve_work_item(&agent(), &w.target(Some("S1")), r)
        .unwrap_err();
    assert_eq!(e.code.as_str(), "CLAIM_NOT_OWNED");
    shelve(&w, &top, true);
    assert_eq!(shelved(&w), titles(&["线", "没人做"]));
}

/// 一个月没动的自动搁置：下面还有在动的整条留下；正有人领着的留下；拿回来的一个月内不再收走。
#[test]
fn idle_lines_are_shelved_after_a_month() {
    let w = world("shelf-auto");
    let old = w.task("老的");
    let busy = w.task("老父任务");
    under(&w, &busy, "新动的子任务");
    // 上面还在推进：没轮到的留着，做到一半丢下的收走。
    let later = under(&w, &busy, "没轮到的");
    under(&w, &later, "没轮到的下一层");
    let dropped = under(&w, &busy, "老的子任务");
    w.s1(block(&dropped, "等硬件")).unwrap();
    w.exec("UPDATE work_items SET claimed_by_session_id = NULL, claim_lease_until = NULL WHERE title = '老的子任务'");
    let held = w.task("有人领着");
    w.s1(p(&held, Operation::Start)).unwrap();
    let done = w.task("早做完的");
    w.s1(p(&done, Operation::Complete)).unwrap();
    w.task("刚建的");
    for t in [
        "老的",
        "老父任务",
        "没轮到的",
        "没轮到的下一层",
        "老的子任务",
        "有人领着",
        "早做完的",
    ] {
        age(&w, t, AUTO_SHELVE_DAYS + 1);
    }
    assert_eq!(sweep(&w), 2);
    assert_eq!(shelved(&w), titles(&["老的", "老的子任务"]));
    assert_eq!(status(&w, &old), "READY");
    assert_eq!(
        w.count("SELECT COUNT(*) FROM events WHERE type = 'work.shelved'"),
        1
    );
    assert_eq!(sweep(&w), 0, "再扫一遍不重复");
    assert_eq!(
        w.count("SELECT COUNT(*) FROM events WHERE type = 'work.shelved'"),
        1
    );

    shelve(&w, &old, false);
    assert_eq!(sweep(&w), 0, "刚拿回来的不收走");
    let long_ago = now().plus_minutes(-(AUTO_SHELVE_DAYS + 1) * 24 * 60);
    w.exec(&format!(
        "UPDATE work_item_shelf SET at = '{long_ago}' WHERE state = 'KEPT'"
    ));
    assert_eq!(sweep(&w), 1);
    // 归档的项目不碰。
    w.exec("DELETE FROM work_item_shelf");
    w.exec("UPDATE projects SET lifecycle = 'ARCHIVED' WHERE id = 'PA'");
    assert_eq!(sweep(&w), 0);
}

/// 子任务做完、会话收工放掉领取，都不是父任务或它自己有了动静：照样搁着。
#[test]
fn bookkeeping_does_not_bring_a_task_back() {
    let w = world("shelf-quiet");
    let top = w.task("线");
    let mid = under(&w, &top, "中间层");
    let a = under(&w, &mid, "甲");
    under(&w, &mid, "乙");
    shelve(&w, &top, true);
    w.patch_as(
        &user(),
        None,
        vec![p(&a, Operation::Complete).version(w.version(&a))],
    )
    .unwrap();
    assert_ne!(w.col(&mid, "computed_progress"), json!(0.0));
    assert_eq!(shelved(&w), titles(&["线", "中间层", "乙"]));

    let asking = w.task("在等回复");
    w.s1(wait(&asking, Operation::WaitUser, "选哪个？"))
        .unwrap();
    let claimed = w.task("刚领的");
    w.s1(p(&claimed, Operation::Claim)).unwrap();
    for k in [&asking, &claimed] {
        shelve(&w, k, true);
    }
    w.svc
        .end_session(
            &agent(),
            &w.target(Some("S1")),
            EndRequest {
                outcome: Outcome::Paused,
                summary: "收工".into(),
                next: vec!["回头再看".into()],
                release_claims: true,
                retirement_reason: None,
                git: None,
                code: None,
            },
        )
        .unwrap();
    assert!(w.col(&asking, "claimed_by_session_id").is_null());
    assert!(
        shelved(&w).is_superset(&titles(&["在等回复", "刚领的"])),
        "{:?}",
        shelved(&w)
    );
    // 同一个 Agent 再开工：搁置的不是它的当前任务，也不带着上次的交接。
    w.exec("UPDATE agent_sessions SET connection_state = 'ONLINE' WHERE id = 'S2'");
    let r = BriefRequest {
        session: Some("S2".into()),
        max_chars: 5000,
        ..BriefRequest::default()
    };
    let b = w.svc.brief(&agent(), "ATM", &r).unwrap();
    assert!(b["currentTask"].is_null() && b["handoff"].is_null(), "{b}");
    assert_eq!(b["own"], json!([]));
}

/// 别的电脑同步来的新子任务直接带着父任务插入，也算这条线动了。
#[test]
fn a_synced_child_brings_the_line_back() {
    let w = world("shelf-synced");
    let top = w.task("线");
    let mid = under(&w, &top, "中间层");
    shelve(&w, &top, true);
    let columns = w.scalar("SELECT group_concat(name) FROM pragma_table_info('work_items') WHERE name NOT IN ('id', 'local_no', 'parent_id')");
    let columns = columns.as_str().unwrap();
    w.exec(&format!(
        "INSERT INTO work_items (id, local_no, parent_id, {columns}) SELECT 'SYNCED', 900, id, {columns} FROM work_items WHERE title = '中间层'"
    ));
    assert!(shelved(&w).is_empty(), "{mid}: {:?}", shelved(&w));
}

/// 搁置页「完成」要清的旧账：断线会话问过话、领取早过期的任务，用户能直接完成；领取还没过期的照样拒绝。
#[test]
fn the_user_can_complete_a_task_a_lost_session_still_holds() {
    let w = world("shelf-takeover");
    let ask = |title: &str| {
        let key = w.task(title);
        w.patch_as(
            &agent(),
            Some("SX"),
            vec![wait(&key, Operation::WaitUser, "选哪个？")],
        )
        .unwrap();
        shelve(&w, &key, true);
        key
    };
    let complete = |key: &str| PatchItem {
        takeover_stale: true,
        ..p(key, Operation::Complete).version(w.version(key))
    };
    let (old, live) = (ask("断线前问的"), ask("还在线问的"));
    assert!(w.patch_as(&user(), None, vec![complete(&live)]).is_err());
    w.exec("UPDATE agent_sessions SET connection_state = 'CLOSED' WHERE id = 'SX'");
    w.exec("UPDATE work_items SET claim_lease_until = '2000-01-01T00:00:00.000Z' WHERE title = '断线前问的'");
    w.patch_as(&user(), None, vec![complete(&old)]).unwrap();
    assert_eq!(status(&w, &old), "DONE");
}

/// 很深的线：最下层动了，上面每一层都回来。一步完成没开过工的子任务则不带回来。
#[test]
fn every_level_above_a_moving_task_comes_back() {
    let w = world("shelf-deep");
    let mut keys = vec![w.task("一层")];
    for title in ["二层", "三层", "四层", "五层"] {
        let parent = keys.last().unwrap().clone();
        keys.push(under(&w, &parent, title));
    }
    under(&w, &keys[3], "五层旁边");
    shelve(&w, &keys[0], true);
    let req = VerifyAndComplete {
        task_key: keys[4].clone(),
        expected_version: Some(w.version(&keys[4])),
        note: None,
    };
    w.svc
        .verify_and_complete(&user(), &w.target(None), req)
        .unwrap();
    assert_eq!(
        shelved(&w),
        titles(&["一层", "二层", "三层", "四层", "五层旁边"])
    );
    let last = w.scalar(
        "SELECT 'ATM-T-' || printf('%04d', local_no) FROM work_items WHERE title = '五层旁边'",
    );
    w.s1(p(last.as_str().unwrap(), Operation::Start)).unwrap();
    assert!(shelved(&w).is_empty(), "{:?}", shelved(&w));
}

/// 已取消的中间层下面还开着的任务不算这条线的：搁置、拿回来都不动它，和搁置页勾选的范围一致。
#[test]
fn a_line_does_not_reach_through_a_finished_task() {
    let w = world("shelf-gap");
    let top = w.task("线");
    let mid = under(&w, &top, "取消了的");
    let leaf = under(&w, &mid, "还开着的");
    under(&w, &top, "同一条线的");
    w.s1(PatchItem {
        cancel_reason: Some("不做了".into()),
        ..p(&mid, Operation::Cancel).version(w.version(&mid))
    })
    .unwrap();
    shelve(&w, &top, true);
    assert_eq!(shelved(&w), titles(&["线", "同一条线的"]));
    shelve(&w, &leaf, true);
    shelve(&w, &top, false);
    assert_eq!(shelved(&w), titles(&["还开着的"]));
}

/// 本机的今天往后 `days` 天。
fn day(w: &World, days: i64) -> String {
    let at = w.scalar(&format!("SELECT date('now', 'localtime', '{days} days')"));
    at.as_str().unwrap().to_owned()
}

fn shelve_until(w: &World, key: &str, until: &str) -> Result<Written, DomainError> {
    let req = ShelveRequest {
        task_key: key.into(),
        shelve: true,
        until: Some(until.into()),
        note: None,
    };
    w.svc.shelve_work_item(&agent(), &w.target(Some("S1")), req)
}

/// 日子到了：把还搁着、定过日子的都改成今天。
fn arrive(w: &World) {
    w.exec("UPDATE work_item_shelf SET until = date('now', 'localtime') WHERE state = 'SHELVED' AND until IS NOT NULL");
}

fn wake(w: &World) -> usize {
    w.svc
        .wake_due(&Principal::system_job(JobId::StartupRecover))
        .unwrap()
        .values()
        .sum()
}

/// 到日子自己回来，状态不变，排在 next 最前面；有了动静就不再特殊对待。没定日子的、没到日子的照样搁着。
#[test]
fn a_dated_task_comes_back_on_its_day_and_goes_first() {
    let w = world("shelf-until");
    let dated = w.task("等日子");
    let half = w.task("做到一半等发版");
    w.s1(p(&half, Operation::Start)).unwrap();
    let (open, later) = (w.task("没定日子"), w.task("还没到"));
    shelve(&w, &open, true);
    let r = shelve_until(&w, &dated, &day(&w, 1)).unwrap();
    assert_eq!(r.result["items"][0]["shelvedUntil"], day(&w, 1).as_str());
    shelve_until(&w, &half, &day(&w, 1)).unwrap();
    assert_eq!(wake(&w), 0, "明天才到");
    arrive(&w);
    shelve_until(&w, &later, &day(&w, 30)).unwrap();
    // 比它们新、优先级更高的也排在后面。
    for t in ["新的一", "新的二", "新的三"] {
        let k = w.task(t);
        w.exec(&format!(
            "UPDATE work_items SET priority = 'HIGH' WHERE title = '{t}'"
        ));
        assert_ne!(k, dated);
    }
    let full = brief(&w);
    assert!(!full["next"].to_string().contains(&dated), "{full}");

    assert_eq!(wake(&w), 2);
    assert_eq!(shelved(&w), titles(&["没定日子", "还没到"]));
    assert_eq!(
        (status(&w, &dated), status(&w, &half)),
        ("READY".into(), "IN_PROGRESS".into())
    );
    let back = brief(&w);
    assert_eq!(back["next"][0], half.as_str(), "{back}");
    assert_eq!(back["next"][1], dated.as_str(), "{back}");
    assert_eq!(back["stale"][0]["key"], half.as_str(), "{back}");
    assert_eq!(wake(&w), 0, "只回来一次");
    // 提问的会话断了，用户才一口气回复了三个：到日子的照样在前。
    let asked: Vec<String> = ["问一", "问二", "问三"].iter().map(|t| w.task(t)).collect();
    for k in &asked {
        let ask = wait(k, Operation::WaitUser, "选哪个？");
        w.patch_as(&agent(), Some("SX"), vec![ask]).unwrap();
    }
    w.exec("UPDATE agent_sessions SET connection_state = 'CLOSED' WHERE id = 'SX'");
    for k in &asked {
        let answer = ReplyRequest {
            task_key: k.clone(),
            text: "第二个".into(),
            question: None,
        };
        w.svc
            .reply_work_item(&user(), &w.target(None), answer)
            .unwrap();
    }
    let full = brief(&w);
    assert_eq!(full["replies"].as_array().map(Vec::len), Some(2), "{full}");
    let next = &full["next"];
    assert_eq!(
        (&next[0], &next[1]),
        (&json!(half), &json!(dated)),
        "{full}"
    );
    assert!(asked.iter().any(|k| next[2] == k.as_str()), "{full}");
    assert_eq!(sweep(&w), 0, "刚回来的不会马上又被收走");

    // 动过之后就是普通任务。
    w.s1(p(&dated, Operation::Start)).unwrap();
    w.s1(p(&dated, Operation::Release)).unwrap();
    assert!(!brief(&w)["next"].to_string().contains(&dated));
}

/// 今天、过去和写错的日子都不收；恢复不带日子；重新搁置以最后一次为准。
#[test]
fn a_shelving_day_has_to_be_in_the_future() {
    let w = world("shelf-until-check");
    let k = w.task("甲");
    for bad in [
        day(&w, 0),
        day(&w, -1),
        "2027-02-30".into(),
        "明天".into(),
        String::new(),
    ] {
        let e = shelve_until(&w, &k, &bad).unwrap_err();
        assert_eq!(e.code.as_str(), "INVALID_ARGUMENT", "{bad}");
    }
    assert!(shelved(&w).is_empty());
    shelve_until(&w, &k, &day(&w, 3)).unwrap();
    let until = || w.scalar("SELECT until FROM work_item_shelf");
    assert_eq!(until(), json!(day(&w, 3)));
    shelve(&w, &k, true);
    assert_eq!(until(), Value::Null);
    let r = ShelveRequest {
        task_key: k,
        shelve: false,
        until: Some(day(&w, 3)),
        note: None,
    };
    assert!(w.svc.shelve_work_item(&user(), &w.target(None), r).is_err());
}

/// 一条线一起搁、一起回来，只说最上面那个；几个各自的，一条事件说全。归档的项目先不动。
#[test]
fn a_line_comes_back_together_and_is_announced_once() {
    let w = world("shelf-until-line");
    let top = w.task("线");
    let child = under(&w, &top, "子任务");
    under(&w, &top, "又一个");
    shelve_until(&w, &top, &day(&w, 2)).unwrap();
    // 子任务做完时先替它开工，会把上面带回来再放回去：日子不能丢。
    w.patch_as(
        &user(),
        None,
        vec![p(&child, Operation::Complete).version(w.version(&child))],
    )
    .unwrap();
    assert_eq!(
        w.scalar(
            "SELECT until FROM work_item_shelf WHERE state = 'SHELVED'
               AND work_item_id = (SELECT id FROM work_items WHERE title = '线')"
        ),
        json!(day(&w, 2))
    );
    arrive(&w);
    w.exec("UPDATE projects SET lifecycle = 'ARCHIVED' WHERE id = 'PA'");
    assert_eq!(wake(&w), 0);
    w.exec("UPDATE projects SET lifecycle = 'ACTIVE' WHERE id = 'PA'");
    assert_eq!(wake(&w), 2);
    let last = || -> Value {
        let text = w.scalar(
            "SELECT payload_json FROM events WHERE type = 'work.due' ORDER BY seq DESC LIMIT 1",
        );
        serde_json::from_str(text.as_str().unwrap()).unwrap()
    };
    assert_eq!(
        last(),
        json!({ "count": 1, "key": top, "title": "线", "items": [{ "key": top, "title": "线" }] })
    );

    // 回来之后直接做完一个没开过工的子任务：父任务还没人动过，照样排在最前。
    w.exec("UPDATE work_items SET acceptance_json = '[\"用户看过\"]' WHERE title = '线'");
    let rest = w.scalar("SELECT local_no FROM work_items WHERE title = '又一个'");
    let rest = format!("ATM-T-{:04}", rest.as_i64().unwrap());
    w.patch_as(
        &user(),
        None,
        vec![p(&rest, Operation::Complete).version(w.version(&rest))],
    )
    .unwrap();
    assert_eq!(status(&w, &rest), "DONE");
    assert_eq!(
        w.scalar("SELECT state FROM work_item_shelf WHERE until IS NOT NULL AND work_item_id = (SELECT id FROM work_items WHERE title = '线')"),
        json!("KEPT")
    );

    let many: Vec<String> = ["甲", "乙", "丙", "丁"].iter().map(|t| w.task(t)).collect();
    for k in &many {
        shelve_until(&w, k, &day(&w, 2)).unwrap();
    }
    arrive(&w);
    assert_eq!(wake(&w), 4);
    let e = last();
    assert_eq!((&e["count"], e.get("key")), (&json!(4), None));
    assert_eq!(e["items"].as_array().unwrap().len(), 3);
}

/// 同一天到期的里头只有一个能直接开工（上游返工，下游三个都在等它）：它不能被另外三个挤掉。
#[test]
fn the_one_due_task_that_can_start_is_not_crowded_out() {
    let w = world("shelf-until-crowd");
    let up = w.task("上游");
    w.s1(p(&up, Operation::Complete)).unwrap();
    let down: Vec<String> = ["下游一", "下游二", "下游三"]
        .iter()
        .map(|t| {
            let r = w
                .create_as(
                    &agent(),
                    Some("S1"),
                    vec![CreateItem {
                        depends_on: vec![up.clone()],
                        ..item(t)
                    }],
                )
                .unwrap();
            let key = r.result["items"][0]["key"].as_str().unwrap().to_owned();
            w.s1(p(&key, Operation::Start)).unwrap();
            key
        })
        .collect();
    w.s1(p(&up, Operation::Reopen).version(w.version(&up)))
        .unwrap();
    w.s1(p(&up, Operation::Start)).unwrap();
    for k in std::iter::once(&up).chain(&down) {
        shelve_until(&w, k, &day(&w, 1)).unwrap();
    }
    arrive(&w);
    assert_eq!(wake(&w), 4);
    let b = brief(&w);
    assert_eq!(b["next"], json!([up]), "{b}");
    assert_eq!(b["nextTitles"][&up], "上游", "{b}");
}
