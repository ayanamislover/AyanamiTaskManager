//! 用户在 ATM 里直接回复 Agent（ATM-T-1338）：任务离开「等你回复」，接手的 Agent 看到原话，只递一次。

mod support;

use atm_domain::gate::ChecklistStatus;
use atm_domain::work::Operation;
use atm_service::memory::ProgressRequest;
use atm_service::read::{BriefRequest, TaskGetRequest, TaskView};
use atm_service::work::{
    ChecklistBatch, ChecklistChange, CreateItem, NewChecklist, ReplyRequest, ShelveRequest,
    VerifyAndComplete,
};
use serde_json::{Value, json};
use support::*;

const TEXT: &str = "用方案二，别动旧接口。\n周五前给我。";

fn reply(w: &World, key: &str, text: &str) -> Value {
    let req = ReplyRequest {
        task_key: key.into(),
        text: text.into(),
        question: None,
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
    assert_eq!(
        b["replies"][0]["reply"], "用方案二，别动旧接口。 周五前给我。",
        "brief 里压成一行"
    );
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
            question: None,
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

/// 提问的会话还在线：别的会话顺手记一笔拿不走，开工的 brief 也不提；领取过期了也一样。
#[test]
fn another_session_cannot_take_the_reply_from_the_one_that_asked() {
    let w = world("reply-owner");
    let key = asked(&w, "选方案");
    w.exec("UPDATE work_items SET claim_lease_until = '2000-01-01T00:00:00.000Z' WHERE claimed_by_session_id = 'S1'");
    reply(&w, &key, TEXT);
    assert!(brief(&w, Some("SX")).get("replies").is_none());
    assert!(brief(&w, Some("S1")).get("replies").is_some());
    let r = w
        .svc
        .add_progress(
            &agent(),
            &w.target(Some("SX")),
            ProgressRequest::task(&key, "旁边看了一眼"),
        )
        .unwrap();
    assert!(r.result.get("replies").is_none(), "{}", r.result);
    assert_eq!(
        w.s1(p(&key, Operation::Start)).unwrap().result["replies"][0]["reply"],
        TEXT
    );
}

/// Agent 期间换了问题：不收，免得答非所问。
#[test]
fn a_reply_to_a_question_that_changed_is_refused() {
    let w = world("reply-question");
    let key = asked(&w, "选方案");
    let send = |question: &str| {
        let req = ReplyRequest {
            task_key: key.clone(),
            text: "可以".into(),
            question: Some(question.into()),
        };
        w.svc.reply_work_item(&user(), &w.target(None), req)
    };
    w.s1(wait(&key, Operation::WaitUser, "直接发正式版？"))
        .unwrap();
    let e = send("方案一还是方案二？").unwrap_err();
    assert_eq!(e.code.as_str(), "VERSION_CONFLICT");
    assert!(e.message.contains("直接发正式版？"), "{}", e.message);
    assert_eq!(e.details["waiting_for"], "直接发正式版？");
    assert_eq!(status(&w, &key), "WAITING_USER");
    send("直接发正式版？ ").unwrap();
    // Agent 已经不等了：话照收，注明答的是哪一句。
    send("方案一还是方案二？").unwrap();
    let r = w.s1(p(&key, Operation::Start)).unwrap().result;
    assert_eq!(r["replies"][0]["question"], "方案一还是方案二？");
}

/// 按项目恢复退掉了正文那条进展，回复就不再递；又恢复回来，照样递。
#[test]
fn a_reply_follows_its_progress_through_a_restore() {
    let w = world("reply-restore");
    let key = asked(&w, "选方案");
    reply(&w, &key, TEXT);
    w.exec("CREATE TABLE kept AS SELECT * FROM progress_updates");
    w.exec("DELETE FROM progress_updates");
    assert!(brief(&w, Some("S1")).get("replies").is_none());
    w.exec("INSERT INTO progress_updates SELECT * FROM kept");
    assert_eq!(
        w.s1(p(&key, Operation::Start)).unwrap().result["replies"][0]["reply"],
        TEXT
    );
}

/// 长问长答：默认上限的 brief 里照样有下一步，回复截短；原话在第一次写时给。
#[test]
fn long_replies_do_not_push_everything_else_out_of_the_brief() {
    let w = world("reply-long");
    let long = "先做小的，再做大的。".repeat(200);
    let keys: Vec<String> = ["甲", "乙", "丙"]
        .iter()
        .map(|t| {
            let key = w.task(t);
            w.patch_as(
                &agent(),
                Some("SX"),
                vec![wait(&key, Operation::WaitUser, &"哪个方案？".repeat(60))],
            )
            .unwrap();
            key
        })
        .collect();
    w.exec("UPDATE agent_sessions SET connection_state = 'CLOSED' WHERE id = 'SX'");
    for key in &keys {
        reply(&w, key, &long);
    }
    let r = BriefRequest {
        session: Some("S1".into()),
        ..BriefRequest::default()
    };
    let b = w.svc.brief(&agent(), "ATM", &r).unwrap();
    assert_eq!(b["next"].as_array().map(Vec::len), Some(3), "{b}");
    assert_eq!(b["replies"].as_array().map(Vec::len), Some(2), "{b}");
    let r = w.s1(p(&keys[0], Operation::Start)).unwrap().result;
    assert_eq!(r["replies"][0]["reply"], long.as_str());
    // 回复也是当前任务最近的一条进展：不再整段占一遍。
    let r = BriefRequest {
        session: Some("S1".into()),
        max_chars: 5000,
        ..BriefRequest::default()
    };
    let b = w.svc.brief(&agent(), "ATM", &r).unwrap();
    assert_eq!(b["currentTask"]["key"], keys[0].as_str());
    assert!(
        b["recentProgress"].as_str().unwrap().chars().count() <= 100,
        "{b}"
    );
}

/// 搁置着的、前置没做完的，回了话也不排进下一步。
#[test]
fn a_reply_does_not_make_a_task_ready() {
    let w = world("reply-next");
    let (aside, waits) = (w.task("先放一边"), w.task("等前置"));
    let before = w.task("前置");
    w.exec(&format!(
        "INSERT INTO work_item_relations (project_id, source_id, target_id, relation_type, created_at)
         SELECT 'PA', a.id, b.id, 'BLOCKS', '{T0}' FROM work_items a, work_items b WHERE a.title = '前置' AND b.title = '等前置'"
    ));
    reply(&w, &aside, "下个月再说");
    reply(&w, &waits, "做完前置再来");
    let req = ShelveRequest {
        task_key: aside,
        shelve: true,
        until: None,
        note: None,
    };
    w.svc
        .shelve_work_item(&user(), &w.target(None), req)
        .unwrap();
    let b = brief(&w, Some("S1"));
    assert_eq!(b["next"], json!([before]));
    let said: Vec<&str> = b["replies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["key"].as_str().unwrap())
        .collect();
    assert_eq!(said, [waits.as_str()]);
}

/// 勾检查项也是写这个任务：回执带上原话。一次最多交十条，其余下一次给，不会悄悄算作看过。
#[test]
fn ticking_a_checklist_item_delivers_the_reply() {
    let w = world("reply-checklist");
    let r = w
        .create_as(
            &agent(),
            Some("S1"),
            vec![CreateItem {
                checklist: vec![NewChecklist {
                    title: "看过截图".into(),
                    weight: None,
                    evidence_required: false,
                }],
                ..item("带检查项")
            }],
        )
        .unwrap();
    let key = r.result["items"][0]["key"].as_str().unwrap().to_owned();
    let id = w.scalar("SELECT id FROM checklist_items LIMIT 1");
    w.s1(p(&key, Operation::Start)).unwrap();
    for i in 0..12 {
        reply(&w, &key, &format!("第 {i} 句"));
    }
    let tick = |status| {
        let req = ChecklistBatch {
            task_key: key.clone(),
            expected_version: None,
            items: vec![ChecklistChange {
                checklist_id: id.as_str().unwrap().into(),
                status,
                evidence: None,
            }],
            note: None,
        };
        w.svc
            .update_checklist_batch(&agent(), &w.target(Some("S1")), req)
            .unwrap()
            .result["replies"]
            .as_array()
            .map_or(0, Vec::len)
    };
    assert_eq!(tick(ChecklistStatus::Doing), 10);
    assert_eq!(tick(ChecklistStatus::Done), 2);
}
