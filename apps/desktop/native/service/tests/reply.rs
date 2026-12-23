//! 用户在 ATM 里直接回复 Agent（ATM-T-1338）：任务离开「等你回复」，接手的 Agent 看到原话，只递一次。

mod support;

use atm_domain::work::Operation;
use atm_service::memory::ProgressRequest;
use atm_service::read::{BriefRequest, TaskGetRequest, TaskView};
use atm_service::work::{CreateItem, ReplyRequest, VerifyAndComplete};
use serde_json::{Value, json};
use support::*;

const TEXT: &str = "用方案二，别动旧接口。\n周五前给我。";

fn reply(w: &World, key: &str, text: &str) -> Value {
    let req = ReplyRequest {
        task_key: key.into(),
        text: text.into(),
    };
    w.svc
        .reply_work_item(&user(), &w.target(None), req)
        .unwrap()
        .result
}

fn asked(w: &World, title: &str) -> String {
    let key = w.task(title);
    w.s1(wait(&key, Operation::WaitUser, "方案一还是方案二？"))
        .unwrap();
    key
}

fn brief(w: &World, session: Option<&str>) -> Value {
    let r = BriefRequest {
        session: session.map(Into::into),
        max_chars: 5000,
        ..BriefRequest::default()
    };
    w.svc.brief(&agent(), "ATM", &r).unwrap()
}

/// 提问的会话还在：接着做，它下一次写这个任务就拿到原话，再写不重复。
#[test]
fn a_live_session_gets_the_reply_with_its_next_write() {
    let w = world("reply-live");
    let key = asked(&w, "选方案");
    let r = reply(&w, &key, TEXT);
    assert_eq!(r["items"][0]["status"], "IN_PROGRESS");
    assert_eq!(w.col(&key, "claimed_by_session_id"), json!("S1"));
    assert!(w.col(&key, "waiting_for").is_null());
    let full = TaskGetRequest {
        view: TaskView::Full,
        ..TaskGetRequest::new(&key)
    };
    assert_eq!(
        w.svc.task_get(&agent(), "ATM", &full).unwrap()["replies"][0]["reply"],
        TEXT
    );
    let first = w.s1(p(&key, Operation::Start)).unwrap().result;
    assert_eq!(first["replies"][0]["reply"], TEXT);
    assert_eq!(first["replies"][0]["question"], "方案一还是方案二？");
    assert!(
        w.s1(p(&key, Operation::Start))
            .unwrap()
            .result
            .get("replies")
            .is_none()
    );
    assert!(brief(&w, Some("S1")).get("replies").is_none());
}

/// 会话已经不在：退回 READY，新会话开工的 brief 就带着原话，并排在下一步最前。
#[test]
fn a_new_session_finds_the_reply_in_its_brief() {
    let w = world("reply-gone");
    let key = asked(&w, "选方案");
    for title in ["新一", "新二", "新三", "新四"] {
        w.create_as(
            &agent(),
            Some("S1"),
            vec![CreateItem {
                priority: Some("CRITICAL".into()),
                ..item(title)
            }],
        )
        .unwrap();
    }
    w.exec("UPDATE agent_sessions SET connection_state = 'CLOSED' WHERE id = 'S1'");
    assert_eq!(reply(&w, &key, TEXT)["items"][0]["status"], "READY");
    assert!(w.col(&key, "claimed_by_session_id").is_null());
    let b = brief(&w, Some("SX"));
    assert_eq!(b["next"][0], key.as_str());
    assert_eq!(b["nextTitles"][&key], "选方案");
    assert_eq!(b["replies"][0]["key"], key.as_str());
    assert_eq!(b["replies"][0]["reply"], TEXT);
    // 看过 brief 不算收到；写了这个任务才算。
    assert!(brief(&w, Some("SX")).get("replies").is_some());
    let r = w
        .patch_as(&agent(), Some("SX"), vec![p(&key, Operation::Start)])
        .unwrap();
    assert_eq!(r.result["replies"][0]["reply"], TEXT);
    assert!(brief(&w, Some("SX")).get("replies").is_none());
}

/// 不是在等回复的任务也能留话，状态不变；记进展、一步完成也会带上；用户自己的写入不算收到。
#[test]
fn a_note_to_any_open_task_is_delivered_by_every_agent_write() {
    let w = world("reply-any");
    let (a, b) = (w.task("甲"), w.task("乙"));
    assert_eq!(reply(&w, &a, "先做小的")["items"][0]["status"], "READY");
    reply(&w, &b, "顺手删掉旧的");
    w.patch_as(
        &user(),
        None,
        vec![edit(
            &a,
            w.version(&a),
            atm_service::work::EditFields {
                title: Some("甲二".into()),
                ..Default::default()
            },
        )],
    )
    .unwrap();
    let r = w
        .svc
        .add_progress(
            &agent(),
            &w.target(Some("S1")),
            ProgressRequest::task(&a, "开工"),
        )
        .unwrap();
    assert_eq!(r.result["replies"][0]["reply"], "先做小的");
    let req = VerifyAndComplete {
        task_key: b.clone(),
        expected_version: None,
        note: None,
    };
    let r = w
        .svc
        .verify_and_complete(&agent(), &w.target(Some("S1")), req)
        .unwrap();
    assert_eq!(r.result["replies"][0]["reply"], "顺手删掉旧的");
    // 回复也是任务的一条进展。
    assert_eq!(w.count("SELECT COUNT(*) FROM progress_updates WHERE summary IN ('先做小的', '顺手删掉旧的') AND session_id IS NULL"), 2);
}

/// Agent 不能替用户回答；空的、已结束的拒绝；连发两条都送到。
#[test]
fn who_may_reply_and_to_what() {
    let w = world("reply-rules");
    let key = asked(&w, "选方案");
    let (me, bot) = (user(), agent());
    let send = |who, session, key: &str, text: &str| {
        let req = ReplyRequest {
            task_key: key.into(),
            text: text.into(),
        };
        w.svc.reply_work_item(who, &w.target(session), req)
    };
    assert!(send(&bot, Some("S1"), &key, "我替你答").is_err());
    assert!(send(&me, None, &key, " \n ").is_err());
    assert_eq!(status(&w, &key), "WAITING_USER");
    reply(&w, &key, "第一句");
    reply(&w, &key, "第二句");
    let r = w.s1(p(&key, Operation::Complete)).unwrap().result;
    let said: Vec<&str> = r["replies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["reply"].as_str().unwrap())
        .collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(send(&me, None, &key, "再说一句").is_err());
}
