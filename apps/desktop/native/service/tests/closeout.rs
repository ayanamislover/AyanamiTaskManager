//! 父任务收口（ATM-T-1335）：最后一个子任务结束时，父任务跟着关、当场提醒，或原样不动。

mod support;

use atm_domain::work::{Operation, Status};
use atm_service::read::BriefRequest;
use atm_service::work::{CreateItem, PatchItem, VerifyAndComplete};
use serde_json::{Value, json};
use support::*;

fn under(w: &World, parent: &str, title: &str) -> String {
    made(
        w,
        CreateItem {
            parent_key: Some(parent.into()),
            ..item(title)
        },
    )
}

fn made(w: &World, item: CreateItem) -> String {
    let r = w.create_as(&agent(), Some("S1"), vec![item]).unwrap();
    r.result["items"][0]["key"].as_str().unwrap().to_owned()
}

fn judged(w: &World, title: &str) -> String {
    made(
        w,
        CreateItem {
            acceptance: vec!["验收一".into()],
            ..item(title)
        },
    )
}

fn done(w: &World, key: &str) -> Value {
    w.s1(p(key, Operation::Complete)).unwrap().result
}

fn cancel(key: &str) -> PatchItem {
    PatchItem {
        cancel_reason: Some("不做了".into()),
        ..p(key, Operation::Cancel)
    }
}

/// 没写验收条件的父任务跟着最后一个子任务关，并逐级向上；还有兄弟开着时不动。
#[test]
fn parents_without_acceptance_close_with_their_last_child() {
    let w = world("closeout-chain");
    let top = w.task("总任务");
    let mid = under(&w, &top, "中间层");
    let (a, b) = (under(&w, &mid, "甲"), under(&w, &mid, "乙"));
    let first = done(&w, &a);
    assert!(
        first.get("parentsClosed").is_none() && first.get("parentsReady").is_none(),
        "{first}"
    );
    assert_eq!(status(&w, &mid), "READY");
    let last = done(&w, &b);
    assert_eq!(
        last["parentsClosed"],
        json!([{"taskKey": mid, "title": "中间层"}, {"taskKey": top, "title": "总任务"}])
    );
    for key in [&mid, &top] {
        assert_eq!(status(&w, key), "DONE");
        assert_eq!(w.col(key, "computed_progress"), json!(100.0));
        assert!(!w.col(key, "completed_at").is_null());
    }
}

/// 有验收条件的不替它判断：留着，回执里给出验收条件；再往上的也不关。
#[test]
fn parents_with_acceptance_are_handed_back_to_the_agent() {
    let w = world("closeout-ready");
    let top = w.task("总任务");
    let mid = made(
        &w,
        CreateItem {
            parent_key: Some(top.clone()),
            acceptance: vec!["门禁全绿".into(), "长".repeat(300)],
            ..item("要验收的")
        },
    );
    let r = done(&w, &under(&w, &mid, "子"));
    assert!(r.get("parentsClosed").is_none());
    let ready = &r["parentsReady"][0];
    assert_eq!(ready["taskKey"], mid.as_str());
    assert_eq!(ready["acceptance"][0], "门禁全绿");
    assert_eq!(
        ready["acceptance"][1].as_str().unwrap().chars().count(),
        160
    );
    assert_eq!(ready["acceptanceTotal"], 2);
    assert_eq!(
        (status(&w, &mid), status(&w, &top)),
        ("READY".into(), "READY".into())
    );
    // 照回执再发一次 complete 就关得掉，上面那层随之自动关。
    let r = done(&w, &mid);
    assert_eq!(r["parentsClosed"][0]["taskKey"], top.as_str());
}

/// 只有取消、只有复核的子任务不说明活干完了；有一个做完、其余取消的算。
#[test]
fn cancelled_or_review_children_alone_do_not_close_the_parent() {
    let w = world("closeout-hollow");
    let gone = w.task("全取消");
    let c = under(&w, &gone, "子");
    w.s1(cancel(&c).version(w.version(&c))).unwrap();
    assert_eq!(status(&w, &gone), "READY");
    let reviewed = w.task("只有复核");
    let review = made(
        &w,
        CreateItem {
            parent_key: Some(reviewed.clone()),
            kind: Some("REVIEW".into()),
            ..item("复核")
        },
    );
    done(&w, &review);
    assert_eq!(status(&w, &reviewed), "READY");
    let mixed = w.task("做一个取消一个");
    let (a, b) = (under(&w, &mixed, "做"), under(&w, &mixed, "不做"));
    done(&w, &a);
    let r = w.s1(cancel(&b).version(w.version(&b))).unwrap().result;
    assert_eq!(r["parentsClosed"][0]["taskKey"], mixed.as_str());
}

/// 正由本会话领着的只提醒；别人领着的、受阻的不动；领它的会话早已不在的照常关。
#[test]
fn ownership_and_blocks_decide_who_closes_the_parent() {
    let w = world("closeout-owner");
    let mine = w.task("我领着");
    let c = under(&w, &mine, "子");
    w.s1(p(&mine, Operation::Start)).unwrap();
    let r = done(&w, &c);
    assert_eq!(r["parentsReady"][0]["taskKey"], mine.as_str());
    assert_eq!(status(&w, &mine), "IN_PROGRESS");

    let theirs = w.task("别人领着");
    let c = under(&w, &theirs, "子");
    w.patch_as(&agent(), Some("SX"), vec![p(&theirs, Operation::Start)])
        .unwrap();
    let r = done(&w, &c);
    assert!(
        r.get("parentsClosed").is_none() && r.get("parentsReady").is_none(),
        "{r}"
    );
    assert_eq!(status(&w, &theirs), "IN_PROGRESS");

    let blocked = w.task("受阻");
    let c = under(&w, &blocked, "子");
    w.s1(block(&blocked, "等硬件")).unwrap();
    done(&w, &c);
    assert_eq!(status(&w, &blocked), "BLOCKED");

    let asking = w.task("在等用户回复");
    let c = under(&w, &asking, "子");
    w.s1(wait(&asking, Operation::WaitUser, "选哪个方案？"))
        .unwrap();
    let r = done(&w, &c);
    assert!(r.get("parentsReady").is_none(), "{r}");
    assert_eq!(status(&w, &asking), "WAITING_USER");

    let left = w.task("领它的会话断了");
    let c = under(&w, &left, "子");
    w.patch_as(&agent(), Some("SX"), vec![p(&left, Operation::Start)])
        .unwrap();
    w.exec("UPDATE agent_sessions SET connection_state = 'CLOSED' WHERE project_id = 'PA' AND id = 'SX'");
    w.exec("UPDATE work_items SET claim_lease_until = '2000-01-01T00:00:00.000Z' WHERE claimed_by_session_id = 'SX'");
    done(&w, &c);
    assert_eq!(status(&w, &left), "DONE");
}

/// 同一批里自己把父任务也关了：不再提，也不重复关。
#[test]
fn a_batch_that_closes_the_parent_itself_is_not_reminded() {
    let w = world("closeout-batch");
    let parent = judged(&w, "父");
    let c = under(&w, &parent, "子");
    let r = w
        .patch_as(
            &agent(),
            Some("S1"),
            vec![p(&c, Operation::Complete), p(&parent, Operation::Complete)],
        )
        .unwrap()
        .result;
    assert!(r.get("parentsReady").is_none(), "{r}");
    assert_eq!(status(&w, &parent), "DONE");
}

/// 边做边加的计划：自动关掉之后又建了子任务，父任务重新打开；自己关掉的不动。
#[test]
fn a_new_child_reopens_only_an_automatically_closed_parent() {
    let w = world("closeout-reopen");
    let top = w.task("总任务");
    let auto = under(&w, &top, "自动关的");
    let c = under(&w, &auto, "第一步");
    done(&w, &c);
    assert_eq!(
        (status(&w, &auto), status(&w, &top)),
        ("DONE".into(), "DONE".into())
    );
    let second = under(&w, &auto, "第二步");
    for key in [&auto, &top] {
        assert_eq!(status(&w, key), "IN_PROGRESS");
        assert!(w.col(key, "completed_at").is_null());
    }
    done(&w, &second);
    assert_eq!(
        (status(&w, &auto), status(&w, &top)),
        ("DONE".into(), "DONE".into())
    );
    // 子任务重新打开也一样。
    w.s1(p(&second, Operation::Reopen).version(w.version(&second)))
        .unwrap();
    assert_eq!(status(&w, &auto), "IN_PROGRESS");

    let own = w.task("自己关的");
    done(&w, &own);
    under(&w, &own, "补一条");
    assert_eq!(status(&w, &own), "DONE");
}

/// Agent 照习惯再 complete 一次已经自动关掉的父任务：不报错，证据留下。自己关过的照旧拒绝。
#[test]
fn completing_an_automatically_closed_parent_again_keeps_the_evidence() {
    let w = world("closeout-again");
    let parent = w.task("父");
    done(&w, &under(&w, &parent, "子"));
    let before = w.version(&parent);
    done(&w, &parent);
    assert_eq!(w.version(&parent), before, "没带内容就什么都不改");
    w.s1(PatchItem {
        note: Some("全部合入".into()),
        ..p(&parent, Operation::Complete)
    })
    .unwrap();
    assert_eq!(
        w.count("SELECT COUNT(*) FROM progress_updates WHERE summary = '全部合入'"),
        1
    );
    assert_eq!(status(&w, &parent), "DONE");
    let own = w.task("自己关的");
    done(&w, &own);
    assert!(w.s1(p(&own, Operation::Complete)).is_err());
}

#[test]
fn verify_and_complete_settles_the_parent_too() {
    let w = world("closeout-composite");
    let parent = w.task("父");
    let c = under(&w, &parent, "子");
    let r = w
        .svc
        .verify_and_complete(
            &agent(),
            &w.target(Some("S1")),
            VerifyAndComplete {
                task_key: c,
                expected_version: None,
                note: None,
            },
        )
        .unwrap();
    assert_eq!(r.result["parentsClosed"][0]["taskKey"], parent.as_str());
}

/// 漏掉的下次开工再提：从没开过工的父任务，子任务做完了也列进 stale。
#[test]
fn the_brief_lists_unstarted_parents_whose_children_are_done() {
    let w = world("closeout-brief");
    let parent = made(
        &w,
        CreateItem {
            status: Some(Status::Backlog),
            acceptance: vec!["验收一".into()],
            ..item("没开过工的父任务")
        },
    );
    let (a, b) = (under(&w, &parent, "甲"), under(&w, &parent, "乙"));
    let stale = || {
        let r = BriefRequest {
            max_chars: 5000,
            ..BriefRequest::default()
        };
        w.svc.brief(&agent(), "ATM", &r).unwrap()["stale"].clone()
    };
    done(&w, &a);
    assert_eq!(stale(), json!([]));
    done(&w, &b);
    let s = stale();
    assert_eq!(s[0]["key"], parent.as_str());
    assert_eq!(s[0]["childrenDone"], true);
}
