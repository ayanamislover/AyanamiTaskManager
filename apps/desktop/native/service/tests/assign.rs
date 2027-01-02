//! 两台电脑之间交任务（ADR-021 第 3 节）。两个世界各是一台：A 是 0 号 `mac-mini`（建项目的那台），B 是 1 号「办公室」，
//! 发件表互相交给对方的应用器（与 sync_derive 同一套办法）。

mod support;

use atm_domain::error::ErrorCode;
use atm_domain::evidence::{Evidence, EvidenceKind};
use atm_domain::gate::ChecklistStatus;
use atm_domain::principal::{JobId, Principal};
use atm_domain::work::Operation;
use atm_service::memory::ProgressRequest;
use atm_service::read::{BriefRequest, ReconcileRequest, TaskListRequest};
use atm_service::session::{BeginRequest, EndRequest, Outcome, ProjectSelector};
use atm_service::sites;
use atm_service::ui::WorkItemFilter;
use atm_service::work::{
    AssignRequest, Carried, ChecklistBatch, ChecklistChange, ChecklistRef, CompleteChecklist,
    CreateItem, GitFacts, NewChecklist, PatchItem, ReplyRequest, ShelveRequest,
};
use atm_service::write::Written;
use atm_store::sync::apply::{self, Ctx, Incoming};
use atm_store::sync::outbox;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use support::*;

const OFFICE: &str = "办公室";

struct Pair {
    a: World,
    b: World,
    /// 两边的发件表各交到哪了。
    seen: [std::cell::Cell<i64>; 2],
}

fn join(w: &World, site: u16) {
    w.exec(&format!(
        "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
           VALUES (1, 'SP', 'pc-00000000000{site}', {site}, '{:016x}', 1, '0000000000000000', 'ACTIVE', '{T0}');
         UPDATE projects SET home_site = 0;
         INSERT INTO sync_scope VALUES ('PA', 'base'), ('PA', 'records'), ('PA', 'sessions');",
        0x5a5a_0000_0000_0000u64 + u64::from(site)
    ));
    let names = BTreeMap::from([(0, "mac-mini".to_owned()), (1, OFFICE.to_owned())]);
    w.svc
        .store()
        .write(move |tx| sites::store_names(tx, &names).map(|_| ()))
        .unwrap();
}

fn pair(name: &str) -> Pair {
    let a = world(&format!("{name}-a"));
    let b = world(&format!("{name}-b"));
    join(&a, 0);
    join(&b, 1);
    Pair {
        a,
        b,
        seen: Default::default(),
    }
}

impl Pair {
    fn sync(&self) {
        for (from, to, seen) in [
            (&self.a, &self.b, &self.seen[0]),
            (&self.b, &self.a, &self.seen[1]),
        ] {
            let after = seen.get();
            let rows: Vec<(i64, String, String, String)> = from
                .svc
                .store()
                .read(|tx| {
                    tx.prepare(
                        "SELECT seq, project_id, stream, tx_json FROM sync_outbox WHERE seq > ?1 ORDER BY seq",
                    )?
                    .query_map([after], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                    .collect::<rusqlite::Result<_>>()
                })
                .unwrap();
            let mut c = atm_store::open(&to.dir.join("atm.sqlite")).unwrap();
            let ctx = Ctx::now();
            let tx = c.transaction().unwrap();
            for (seq, p, s, j) in rows {
                let (rec, blocks) = outbox::wire(&j).unwrap();
                let inc = Incoming {
                    rec,
                    blocks: blocks.into_iter().map(Some).collect(),
                };
                apply::receive(&tx, &p, &s, &inc, &ctx).unwrap();
                seen.set(seq);
            }
            tx.commit().unwrap();
            apply::apply_ready(&mut c, &ctx).unwrap();
        }
    }

    /// A 上 claude 做到一半的任务，已经同步到 B：`(会话, key)`。
    fn started_on_a(&self, title: &str) -> (String, String) {
        let s = begin(&self.a, "claude");
        let k = self.a.task(title);
        patch(&self.a, &s, p(&k, Operation::Start));
        self.sync();
        (s, k)
    }
}

fn begin(w: &World, agent_id: &str) -> String {
    let r = w.svc.begin(&agent(), begin_req(agent_id)).unwrap();
    r.result["session"]["id"].as_str().unwrap().to_owned()
}

/// 在自己的目录里开工：两台电脑的路径不会一样。
fn begin_at(w: &World, cwd: &str) -> String {
    let req = BeginRequest {
        cwd: Some(cwd.into()),
        ..begin_req("claude")
    };
    let r = w.svc.begin(&agent(), req).unwrap();
    r.result["session"]["id"].as_str().unwrap().to_owned()
}

fn say(w: &World, session: &str, key: &str, text: &str) {
    w.svc
        .add_progress(
            &agent(),
            &w.target(Some(session)),
            ProgressRequest::task(key, text),
        )
        .unwrap();
}

/// 任务的全部进度，新的在前。
fn told(w: &World, key: &str) -> Vec<String> {
    let id = w.col(key, "id");
    let all = w.scalar(&format!(
        "SELECT json_group_array(summary) FROM (SELECT summary FROM progress_updates
         WHERE work_item_id = '{}' ORDER BY created_at DESC, id DESC)",
        id.as_str().unwrap()
    ));
    serde_json::from_str(all.as_str().unwrap()).unwrap()
}

fn begin_req(agent_id: &str) -> BeginRequest {
    BeginRequest {
        selector: ProjectSelector {
            code: Some("ATM".into()),
            ..ProjectSelector::default()
        },
        ..BeginRequest::new(agent_id)
    }
}

fn patch(w: &World, session: &str, item: PatchItem) -> Written {
    w.patch_as(&agent(), Some(session), vec![item]).unwrap()
}

fn to(key: &str, name: &str) -> AssignRequest {
    AssignRequest {
        task_key: key.into(),
        to: name.into(),
        note: None,
        git: None,
    }
}

fn assign(w: &World, session: &str, req: AssignRequest) -> Written {
    w.svc
        .assign_work_item(&agent(), &w.target(Some(session)), req)
        .unwrap()
}

fn assign_refused(
    w: &World,
    session: &str,
    code: ErrorCode,
    req: AssignRequest,
) -> atm_domain::error::DomainError {
    w.refused(code, || {
        w.svc
            .assign_work_item(&agent(), &w.target(Some(session)), req)
    })
}

fn brief(w: &World, session: &str) -> Value {
    w.svc
        .brief(
            &agent(),
            "ATM",
            &BriefRequest {
                session: Some(session.into()),
                max_chars: 5000,
                ..BriefRequest::default()
            },
        )
        .unwrap()
}

fn ready_list(w: &World) -> Vec<String> {
    let r = w
        .svc
        .task_list(
            &agent(),
            "ATM",
            &TaskListRequest {
                ready_only: true,
                ..TaskListRequest::default()
            },
        )
        .unwrap();
    keys(&r["items"], "key")
}

fn keys(v: &Value, field: &str) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|i| i[field].as_str().unwrap().to_owned())
        .collect()
}

/// 任务在 brief 里被当成要做的事列出来的地方。
fn listed(b: &Value, key: &str) -> Vec<&'static str> {
    let has = |v: &Value| v.to_string().contains(key);
    [
        ("next", &b["next"]),
        ("stale", &b["stale"]),
        ("currentTask", &b["currentTask"]),
        ("replies", &b["replies"]),
        ("own", &b["own"]),
    ]
    .into_iter()
    .filter(|(_, v)| has(v))
    .map(|(n, _)| n)
    .collect()
}

/// A 上的领取在 B 看来过期了（断电之后又过了十分钟）。
fn lease_ran_out(w: &World, key: &str) {
    w.exec(&format!(
        "UPDATE work_items SET claim_lease_until = '{PAST}' WHERE project_id = 'PA' AND local_no = {}",
        key.rsplit('-').next().unwrap()
    ));
}

fn git(uncommitted: usize, unpushed: bool) -> Option<GitFacts> {
    Some(GitFacts {
        branch: Some("feat/x".into()),
        head: Some("0123456789abcdef".into()),
        uncommitted,
        unpushed: Some(unpushed),
        code: None,
        dir: Some("R:/仓库".into()),
    })
}

/// 代码没带成：原因，以及怎么办。
fn stuck(uncommitted: usize, unpushed: bool) -> Option<GitFacts> {
    let failed = ("超过 24 MB".to_owned(), "提交并推送后再发一次".to_owned());
    git(uncommitted, unpushed).map(|g| GitFacts {
        code: Some(Carried {
            failed: Some(failed),
            ..Carried::default()
        }),
        ..g
    })
}

#[test]
fn a_half_done_task_moves_with_its_note_and_starts_on_the_other_computer() {
    let p2 = pair("as-handoff");
    let (sa, k) = p2.started_on_a("写同步");
    let before = p2.a.version(&k);
    let r = assign(
        &p2.a,
        &sa,
        AssignRequest {
            note: Some("接口写完了，剩测试".into()),
            git: stuck(3, true),
            // 电脑名不分大小写。
            ..to(&k, OFFICE)
        },
    );
    let note = "接口写完了，剩测试\n代码：分支 feat/x @ 01234567，3 处改动没提交，有提交没推送；没能带过去（超过 24 MB）";
    assert_eq!(r.result["assigned"]["to"], OFFICE);
    assert_eq!(r.result["assigned"]["here"], false);
    let warning = r.result["assigned"]["warning"].as_str().unwrap();
    assert!(
        warning.contains("3 处改动没提交") && warning.ends_with("：提交并推送后再发一次"),
        "{warning}"
    );

    // 状态留着，领取放掉，说明是一条进度；会话腾出手来。
    assert_eq!(status(&p2.a, &k), "IN_PROGRESS");
    assert_eq!(p2.a.col(&k, "claimed_by_session_id"), Value::Null);
    assert_eq!(p2.a.col(&k, "assigned_site"), 1);
    assert_eq!(p2.a.version(&k), before + 1);
    assert_eq!(
        p2.a.scalar(
            "SELECT summary FROM progress_updates ORDER BY created_at DESC, id DESC LIMIT 1"
        ),
        note
    );
    assert_eq!(p2.a.session(&sa, "current_work_item_id"), Value::Null);

    // 原来那台不再当它是要做的事。
    let on_a = brief(&p2.a, &sa);
    assert_eq!(listed(&on_a, &k), [""; 0], "{on_a}");
    assert!(on_a.get("assigned").is_none());

    // 另一台：最前面就是它，说明不用另查；开工直接成功。
    p2.sync();
    let sb = begin(&p2.b, "claude");
    let on_b = brief(&p2.b, &sb);
    assert_eq!(on_b["next"][0], k.as_str(), "{on_b}");
    assert_eq!(on_b["nextTitles"][&k], "写同步");
    assert_eq!(
        on_b["assigned"],
        json!([{ "key": k, "from": "mac-mini", "note": note }])
    );
    // 同一段说明不写两遍。
    assert_eq!(on_b.to_string().matches("接口写完了").count(), 1, "{on_b}");
    patch(&p2.b, &sb, p(&k, Operation::Start));
    let after = brief(&p2.b, &sb);
    assert_eq!(after["currentTask"]["key"], k.as_str());
    assert_eq!(after["recentProgress"], note, "{after}");
    assert!(after.get("assigned").is_none(), "{after}");
}

#[test]
fn an_unstarted_task_only_gets_the_owner() {
    let p2 = pair("as-ready");
    let sa = begin(&p2.a, "claude");
    let (k, other) = (p2.a.task("还没开工"), p2.a.task("别的"));
    p2.sync();
    let sb = begin(&p2.b, "claude");
    let ready = brief(&p2.a, &sa)["ready"].as_i64().unwrap();
    // 说明可以带；机器号也认，不分大小写。
    assign(
        &p2.a,
        &sa,
        AssignRequest {
            note: Some("在那台上装了工具链".into()),
            ..to(&k, "s1")
        },
    );
    assert_eq!(status(&p2.a, &k), "READY");
    assert_eq!(p2.a.col(&k, "assigned_site"), 1);

    let on_a = brief(&p2.a, &sa);
    assert_eq!(listed(&on_a, &k), [""; 0], "{on_a}");
    assert_eq!(on_a["ready"], ready - 1);
    assert_eq!(ready_list(&p2.a), [other.as_str()]);

    p2.sync();
    // 后建的、优先级一样的排在前面；归这台的仍然最先。
    let newer = {
        let r =
            p2.b.create_as(&agent(), Some(&sb), vec![item("更新的")])
                .unwrap();
        r.result["items"][0]["key"].as_str().unwrap().to_owned()
    };
    let on_b = brief(&p2.b, &sb);
    assert_eq!(on_b["next"][0], k.as_str(), "{on_b}");
    assert!(on_b["next"].to_string().contains(&newer));
    assert_eq!(on_b["assigned"][0]["note"], "在那台上装了工具链");
    assert_eq!(on_b["ready"], 3);
    // 前置没做完的不算能开工。
    p2.b.create_as(
        &agent(),
        Some(&sb),
        vec![atm_service::work::CreateItem {
            depends_on: vec![newer],
            ..item("要等更新的")
        }],
    )
    .unwrap();
    assert_eq!(brief(&p2.b, &sb)["ready"], 3);
}

/// 从窗口交往往不写说明：沿用最后写的那条进度，不拿套话盖住它。开工前、开工后看到的都是原话。
#[test]
fn without_a_note_the_last_word_goes_along() {
    let p2 = pair("as-last-word");
    let (sa, k) = p2.started_on_a("没写说明");
    say(&p2.a, &sa, &k, "接口写完了，下一步补 e2e");
    let quiet = |git: Option<GitFacts>| {
        let req = AssignRequest {
            git,
            ..to(&k, OFFICE)
        };
        p2.a.svc
            .assign_work_item(&user(), &p2.a.target(None), req)
            .unwrap();
    };
    quiet(git(0, false));
    p2.sync();
    let sb = begin_at(&p2.b, "/Users/me/atm");
    let note = "接口写完了，下一步补 e2e\n代码：分支 feat/x @ 01234567，都已提交并推送";
    let on_b = brief(&p2.b, &sb);
    assert_eq!(on_b["assigned"][0]["note"], note, "{on_b}");
    patch(&p2.b, &sb, p(&k, Operation::Start));
    assert_eq!(brief(&p2.b, &sb)["recentProgress"], note);

    // 代码没变：不再记一条一样的。变了：只换代码那一行。
    quiet(git(0, false));
    assert_eq!(told(&p2.a, &k).len(), 2, "{:?}", told(&p2.a, &k));
    quiet(git(2, false));
    assert_eq!(
        told(&p2.a, &k)[0],
        "接口写完了，下一步补 e2e\n代码：分支 feat/x @ 01234567，2 处改动没提交"
    );
    // 没查到代码：进度里已经有了，不再写；说明照样带着。
    quiet(None);
    assert_eq!(told(&p2.a, &k).len(), 3);
    assert_eq!(
        p2.a.scalar(
            "SELECT json_extract(payload_json, '$.note') FROM events WHERE type = 'work.assigned' ORDER BY seq DESC LIMIT 1"
        ),
        told(&p2.a, &k)[0].as_str()
    );
}

/// 照回执的提醒推送后再发一次、忘了带说明：第一次的说明还在。
#[test]
fn sending_it_again_keeps_the_first_note() {
    let p2 = pair("as-again");
    let (sa, k) = p2.started_on_a("再发一次");
    let send = |note: Option<&str>, git| {
        assign(
            &p2.a,
            &sa,
            AssignRequest {
                note: note.map(str::to_owned),
                git,
                ..to(&k, OFFICE)
            },
        )
    };
    let r = send(Some("做到一半，剩测试"), stuck(1, true));
    assert!(r.result["assigned"]["warning"].is_string());
    assign(&p2.a, &sa, to(&k, "here"));
    let r = send(None, git(0, false));
    assert!(r.result["assigned"].get("warning").is_none());
    p2.sync();
    let sb = begin_at(&p2.b, "/Users/me/atm");
    assert_eq!(
        brief(&p2.b, &sb)["assigned"][0]["note"],
        "做到一半，剩测试\n代码：分支 feat/x @ 01234567，都已提交并推送"
    );
}

/// 用户在这台回的话，那台没有 `replies` 可看：一起写进说明，也不盖住 Agent 说到哪了。
#[test]
fn the_users_answer_goes_along() {
    let p2 = pair("as-answer");
    let (sa, k) = p2.started_on_a("问过用户");
    say(&p2.a, &sa, &k, "两种做法都写了草稿");
    patch(&p2.a, &sa, wait(&k, Operation::WaitUser, "选哪种"));
    let reply = ReplyRequest {
        task_key: k.clone(),
        text: "选第二种".into(),
        question: None,
    };
    p2.a.svc
        .reply_work_item(&user(), &p2.a.target(None), reply)
        .unwrap();
    let req = AssignRequest {
        git: git(0, false),
        ..to(&k, OFFICE)
    };
    p2.a.svc
        .assign_work_item(&user(), &p2.a.target(None), req)
        .unwrap();
    p2.sync();
    let sb = begin_at(&p2.b, "/Users/me/atm");
    assert_eq!(
        brief(&p2.b, &sb)["assigned"][0]["note"],
        "两种做法都写了草稿\n用户回复：选第二种\n代码：分支 feat/x @ 01234567，都已提交并推送"
    );
}

/// 从来没说过什么：有代码状态就只写代码状态，没有就什么都不写。
#[test]
fn nothing_said_means_no_filler() {
    let p2 = pair("as-silent");
    let (sa, k) = p2.started_on_a("没写过进度");
    assign(&p2.a, &sa, to(&k, OFFICE));
    assert_eq!(told(&p2.a, &k), [""; 0]);
    p2.sync();
    let sb = begin_at(&p2.b, "/Users/me/atm");
    assert_eq!(
        brief(&p2.b, &sb)["assigned"],
        json!([{ "key": k, "from": "mac-mini" }])
    );
    let req = AssignRequest {
        git: git(1, false),
        ..to(&k, OFFICE)
    };
    assign(&p2.a, &sa, req);
    assert_eq!(
        told(&p2.a, &k),
        ["代码：分支 feat/x @ 01234567，1 处改动没提交"]
    );
}

/// CLAIMED 不是开工了：放掉就回到 READY，不留领取人。
#[test]
fn a_claimed_task_goes_back_to_ready() {
    let p2 = pair("as-claimed");
    let sa = begin(&p2.a, "claude");
    let k = p2.a.task("只领了");
    patch(&p2.a, &sa, p(&k, Operation::Claim));
    assign(&p2.a, &sa, to(&k, OFFICE));
    assert_eq!(status(&p2.a, &k), "READY");
    assert_eq!(p2.a.col(&k, "assignee_agent_id"), Value::Null);
    assert_eq!(p2.a.count("SELECT count(*) FROM progress_updates"), 0);
}

/// 归另一台的，这台的 Agent 不能开工，也不能靠自动补的 start 混过去；用户不受限制。
#[test]
fn agents_do_not_start_what_belongs_to_the_other_computer() {
    let p2 = pair("as-guard");
    let sa = begin(&p2.a, "claude");
    let k = p2.a.task("归办公室");
    assign(&p2.a, &sa, to(&k, OFFICE));
    for op in [
        Operation::Start,
        Operation::Claim,
        Operation::Complete,
        Operation::Verify,
    ] {
        let e = p2.a.refused(ErrorCode::TASK_ALREADY_CLAIMED, || {
            p2.a.patch_as(&agent(), Some(&sa), vec![p(&k, op)])
        });
        assert_eq!(e.reason, Some("ASSIGNED"), "{op:?} {e:?}");
        assert!(e.message.contains(OFFICE), "{}", e.message);
        assert_eq!(
            e.details["next"],
            json!({ "operation": "assign", "task_key": k, "assign_to": "here" })
        );
    }
    let blocked = p2.a.refused(ErrorCode::TASK_ALREADY_CLAIMED, || {
        p2.a.patch_as(&agent(), Some(&sa), vec![block(&k, "缺东西")])
    });
    assert_eq!(blocked.reason, Some("ASSIGNED"));
    // 进度平时尽力补 start，补不上就只记进度；归另一台时要说出来。
    let progress = p2.a.refused(ErrorCode::TASK_ALREADY_CLAIMED, || {
        p2.a.svc.add_progress(
            &agent(),
            &p2.a.target(Some(&sa)),
            ProgressRequest::task(&k, "做了一点"),
        )
    });
    assert_eq!(progress.reason, Some("ASSIGNED"));

    let v = p2.a.version(&k);
    p2.a.patch_as(&user(), None, vec![p(&k, Operation::Start).version(v)])
        .unwrap();
    // 已经做完的，说它做完了，不叫人去拿。
    let v = p2.a.version(&k);
    p2.a.patch_as(&user(), None, vec![p(&k, Operation::Complete).version(v)])
        .unwrap();
    p2.a.refused(ErrorCode::INVALID_TRANSITION, || {
        p2.a.patch_as(&agent(), Some(&sa), vec![p(&k, Operation::Start)])
    });
}

/// 断电：那台没来得及交。领取没过期时说清到几点，过期之后一次调用就拿过来。
#[test]
fn power_loss_is_taken_over_once_the_lease_ran_out() {
    let p2 = pair("as-power");
    let (_, k) = p2.started_on_a("那台停电了");
    let sb = begin(&p2.b, "claude");
    let e = assign_refused(&p2.b, &sb, ErrorCode::TASK_ALREADY_CLAIMED, to(&k, "here"));
    assert_eq!(e.reason, Some("REMOTE_CLAIM"));
    assert!(e.message.contains("mac-mini"), "{}", e.message);
    let wait = e.details["retry_after_ms"].as_i64().unwrap();
    assert!(wait > 9 * 60_000 && wait <= 10 * 60_000, "{wait}");

    lease_ran_out(&p2.b, &k);
    let r = assign(&p2.b, &sb, to(&k, "here"));
    assert_eq!(r.result["assigned"]["here"], true);
    assert_eq!(status(&p2.b, &k), "IN_PROGRESS");
    assert_eq!(p2.b.col(&k, "claimed_by_session_id"), Value::Null);
    let b = brief(&p2.b, &sb);
    assert_eq!(b["next"][0], k.as_str(), "{b}");
    // 在这台上拿的，不是交过来的。
    assert!(b.get("assigned").is_none(), "{b}");
    patch(&p2.b, &sb, p(&k, Operation::Start));

    // 那台开机：同步之后领取已经不是它的，它也不再把这个任务当成自己的事。
    p2.sync();
    let sa = begin(&p2.a, "claude");
    let on_a = brief(&p2.a, &sa);
    assert_eq!(listed(&on_a, &k), [""; 0], "{on_a}");
    let e = p2.a.refused(ErrorCode::TASK_ALREADY_CLAIMED, || {
        p2.a.patch_as(&agent(), Some(&sa), vec![p(&k, Operation::Start)])
    });
    assert_eq!(e.reason, Some("REMOTE_CLAIM"));
    assert!(e.message.contains(OFFICE), "{}", e.message);
}

/// 断电接手时 Agent 多半直接开工、不知道有 assign：第一个报错就说清是哪台、到几点、怎么拿，不让它先补版本。
#[test]
fn a_direct_start_says_which_computer_and_how_to_take_it() {
    let p2 = pair("as-direct");
    let (_, k) = p2.started_on_a("接着做");
    let sb = begin_at(&p2.b, "/Users/me/atm");
    let take = json!({ "operation": "assign", "task_key": k, "assign_to": "here" });
    let v = p2.b.version(&k);
    let refused = |item: PatchItem| {
        let e = p2.b.refused(ErrorCode::TASK_ALREADY_CLAIMED, || {
            p2.b.patch_as(&agent(), Some(&sb), vec![item])
        });
        assert_eq!(e.reason, Some("REMOTE_CLAIM"), "{e:?}");
        assert!(e.message.contains("mac-mini"), "{}", e.message);
        assert_eq!(e.details["next"], take);
        e
    };
    for op in [Operation::Start, Operation::Claim, Operation::Complete] {
        for item in [p(&k, op), p(&k, op).version(v)] {
            let e = refused(item);
            assert!(e.message.contains("过期"), "{}", e.message);
            assert!(e.details["retry_after_ms"].as_i64().unwrap() > 9 * 60_000);
        }
    }
    let progress = p2.b.refused(ErrorCode::TASK_ALREADY_CLAIMED, || {
        p2.b.svc.add_progress(
            &agent(),
            &p2.b.target(Some(&sb)),
            ProgressRequest::task(&k, "做了一点"),
        )
    });
    assert_eq!(progress.reason, Some("REMOTE_CLAIM"));

    // 过期之后：下一步直接就是拿过来，不用再等。
    lease_ran_out(&p2.b, &k);
    for op in [Operation::Start, Operation::Complete] {
        let e = refused(p(&k, op));
        assert!(e.details.get("retry_after_ms").is_none(), "{e:?}");
    }
    // 说明了要接管的照旧。
    let mut item = p(&k, Operation::Start).version(v);
    item.takeover_stale = true;
    patch(&p2.b, &sb, item);
    assert_eq!(p2.b.col(&k, "claimed_by_session_id"), sb.as_str());
}

/// 用户不受租约限制：知道那台已经关了，就能马上拿过来。
#[test]
fn the_user_can_take_a_live_remote_claim() {
    let p2 = pair("as-user");
    let (_, k) = p2.started_on_a("用户说了算");
    p2.b.svc
        .assign_work_item(&user(), &p2.b.target(None), to(&k, "here"))
        .unwrap();
    assert_eq!(p2.b.col(&k, "claimed_by_session_id"), Value::Null);
    assert_eq!(p2.b.col(&k, "assigned_site"), 1);
}

/// 派出去的 Claude 正在做：要先停掉它才交得走，否则那台再派一次就是两个会话一起改。它自己拆出来领着的子任务也一样；
/// 别的会话领着的不受影响。会话自己说完要交的不拦；已经结束的派单不算。
#[test]
fn a_task_a_dispatched_session_is_working_on_cannot_be_handed_over() {
    let p2 = pair("dispatched");
    let (s, k) = p2.started_on_a("派出去的");
    p2.a.exec(&format!(
        "UPDATE agent_sessions SET client_identity = '71:134@claude-code' WHERE id = '{s}'"
    ));
    let under = |parent: &str, title: &str| {
        let r =
            p2.a.create_as(
                &agent(),
                Some(&s),
                vec![CreateItem {
                    parent_key: Some(parent.into()),
                    ..item(title)
                }],
            )
            .unwrap();
        r.result["items"][0]["key"].as_str().unwrap().to_owned()
    };
    let child = under(&k, "它拆出来的");
    patch(&p2.a, &s, p(&child, Operation::Start));
    let other = p2.a.task("别的会话在做的");
    patch(&p2.a, &begin(&p2.a, "codex"), p(&other, Operation::Start));
    // `pid` 是派单记下的进程；npm 装的 claude 隔着 cmd.exe，和会话报的不是同一个。
    let run = |k: &str, state: &str, pid: u32| {
        let id = p2.a.col(k, "id");
        p2.a.exec(&format!(
            "INSERT OR REPLACE INTO dispatch_runs (run, project_code, task_key, title, task_id, origin, state, session_id, pid, process_identity, created_at, cwd, log_root)
             VALUES ('r1', 'PA', '{k}', 't', '{}', 'desktop', '{state}', 'x', {pid}, 'win32:134', '{T0}', '/', 'CURRENT')",
            id.as_str().unwrap()
        ))
    };
    run(&k, "running", 7);
    let by_user = |k: &str| {
        p2.a.svc
            .assign_work_item(&user(), &p2.a.target(None), to(k, OFFICE))
    };
    let refused = |k: &str| {
        let before = p2.a.col(k, "version");
        let holder = p2.a.col(k, "claimed_by_session_id");
        let e = by_user(k).unwrap_err();
        assert_eq!(
            (e.code, e.reason),
            (ErrorCode::TASK_ALREADY_CLAIMED, Some("DISPATCH_RUNNING"))
        );
        assert!(
            e.message.contains(k) && e.message.contains(OFFICE),
            "{}",
            e.message
        );
        assert_eq!(p2.a.col(k, "claimed_by_session_id"), holder);
        assert_eq!(p2.a.col(k, "assigned_site"), Value::Null);
        assert_eq!(p2.a.col(k, "version"), before);
    };
    refused(&k);
    refused(&child);
    by_user(&other).unwrap();

    // 它放下了点名的那个、只留着子任务：按进程认得出来。
    run(&k, "running", 71);
    patch(&p2.a, &s, p(&k, Operation::Release));
    refused(&child);

    assign(&p2.a, &s, to(&child, OFFICE));
    assert_eq!(p2.a.col(&child, "assigned_site"), 1);
    run(&k, "cancelled", 71);
    by_user(&k).unwrap();

    // 刚派出去、还没领：别的 Agent 也交不走。
    let fresh = p2.a.task("刚派出去的");
    run(&fresh, "running", 72);
    let e = assign_refused(
        &p2.a,
        &begin(&p2.a, "kimi"),
        ErrorCode::TASK_ALREADY_CLAIMED,
        to(&fresh, OFFICE),
    );
    assert_eq!(e.reason, Some("DISPATCH_RUNNING"));

    // 领着父任务的会话要交走父任务，底下却有一个刚派出去的：一起走的每个都要看，一个也不动。
    let parent = p2.a.task("自己领着的");
    patch(&p2.a, &s, p(&parent, Operation::Start));
    let sent = under(&parent, "底下派出去的");
    run(&sent, "running", 73);
    let e = assign_refused(
        &p2.a,
        &s,
        ErrorCode::TASK_ALREADY_CLAIMED,
        to(&parent, OFFICE),
    );
    assert_eq!(e.reason, Some("DISPATCH_RUNNING"));
    assert!(e.message.contains(&sent), "{}", e.message);
    assert_ne!(p2.a.col(&parent, "claimed_by_session_id"), Value::Null);
    for k in [&parent, &sent] {
        assert_eq!(p2.a.col(k, "assigned_site"), Value::Null);
    }
}

/// 换一个 Agent 接：它看到的与原来那个一样；它自己名下一堆旧账也不把交来的挤掉。
#[test]
fn another_agent_takes_over_ahead_of_its_own_old_tasks() {
    let p2 = pair("as-other-agent");
    let (sa, k) = p2.started_on_a("换人做");
    // claude 在 B 上留下的旧账：做到一半、没人领着，都比交来的新。
    let old: Vec<String> = (0..4)
        .map(|i| {
            let sb = begin(&p2.b, "claude");
            let r =
                p2.b.create_as(&agent(), Some(&sb), vec![item(&format!("旧账 {i}"))])
                    .unwrap();
            let key = r.result["items"][0]["key"].as_str().unwrap().to_owned();
            patch(&p2.b, &sb, p(&key, Operation::Start));
            end(&p2.b, &sb);
            key
        })
        .collect();
    assign(&p2.a, &sa, to(&k, OFFICE));
    p2.sync();
    p2.b.exec(
        "UPDATE work_items SET updated_at = '2999-01-01T00:00:00.000Z' WHERE title LIKE '旧账%'",
    );
    for who in ["claude", "codex"] {
        let sb = begin(&p2.b, who);
        let b = brief(&p2.b, &sb);
        assert_eq!(b["next"][0], k.as_str(), "{who} {b}");
        assert_eq!(b["assigned"][0]["key"], k.as_str(), "{who} {b}");
        // 交来的只在 `assigned` 里，`stale` 留给旧账。
        assert_eq!(listed(&b, &k), ["next"], "{who} {b}");
    }
    let sx = begin(&p2.b, "codex");
    patch(&p2.b, &sx, p(&k, Operation::Start));
    assert_eq!(p2.b.col(&k, "assignee_agent_id"), "codex");
    assert_eq!(old.len(), 4);
}

fn end(w: &World, session: &str) -> Written {
    end_saying(w, session, "先到这", &[])
}

/// 收工，领取放不放由调用方定。
fn leave(w: &World, session: &str, outcome: Outcome, release_claims: bool) {
    let req = EndRequest {
        outcome,
        summary: "先到这".into(),
        next: vec!["接着做".into()],
        release_claims,
        retirement_reason: (outcome == Outcome::Retired).then(|| "CONTEXT_COMPACTED".into()),
        git: None,
        code: None,
    };
    w.svc
        .end_session(&agent(), &w.target(Some(session)), req)
        .unwrap();
}

fn end_saying(w: &World, session: &str, summary: &str, next: &[&str]) -> Written {
    w.svc
        .end_session(
            &agent(),
            &w.target(Some(session)),
            EndRequest {
                outcome: Outcome::Paused,
                summary: summary.into(),
                next: next.iter().map(|n| (*n).to_owned()).collect(),
                release_claims: true,
                retirement_reason: None,
                git: None,
                code: None,
            },
        )
        .unwrap()
}

#[test]
fn waiting_and_blocked_tasks_keep_their_reasons() {
    let p2 = pair("as-waiting");
    let sa = begin(&p2.a, "claude");
    let (w, b) = (p2.a.task("等用户"), p2.a.task("受阻"));
    patch(&p2.a, &sa, wait(&w, Operation::WaitUser, "等你点头"));
    patch(&p2.a, &sa, block(&b, "缺权限"));
    for k in [&w, &b] {
        assign(&p2.a, &sa, to(k, OFFICE));
    }
    p2.sync();
    assert_eq!(status(&p2.b, &w), "WAITING_USER");
    assert_eq!(p2.b.col(&w, "waiting_for"), "等你点头");
    assert_eq!(status(&p2.b, &b), "BLOCKED");
    assert_eq!(p2.b.col(&b, "blocked_reason"), "缺权限");
    assert_eq!(
        p2.b.count("SELECT count(*) FROM blockers WHERE status = 'ACTIVE'"),
        1
    );
    // 等着的不能直接开工：看得到，但不进 next。
    let sb = begin(&p2.b, "claude");
    let on_b = brief(&p2.b, &sb);
    assert_eq!(on_b["next"], json!([]), "{on_b}");
    assert_eq!(on_b["assigned"].as_array().unwrap().len(), 2);
    assert_eq!(on_b["assigned"][0]["status"], "BLOCKED", "{on_b}");
    assert_eq!(on_b["assigned"][1]["status"], "WAITING_USER", "{on_b}");

    // 用户在 B 上回了话：B 上接，A 上不提。
    p2.b.svc
        .reply_work_item(
            &user(),
            &p2.b.target(None),
            ReplyRequest {
                task_key: w.clone(),
                text: "可以".into(),
                question: None,
            },
        )
        .unwrap();
    // 在 A 上对交走的那个说了句话：也不归 A 的 Agent 接。
    p2.a.svc
        .reply_work_item(
            &user(),
            &p2.a.target(None),
            ReplyRequest {
                task_key: b.clone(),
                text: "权限开好了".into(),
                question: None,
            },
        )
        .unwrap();
    p2.sync();
    let on_b = brief(&p2.b, &sb);
    assert!(listed(&on_b, &w).contains(&"replies"), "{on_b}");
    let on_a = brief(&p2.a, &sa);
    for k in [&w, &b] {
        assert_eq!(listed(&on_a, k), [""; 0], "{on_a}");
    }
}

/// 对方会话的 ONLINE 只是占位：用户回了话，等着的任务要还给大家，不能以为那边还有人在做。
#[test]
fn a_reply_frees_a_task_held_from_the_other_computer() {
    let p2 = pair("as-reply");
    let (sa, k) = p2.started_on_a("等回复");
    patch(&p2.a, &sa, wait(&k, Operation::WaitUser, "选哪个"));
    p2.sync();
    assert_eq!(p2.b.session(&sa, "connection_state"), "ONLINE");
    assert_eq!(p2.b.session(&sa, "origin_site"), 0);
    // 等着的任务不占租约；那边领着它的会话在这台上看不出在不在。
    p2.b.svc
        .reply_work_item(
            &user(),
            &p2.b.target(None),
            ReplyRequest {
                task_key: k.clone(),
                text: "选第二个".into(),
                question: None,
            },
        )
        .unwrap();
    assert_eq!(status(&p2.b, &k), "READY");
    assert_eq!(p2.b.col(&k, "claimed_by_session_id"), Value::Null);
}

/// 没结束的子任务一起走；结束了的不动，别的会话正做着的留下。
#[test]
fn open_subtasks_go_along() {
    let p2 = pair("as-children");
    let sa = begin(&p2.a, "claude");
    let sx = begin(&p2.a, "codex");
    let parent = p2.a.task("父任务");
    let under = |title: &str, parent: &str| {
        let r =
            p2.a.create_as(
                &agent(),
                Some(&sa),
                vec![CreateItem {
                    parent_key: Some(parent.into()),
                    ..item(title)
                }],
            )
            .unwrap();
        r.result["items"][0]["key"].as_str().unwrap().to_owned()
    };
    let (done, open, busy) = (
        under("做完的", &parent),
        under("没做的", &parent),
        under("别人正做的", &parent),
    );
    let deep = under("孙任务", &open);
    patch(&p2.a, &sa, p(&done, Operation::Complete));
    patch(&p2.a, &sx, p(&busy, Operation::Start));
    let r = assign(&p2.a, &sa, to(&parent, OFFICE));
    assert_eq!(r.result["assigned"]["count"], 3);
    let site = |k: &str| p2.a.col(k, "assigned_site");
    assert_eq!(
        [site(&parent), site(&open), site(&deep)],
        [json!(1), json!(1), json!(1)]
    );
    assert_eq!([site(&done), site(&busy)], [Value::Null, Value::Null]);
    assert_eq!(p2.a.col(&busy, "claimed_by_session_id"), sx.as_str());
}

#[test]
fn assigning_back_returns_it() {
    let p2 = pair("as-back");
    let (sa, k) = p2.started_on_a("来回");
    assign(&p2.a, &sa, to(&k, OFFICE));
    p2.sync();
    let sb = begin(&p2.b, "claude");
    patch(&p2.b, &sb, p(&k, Operation::Start));
    assign(
        &p2.b,
        &sb,
        AssignRequest {
            note: Some("Windows 上的部分做完了".into()),
            ..to(&k, "MAC-MINI")
        },
    );
    p2.sync();
    let on_a = brief(&p2.a, &sa);
    assert_eq!(on_a["next"][0], k.as_str(), "{on_a}");
    assert_eq!(on_a["assigned"][0]["from"], OFFICE);
    assert_eq!(on_a["assigned"][0]["note"], "Windows 上的部分做完了");
    assert_eq!(listed(&brief(&p2.b, &sb), &k), [""; 0]);
    patch(&p2.a, &sa, p(&k, Operation::Start));

    // 不指定：谁都能接，正做着的不放手。
    let r = assign(&p2.a, &sa, to(&k, ""));
    assert_eq!(r.result["assigned"]["to"], Value::Null);
    assert_eq!(p2.a.col(&k, "assigned_site"), Value::Null);
    assert_eq!(p2.a.col(&k, "claimed_by_session_id"), sa.as_str());
}

/// 交了又反悔：另一台还没碰过，这台自己拿回来就行。
#[test]
fn here_takes_back_what_nobody_started() {
    let p2 = pair("as-regret");
    let (sa, k) = p2.started_on_a("反悔");
    assign(&p2.a, &sa, to(&k, OFFICE));
    assign(&p2.a, &sa, to(&k, "here"));
    patch(&p2.a, &sa, p(&k, Operation::Start));
    assert_eq!(p2.a.col(&k, "claimed_by_session_id"), sa.as_str());
}

#[test]
fn the_wrong_name_the_wrong_task_and_someone_elses_task_are_refused() {
    let p2 = pair("as-refuse");
    let sa = begin(&p2.a, "claude");
    let sx = begin(&p2.a, "codex");
    let k = p2.a.task("别人的");
    patch(&p2.a, &sx, p(&k, Operation::Start));

    let e = assign_refused(&p2.a, &sa, ErrorCode::INVALID_ARGUMENT, to(&k, "笔记本"));
    assert!(
        e.message.contains("mac-mini（S0）") && e.message.contains("办公室（S1）"),
        "{}",
        e.message
    );
    // 名册里没有的机器号也不收。
    assign_refused(&p2.a, &sa, ErrorCode::INVALID_ARGUMENT, to(&k, "S9"));
    // 这台上别的会话正做着的不能替它交；用户可以。
    assign_refused(&p2.a, &sa, ErrorCode::CLAIM_NOT_OWNED, to(&k, OFFICE));
    p2.a.svc
        .assign_work_item(&user(), &p2.a.target(None), to(&k, OFFICE))
        .unwrap();
    assert_eq!(p2.a.col(&k, "claimed_by_session_id"), Value::Null);

    let done = p2.a.task("做完了");
    p2.a.s1(p(&done, Operation::Complete)).unwrap();
    assign_refused(&p2.a, &sa, ErrorCode::INVALID_TRANSITION, to(&done, OFFICE));

    // 重名时按机器号。
    p2.a.svc
        .store()
        .write(|tx| {
            sites::store_names(
                tx,
                &BTreeMap::from([(0, "PC".to_owned()), (1, "pc".to_owned())]),
            )
            .map(|_| ())
        })
        .unwrap();
    let e = assign_refused(&p2.a, &sa, ErrorCode::INVALID_ARGUMENT, to(&k, "PC"));
    assert!(e.message.contains("S1"), "{}", e.message);
}

/// 搁置的一交就回来。只是放掉领取本来不算「动了」（迁移 0009）：那台丢下很久、已经自动搁置的，拿过来也要回来。
#[test]
fn assigning_wakes_a_shelved_task() {
    let p2 = pair("as-shelved");
    let (sa, k) = p2.started_on_a("放着的");
    lease_ran_out(&p2.b, &k);
    p2.b.exec(&format!(
        "INSERT INTO work_item_shelf (project_id, work_item_id, state, source, at)
         SELECT 'PA', id, 'SHELVED', 'AUTO', '{T0}' FROM work_items"
    ));
    let sb = begin(&p2.b, "codex");
    assign(&p2.b, &sb, to(&k, "here"));
    assert_eq!(p2.b.count("SELECT count(*) FROM work_item_shelf"), 0);
    assert_eq!(brief(&p2.b, &sb)["next"][0], k.as_str());

    p2.a.svc
        .shelve_work_item(
            &agent(),
            &p2.a.target(Some(&sa)),
            ShelveRequest {
                task_key: k.clone(),
                shelve: true,
                until: None,
                note: None,
            },
        )
        .unwrap();
    assign(&p2.a, &sa, to(&k, OFFICE));
    assert_eq!(p2.a.count("SELECT count(*) FROM work_item_shelf"), 0);
}

/// 交过去的那台正搁置着它，而这边还不知道：交过去就回来，不能躺在搁置里没人看见（4.0 整栈评审第 2 轮 R2-2）。
#[test]
fn a_task_handed_over_comes_off_the_shelf_of_the_other_computer() {
    let p2 = pair("as-shelved-there");
    let (sa, k) = p2.started_on_a("放着的");
    p2.b.svc
        .shelve_work_item(
            &user(),
            &p2.b.target(None),
            ShelveRequest {
                task_key: k.clone(),
                shelve: true,
                until: None,
                note: None,
            },
        )
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    assign(&p2.a, &sa, to(&k, OFFICE));
    p2.sync();
    p2.sync();
    for w in [&p2.a, &p2.b] {
        assert_eq!(w.count("SELECT count(*) FROM work_item_shelf"), 0);
    }
    let sb = begin(&p2.b, "codex");
    assert_eq!(brief(&p2.b, &sb)["next"][0], k.as_str());
}

/// 上层搁置着、下面有人在做（分开搁置就会这样）：带说明地搁置下面那个、收工留话，上层都不回来，两台都一样；单独记一条
/// 进度才算接着做了（4.0 整栈评审第 3 轮 R3-1）。
#[test]
fn a_note_on_a_subtask_leaves_its_shelved_parent_alone() {
    for how in ["shelve", "end", "keep", "retire", "work"] {
        let p2 = pair(&format!("as-parent-{how}"));
        let s = begin(&p2.a, "claude");
        let parent = p2.a.task("整条线");
        let child = p2.a.task("在做的");
        p2.a.exec(&format!(
            "UPDATE work_items SET parent_id = {} WHERE id = {}",
            p2.a.col(&parent, "id").to_string().replace('"', "'"),
            p2.a.col(&child, "id").to_string().replace('"', "'"),
        ));
        patch(&p2.a, &s, p(&child, Operation::Start));
        let shelve = |key: &str, session: Option<&str>, note: Option<&str>| {
            let req = ShelveRequest {
                task_key: key.into(),
                shelve: true,
                until: Some("2099-01-01".into()),
                note: note.map(Into::into),
            };
            let by = if session.is_some() { agent() } else { user() };
            p2.a.svc
                .shelve_work_item(&by, &p2.a.target(session), req)
                .unwrap();
        };
        shelve(&parent, None, None);
        p2.sync();
        std::thread::sleep(std::time::Duration::from_millis(5));
        match how {
            "shelve" => shelve(&child, Some(&s), Some("等发版")),
            "end" => drop(end(&p2.a, &s)),
            "keep" => leave(&p2.a, &s, Outcome::Paused, false),
            "retire" => leave(&p2.a, &s, Outcome::Retired, false),
            _ => say(&p2.a, &s, &child, "接着做了一段"),
        }
        p2.sync();
        p2.sync();
        for w in [&p2.a, &p2.b] {
            assert_eq!(
                w.count(&format!(
                    "SELECT count(*) FROM work_item_shelf WHERE state = 'SHELVED' AND until = '2099-01-01' AND work_item_id = {}",
                    p2.a.col(&parent, "id").to_string().replace('"', "'")
                )),
                i64::from(how != "work"),
                "{how}"
            );
        }
    }
}

/// 上层在另一台搁置了，这边还不知道、动了下面的任务：和一台电脑上一样，记进度、再开工、勾检查项、用户回复都把上层带回来，做完、
/// 收工不会（4.0 整栈评审第 4 轮 R4-1，与随机对照里找到的几条）。
#[test]
fn work_on_a_subtask_brings_back_a_parent_shelved_on_the_other_computer() {
    let table = [
        (0, "progress", 0),
        (8, "start", 0),
        (21, "claim", 0),
        (26, "ticks the checklist", 0),
        (13, "user replies", 0),
        // 本来就是这个状态，又报了一次。
        (11, "block with a note", 0),
        (12, "wait_user", 0),
        (22, "verify with a note", 0),
        (23, "wait_agent", 0),
        (14, "complete with a note", 1),
        (15, "complete, ticking its checklist", 1),
        (30, "ends, begins again", 1),
        (31, "ends keeping its claims, begins again", 1),
    ];
    for (what, name, stays) in table {
        let p2 = pair(&format!("as-above-{what}"));
        let mut s = begin(&p2.a, "claude");
        let parent = p2.a.task("整条线");
        let child = CreateItem {
            parent_key: Some(parent.clone()),
            checklist: vec![
                NewChecklist {
                    title: "一项".into(),
                    evidence_required: false,
                    weight: None,
                };
                usize::from(matches!(what, 15 | 26))
            ],
            ..item("在做的")
        };
        // 还有一个没做的，免得做完唯一的子任务把上层也收掉。
        let other = CreateItem {
            parent_key: Some(parent.clone()),
            ..item("还没做的")
        };
        let made =
            p2.a.create_as(&agent(), Some(&s), vec![child, other])
                .unwrap();
        let mut keys = vec![made.result["items"][0]["key"].as_str().unwrap().to_owned()];
        patch(&p2.a, &s, p(&keys[0], Operation::Start));
        if matches!(what, 11 | 12 | 22 | 23) {
            act(&p2.a, &mut s, "claude", &mut keys, (0, 0, what)).unwrap();
        }
        p2.sync();
        let req = ShelveRequest {
            task_key: parent.clone(),
            shelve: true,
            until: Some("2099-01-01".into()),
            note: None,
        };
        p2.b.svc
            .shelve_work_item(&user(), &p2.b.target(None), req)
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let step = usize::from(what == 31);
        let did = act(&p2.a, &mut s, "claude", &mut keys, (step, 0, what)).unwrap();
        assert_eq!(did, name);
        p2.sync();
        p2.sync();
        for w in [&p2.a, &p2.b] {
            let left = |key: &str| {
                let id = w.col(key, "id").to_string().replace('"', "'");
                w.count(&format!(
                    "SELECT count(*) FROM work_item_shelf WHERE state = 'SHELVED' AND until = '2099-01-01' AND work_item_id = {id}"
                ))
            };
            // 它自己动了，总是回来的。
            assert_eq!((left(&parent), left(&keys[0])), (stays, 0), "{name}");
        }
    }
}

/// 在一台（B）上搁置上层，另一台（A）正在做的子任务不跟着收走，原来怎样还怎样：在不在做只有 A 知道，B 看到的租约十分钟就
/// 过期了，断着的时候连开了工都不知道。直接搁置它自己的、领着它的会话已经断了的，照样搁置。
#[test]
fn shelving_a_parent_leaves_what_the_other_computer_is_working_on() {
    const ASIDE: &str = "2099-01-01";
    const PARENT: &str = "2099-02-02";
    // 情形，和之后 `busy` 搁到哪天（没搁置是 `None`）。
    for (case, busy_until) in [
        ("connected", None),
        ("apart", None),
        ("apart, and moved to another plan on A", None),
        ("its session is gone", Some(PARENT)),
        ("itself", Some(PARENT)),
        ("already aside", Some(ASIDE)),
        (
            "already aside, the parent is due before A hears",
            Some(ASIDE),
        ),
        ("put aside on A afterwards", Some(ASIDE)),
        ("held by a session of B that is gone", Some(PARENT)),
    ] {
        let p2 = pair("as-shelve-busy");
        let holder = if case.contains("of B") { &p2.b } else { &p2.a };
        let parent = p2.a.task("上层");
        let under = |title: &str| {
            let item = CreateItem {
                parent_key: Some(parent.clone()),
                ..item(title)
            };
            let made = p2.a.create_as(&agent(), Some("S1"), vec![item]).unwrap();
            made.result["items"][0]["key"].as_str().unwrap().to_owned()
        };
        let (busy, idle) = (under("正在做"), under("没人做"));
        p2.sync();
        let s = begin(holder, "claude");
        patch(holder, &s, p(&busy, Operation::Start));
        let shelve = |w: &World, key: &str, until: &str| {
            let req = ShelveRequest {
                task_key: key.into(),
                shelve: true,
                until: Some(until.into()),
                note: None,
            };
            w.svc
                .shelve_work_item(&user(), &w.target(None), req)
                .unwrap();
        };
        if case.starts_with("already aside") {
            shelve(&p2.a, &busy, ASIDE);
        }
        if case.contains("moved") {
            let mut item = p(&busy, Operation::Edit).version(p2.a.version(&busy));
            item.edit.parent_key = Some(Some(p2.a.task("另一个计划")));
            patch(&p2.a, &s, item);
        }
        if !case.starts_with("apart") {
            p2.sync();
            lease_ran_out(&p2.b, &busy);
        }
        if case.ends_with("gone") {
            holder.exec(&format!(
                "UPDATE agent_sessions SET connection_state = 'OFFLINE' WHERE id = '{s}'"
            ));
        }
        let itself = case == "itself";
        std::thread::sleep(std::time::Duration::from_millis(3));
        shelve(&p2.b, if itself { &busy } else { &parent }, PARENT);
        if case.contains("afterwards") {
            std::thread::sleep(std::time::Duration::from_millis(3));
            shelve(&p2.a, &busy, ASIDE);
        }
        let due = case.contains("due");
        if due {
            // 日子到了：只把 B 上的日期拨到过去，不算一次修改。
            p2.b.exec(
                "INSERT INTO sync_applying VALUES (1);
                 UPDATE work_item_shelf SET until = '2000-01-01';
                 DELETE FROM sync_applying;",
            );
            let job = Principal::system_job(JobId::StartupRecover);
            assert_eq!(p2.b.svc.wake_due(&job).unwrap()["PA"], 3);
        }
        p2.sync();
        p2.sync();
        let above = (!itself && !due).then_some(PARENT);
        let state = |w: &World| {
            [&parent, &idle, &busy].map(|key| {
                w.scalar(&format!(
                    "SELECT (SELECT until FROM work_item_shelf s WHERE s.work_item_id = '{}' AND s.state = 'SHELVED')",
                    w.col(key, "id").as_str().unwrap()
                ))
            })
        };
        // 两边连版本也一样：收到的不比自己的新，就不再说一遍。
        let version = |w: &World| {
            w.scalar(&format!(
                "SELECT (SELECT rev FROM sync_heads WHERE unit_key = 'shf|\"{}\"')",
                w.col(&busy, "id").as_str().unwrap()
            ))
        };
        for w in [&p2.a, &p2.b] {
            assert_eq!(
                state(w),
                [above, above, busy_until].map(|u| json!(u)),
                "{case}"
            );
        }
        assert_eq!(version(&p2.a), version(&p2.b), "{case}");
        if busy_until.is_none() {
            assert_eq!(brief(&p2.a, &s)["own"], json!([busy]), "{case}");
        }
    }
}

/// 没开同步：不能交；退出同步以后，留在行里的归属不起作用。
#[test]
fn without_sync_the_owner_means_nothing() {
    let w = world("as-off");
    let s = begin(&w, "claude");
    let k = w.task("单机");
    for name in ["here", "", "办公室"] {
        let e = assign_refused(&w, &s, ErrorCode::INVALID_ARGUMENT, to(&k, name));
        assert_eq!(e.reason, Some("SYNC_OFF"));
        assert!(e.message.contains("设置 → 多台电脑"), "{}", e.message);
    }

    let p2 = pair("as-left");
    let sa = begin(&p2.a, "claude");
    let k = p2.a.task("交了以后退出");
    assign(&p2.a, &sa, to(&k, OFFICE));
    let half = p2.a.task("做到一半交了");
    patch(&p2.a, &sa, p(&half, Operation::Start));
    assign(&p2.a, &sa, to(&half, OFFICE));
    p2.a.exec("UPDATE sync_space SET state = 'PAUSED'");
    let on_a = brief(&p2.a, &sa);
    assert_eq!(on_a["next"], json!([half, k]), "{on_a}");
    assert_eq!(on_a["currentTask"]["key"], half.as_str(), "{on_a}");
    assert_eq!(ready_list(&p2.a), [k.as_str()]);
    let view = p2.a.svc.ui_work_item(&user(), "ATM", &k).unwrap();
    assert!(view.get("assignedTo").is_none(), "{view}");
    assert!(view.get("computers").is_none(), "{view}");
    patch(&p2.a, &sa, p(&k, Operation::Start));
}

/// 正常收工再到另一台接着做：不用交，也不多一次调用；收工、交任务都马上叫同步。
#[test]
fn a_plain_end_hands_the_task_over_too() {
    let p2 = pair("as-end");
    let (sa, k) = p2.started_on_a("下班了");
    let woken = Arc::new(AtomicUsize::new(0));
    p2.a.svc.on_sync_soon(Some(Arc::new({
        let woken = woken.clone();
        move || {
            woken.fetch_add(1, Ordering::SeqCst);
        }
    })));
    end(&p2.a, &sa);
    assert_eq!(woken.load(Ordering::SeqCst), 1);
    let s2 = begin(&p2.a, "claude");
    let other = p2.a.task("再交一个");
    assign(&p2.a, &s2, to(&other, OFFICE));
    assert_eq!(woken.load(Ordering::SeqCst), 2);
    p2.sync();
    let sb = begin(&p2.b, "claude");
    let on_b = brief(&p2.b, &sb);
    assert!(on_b["next"].to_string().contains(&k), "{on_b}");
    patch(&p2.b, &sb, p(&k, Operation::Start));
    assert_eq!(p2.b.col(&k, "claimed_by_session_id"), sb.as_str());
}

/// 收工时说的「做到哪、下一步」跟着任务走：交接只认同一个目录，另一台的目录不可能一样。
/// 来回几趟，每台看到的都是最近那次收工的话，不是自己上一次的。
#[test]
fn what_was_said_at_the_end_reaches_the_other_computer() {
    const PC: &str = "R:\\atm";
    const MAC: &str = "/Users/me/atm";
    let p2 = pair("as-end-words");
    let sa = begin_at(&p2.a, PC);
    let k = p2.a.task("两头做");
    patch(&p2.a, &sa, p(&k, Operation::Start));
    say(&p2.a, &sa, &k, "表结构定了");
    end_saying(&p2.a, &sa, "接口写完了", &["跑完 e2e 再发版", "写更新说明"]);
    p2.sync();

    let sb = begin_at(&p2.b, MAC);
    let on_b = brief(&p2.b, &sb);
    let words = "接口写完了\n下一步：跑完 e2e 再发版";
    assert_eq!(on_b["next"][0], k.as_str(), "{on_b}");
    assert_eq!(on_b["recentProgress"], words, "{on_b}");
    // 开工之后（压缩过上下文也一样）还在。
    patch(&p2.b, &sb, p(&k, Operation::Start));
    assert_eq!(brief(&p2.b, &sb)["recentProgress"], words);
    say(&p2.b, &sb, &k, "e2e 过了");
    end_saying(&p2.b, &sb, "e2e 全绿", &["发版"]);
    p2.sync();

    // 回到第一台：自己上次写的下一步已经在那边做完了，不能再当成现在的下一步。
    let s3 = begin_at(&p2.a, PC);
    let on_a = brief(&p2.a, &s3);
    assert_eq!(on_a["handoff"], Value::Null, "{on_a}");
    assert_eq!(on_a["next"][0], k.as_str(), "{on_a}");
    assert_eq!(on_a["recentProgress"], "e2e 全绿\n下一步：发版", "{on_a}");
}

/// 直接收工、代码还有一半没提交：那台看得到这一半留在哪，开工前后都在，不会在旧代码上接着写。
#[test]
fn the_other_computer_hears_that_the_code_stayed_behind() {
    let p2 = pair("as-code-left");
    let (sa, k) = p2.started_on_a("写到一半");
    let ending = EndRequest {
        outcome: Outcome::Paused,
        summary: "接口写到一半".into(),
        next: vec!["写 delete".into()],
        release_claims: true,
        retirement_reason: None,
        git: None,
        code: git(1, true),
    };
    p2.a.svc
        .end_session(&agent(), &p2.a.target(Some(&sa)), ending)
        .unwrap();
    p2.sync();
    let sb = begin(&p2.b, "claude");
    let said = "接口写到一半\n下一步：写 delete\n代码：分支 feat/x @ 01234567，1 处改动没提交，有提交没推送，只在 mac-mini 上";
    assert_eq!(brief(&p2.b, &sb)["recentProgress"], said);
    patch(&p2.b, &sb, p(&k, Operation::Start));
    assert_eq!(brief(&p2.b, &sb)["recentProgress"], said);

    // 收工以后照回执说的补交，没另写说明：那一行换成新的，不会既说只在这台、又说带过去了。
    let other = p2.a.task("补交的");
    let sa = begin(&p2.a, "claude");
    patch(&p2.a, &sa, p(&other, Operation::Start));
    let ending = EndRequest {
        outcome: Outcome::Paused,
        summary: "接口写到一半".into(),
        next: vec!["写 delete".into()],
        release_claims: true,
        retirement_reason: None,
        git: None,
        code: git(1, true),
    };
    p2.a.svc
        .end_session(&agent(), &p2.a.target(Some(&sa)), ending)
        .unwrap();
    let sa = begin(&p2.a, "claude");
    let mut handing = to(&other, OFFICE);
    handing.git = git(1, true);
    assign(&p2.a, &sa, handing);
    let note = told(&p2.a, &other)[0].clone();
    assert_eq!(note.matches("代码：").count(), 1, "{note}");
    assert!(!note.contains("只在"), "{note}");
}

/// 同一台上还是原来的交接：收工的话不再当成进度重复一遍，它前面那条进度照样看得到。
#[test]
fn the_same_computer_gets_its_handoff_as_before() {
    let p2 = pair("as-end-same");
    let sa = begin_at(&p2.a, "R:\\atm");
    let k = p2.a.task("同一台接着做");
    patch(&p2.a, &sa, p(&k, Operation::Start));
    say(&p2.a, &sa, &k, "表结构定了");
    end_saying(&p2.a, &sa, "接口写完了", &["跑完 e2e 再发版"]);
    let s2 = begin_at(&p2.a, "R:\\atm");
    let on_a = brief(&p2.a, &s2);
    assert_eq!(on_a["handoff"]["summary"], "接口写完了", "{on_a}");
    assert_eq!(on_a["next"][0], "跑完 e2e 再发版");
    assert_eq!(on_a["recentProgress"], "表结构定了");
}

/// 一次交了几个，在等的最后交：排在前面的仍是能直接开工的，在等的看得出在等，不会被顺手开工、把要用户答的问题抹掉。
#[test]
fn what_can_be_started_comes_before_what_is_waiting() {
    let p2 = pair("as-order");
    let sa = begin(&p2.a, "claude");
    let half = p2.a.task("做到一半");
    let w = p2.a.task("等用户");
    let b = p2.a.task("受阻");
    patch(&p2.a, &sa, p(&half, Operation::Start));
    patch(&p2.a, &sa, block(&b, "缺权限"));
    patch(&p2.a, &sa, wait(&w, Operation::WaitUser, "选蓝还是绿"));
    for k in [&half, &b, &w] {
        assign(&p2.a, &sa, to(k, OFFICE));
    }
    p2.sync();
    let on_b = brief(&p2.b, &begin(&p2.b, "claude"));
    let shown: Vec<_> = on_b["assigned"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["key"].clone(), a["status"].clone()))
        .collect();
    let want = [
        (json!(half), Value::Null),
        (json!(w), json!("WAITING_USER")),
    ];
    assert_eq!(shown, want, "{on_b}");
    assert_eq!(on_b["assigned"][1]["title"], "等用户", "{on_b}");
}

/// 那台断了电、直接关了机，没收工也没交：领取过期以后，这台看得到做到一半的那个，还看得出是哪台的。没过期时不提。
#[test]
fn work_left_on_a_computer_that_went_dark_can_be_found() {
    let p2 = pair("as-dark");
    let (_, k) = p2.started_on_a("断电时在做的");
    let sb = begin(&p2.b, "claude");
    assert_eq!(
        listed(&brief(&p2.b, &sb), &k),
        [""; 0],
        "still held over there"
    );
    lease_ran_out(&p2.b, &k);
    let on_b = brief(&p2.b, &sb);
    let found = &on_b["stale"][0];
    assert_eq!(
        (&found["key"], &found["on"]),
        (&json!(k), &json!("mac-mini")),
        "{on_b}"
    );
    assert!(on_b["next"].as_array().unwrap().is_empty(), "{on_b}");
    // 自己这台上断了的，不带名字。
    p2.b.exec(&format!(
        "UPDATE work_items SET claimed_by_session_id = NULL WHERE local_no = {}",
        k.rsplit('-').next().unwrap()
    ));
    assert!(brief(&p2.b, &sb)["stale"][0].get("on").is_none());
}

/// 交给那台、那台做了一半收了工，第二天回到这台：看得到它在那台、没人在做，拿回来就能接着做。那台还没动手时不提，
/// 也不占 `next` 的位置。
#[test]
fn work_put_down_on_the_other_computer_can_be_found_here() {
    let p2 = pair("as-put-down");
    let (sa, k) = p2.started_on_a("跨两天的活");
    assign(&p2.a, &sa, to(&k, OFFICE));
    p2.sync();
    let sb = begin(&p2.b, "claude");
    p2.sync();
    assert_eq!(
        listed(&brief(&p2.a, &sa), &k),
        [""; 0],
        "not begun there yet"
    );

    patch(&p2.b, &sb, p(&k, Operation::Start));
    p2.sync();
    assert_eq!(listed(&brief(&p2.a, &sa), &k), [""; 0], "being worked on");
    end_saying(&p2.b, &sb, "做了一半", &["补测试"]);
    p2.sync();
    let mine = p2.a.task("自己的活");
    let on_a = brief(&p2.a, &sa);
    assert_eq!(listed(&on_a, &k), ["stale"], "{on_a}");
    assert_eq!(on_a["stale"][0]["on"], OFFICE, "{on_a}");
    assert_eq!(on_a["next"], json!([mine]), "{on_a}");

    assign(&p2.a, &sa, to(&k, "here"));
    patch(&p2.a, &sa, p(&k, Operation::Start));
    let on_a = brief(&p2.a, &sa);
    assert_eq!(on_a["handoff"]["nextAction"], "补测试", "{on_a}");
}

/// 最近一条进度就是最近一条：没开同步时收工的话不另记，与它说得一样的那条也是真的进度。开着同步、只问进度那一节时，
/// 收工的话不在别处，也不能跳过去。
#[test]
fn the_latest_progress_is_not_skipped_for_an_older_one() {
    let w = world("as-end-alone");
    let s = begin_at(&w, "R:\\atm");
    let k = w.task("一台上做");
    patch(&w, &s, p(&k, Operation::Start));
    say(&w, &s, &k, "测试失败");
    say(&w, &s, &k, "测试已通过");
    end_saying(&w, &s, "测试已通过", &[]);
    let s = begin_at(&w, "R:\\atm");
    assert_eq!(brief(&w, &s)["recentProgress"], "测试已通过");

    let p2 = pair("as-end-only-progress");
    let s = begin_at(&p2.a, "R:\\atm");
    let k = p2.a.task("两台做");
    patch(&p2.a, &s, p(&k, Operation::Start));
    say(&p2.a, &s, &k, "测试失败");
    end_saying(&p2.a, &s, "测试已通过", &[]);
    let r = atm_service::read::BriefRequest {
        session: Some(begin_at(&p2.a, "R:\\atm")),
        include: vec!["progress".into()],
        ..Default::default()
    };
    let b = p2.a.svc.brief(&agent(), "ATM", &r).unwrap();
    assert_eq!(b["recentProgress"], "测试已通过", "{b}");
}

/// 收工的话只写给开过工、没被用户搁着的；没开同步就不写。太长时留住下一步。
#[test]
fn the_closing_words_only_go_where_they_help() {
    let p2 = pair("as-end-where");
    let sa = begin_at(&p2.a, "R:\\atm");
    let (claimed, shelved, long) = (
        p2.a.task("只领了"),
        p2.a.task("用户搁着"),
        p2.a.task("说得很长"),
    );
    patch(&p2.a, &sa, p(&claimed, Operation::Claim));
    patch(&p2.a, &sa, p(&shelved, Operation::Start));
    patch(&p2.a, &sa, p(&long, Operation::Start));
    p2.a.exec(&format!(
        "INSERT INTO work_item_shelf (project_id, work_item_id, state, source, at)
         SELECT 'PA', id, 'SHELVED', 'USER', '{T0}' FROM work_items WHERE title = '用户搁着'"
    ));
    end_saying(&p2.a, &sa, &"总结".repeat(250), &["最后一步"]);
    assert_eq!(told(&p2.a, &claimed), [""; 0]);
    assert_eq!(told(&p2.a, &shelved), [""; 0]);
    assert_eq!(p2.a.count("SELECT count(*) FROM work_item_shelf"), 1);
    let words = told(&p2.a, &long).remove(0);
    assert!(words.starts_with("总结总结"), "{words}");
    assert!(words.ends_with("下一步：最后一步"), "{words}");
    assert!(words.chars().count() <= 500, "{}", words.chars().count());

    let off = world("as-end-off");
    let s = begin_at(&off, "R:\\atm");
    let k = off.task("单机");
    patch(&off, &s, p(&k, Operation::Start));
    end_saying(&off, &s, "先到这", &["接着写"]);
    assert_eq!(told(&off, &k), [""; 0]);
}

/// 对方的会话没关闭时在这台上是占位的 ONLINE，不算在线；对账也不把交走的列成要接的。
#[test]
fn remote_sessions_do_not_count_as_online() {
    let p2 = pair("as-online");
    let (sa, k) = p2.started_on_a("看板");
    let overview = p2.b.svc.ui_overview(&user()).unwrap();
    let atm = overview["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["code"] == "ATM")
        .unwrap()
        .clone();
    let local = p2.b.count(
        "SELECT count(*) FROM agent_sessions WHERE project_id = 'PA' AND connection_state = 'ONLINE' AND origin_site IS NULL",
    );
    assert_eq!(atm["active_agent_count"], local, "{atm}");
    let shown = |w: &World| {
        let page = w.svc.ui_sessions(&user(), "ATM", None, None, None).unwrap();
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == sa.as_str())
            .unwrap()["connectionState"]
            .clone()
    };
    assert_eq!(
        (shown(&p2.a), shown(&p2.b)),
        (json!("ONLINE"), json!("REMOTE"))
    );
    // 过期以后算停下了，不说它在线。
    lease_ran_out(&p2.b, &k);
    let r =
        p2.b.svc
            .reconcile(&agent(), "ATM", &ReconcileRequest::default())
            .unwrap();
    assert_eq!(r["items"][0]["classification"], "STALLED", "{r}");

    assign(&p2.a, &sa, to(&k, OFFICE));
    let list = |include_active: bool| {
        p2.a.svc
            .reconcile(
                &agent(),
                "ATM",
                &ReconcileRequest {
                    include_active,
                    ..ReconcileRequest::default()
                },
            )
            .unwrap()["items"]
            .to_string()
    };
    assert!(!list(false).contains(&k), "{}", list(false));
    assert!(list(true).contains("已交给另一台电脑"), "{}", list(true));
}

/// 界面与 Agent 看到的归属。
#[test]
fn views_say_which_computer() {
    let p2 = pair("as-views");
    let sa = begin(&p2.a, "claude");
    let k = p2.a.task("看归属");
    let view = p2.a.svc.ui_work_item(&user(), "ATM", &k).unwrap();
    assert!(view.get("assignedTo").is_none(), "{view}");
    assert_eq!(
        view["computers"],
        json!([
            { "site": 0, "name": "mac-mini", "here": true },
            { "site": 1, "name": OFFICE, "here": false },
        ])
    );
    let r = assign(&p2.a, &sa, to(&k, OFFICE));
    let there = json!({ "site": 1, "name": OFFICE, "here": false });
    assert_eq!(r.result["items"][0]["assignedTo"], there);
    assert_eq!(
        p2.a.svc.ui_work_item(&user(), "ATM", &k).unwrap()["assignedTo"],
        there
    );
    // 任务页的列表也带，不影响哪些任务在列。
    let page =
        p2.a.svc
            .ui_work_items(&user(), "ATM", &WorkItemFilter::default())
            .unwrap();
    assert_eq!(page["items"][0]["assignedTo"], there, "{page}");
    let list = |w: &World| {
        w.svc
            .task_list(&agent(), "ATM", &TaskListRequest::default())
            .unwrap()["items"][0]["assigned_to"]
            .clone()
    };
    assert_eq!(list(&p2.a), OFFICE);
    p2.sync();
    assert_eq!(list(&p2.b), "here");
}

// ---------- 同步来的项目认目录 ----------

/// 在 `dir`（仓库 `repo`）里开工；`code` 是显式的 `project`。
fn begin_in(dir: &str, repo: Option<&str>, code: Option<&str>) -> BeginRequest {
    BeginRequest {
        selector: ProjectSelector {
            code: code.map(str::to_owned),
            path_key: Some(atm_store::paths::path_key(dir)),
            canonical_path: Some(dir.into()),
            git_common_dir: repo.map(str::to_owned),
            ..ProjectSelector::default()
        },
        cwd: Some(dir.into()),
        allow_project_create: true,
        ..BeginRequest::new("claude")
    }
}

/// B 上：ATM 与 EMP 都是 A 同步来的，还没有目录。
fn second_computer(name: &str) -> World {
    let w = world(name);
    join(&w, 1);
    w.exec("UPDATE projects SET name = 'AyanamiTaskManager' WHERE id = 'PA'");
    w
}

/// 只带 `project`，没说是首次使用。
fn just_looking(dir: &str, repo: Option<&str>, code: &str) -> BeginRequest {
    BeginRequest {
        allow_project_create: false,
        ..begin_in(dir, repo, Some(code))
    }
}

fn code_of(w: &World, req: BeginRequest) -> String {
    let r = w.svc.begin(&agent(), req).unwrap();
    r.result["project"]["code"].as_str().unwrap().to_owned()
}

#[test]
fn a_synced_project_claims_its_directory_instead_of_a_duplicate() {
    let w = second_computer("as-bind");
    let place = w.dir.join("ayanami-task-manager");
    std::fs::create_dir_all(place.join(".git")).unwrap();
    let (dir, repo) = (
        &*place.display().to_string(),
        &*place.join(".git").display().to_string(),
    );
    // 名字对得上（只比字母数字）：不建重复项目，给出带 project 的下一步。
    let e = w.refused(ErrorCode::PROJECT_REQUIRED, || {
        w.svc.begin(&agent(), begin_in(dir, Some(repo), None))
    });
    assert_eq!(e.reason, Some("SYNCED_PROJECT_UNBOUND"));
    assert_eq!(e.details["next"]["project"], "ATM", "{e:?}");
    assert_eq!(e.details["next"]["cwd"], dir);

    let r = w
        .svc
        .begin(&agent(), just_looking(dir, Some(repo), "ATM"))
        .unwrap();
    assert_eq!(r.result["sourcePath"], dir);
    assert_eq!(r.result["marker"]["directory"], dir);
    assert_eq!(r.result["marker"]["content"]["project_code"], "ATM");
    assert_eq!(
        w.scalar(
            "SELECT canonical_path || '|' || git_common_dir || '|' || is_primary FROM project_paths"
        ),
        format!("{dir}|{repo}|1")
    );
    // 以后不带 project 也认得，同一个仓库的别的工作区也是；目录只登记一次。
    assert_eq!(code_of(&w, begin_in(dir, Some(repo), None)), "ATM");
    assert_eq!(
        code_of(&w, begin_in("/Users/me/wt/xd", Some(repo), None)),
        "ATM"
    );
    let again = w
        .svc
        .begin(
            &agent(),
            begin_in("/Users/me/other", Some("/Users/me/other/.git"), Some("ATM")),
        )
        .unwrap();
    assert!(
        again.result.get("marker").is_none_or(Value::is_null),
        "{:?}",
        again.result
    );
    assert_eq!(w.count("SELECT count(*) FROM project_paths"), 1);
    assert_eq!(w.count("SELECT count(*) FROM projects"), 2);
}

/// 工作区的目录名对不上时看仓库的名字；一个都对不上就全列出来，由 Agent 挑。
#[test]
fn the_candidate_comes_from_the_repository_or_is_listed() {
    let w = second_computer("as-bind-pick");
    let e = w.refused(ErrorCode::PROJECT_REQUIRED, || {
        w.svc.begin(
            &agent(),
            begin_in("/tmp/wt/fix-1", Some("/src/AyanamiTaskManager/.git"), None),
        )
    });
    assert_eq!(e.details["next"]["project"], "ATM", "{e:?}");

    let elsewhere = || begin_in("/src/website", Some("/src/website/.git"), None);
    let e = w.refused(ErrorCode::PROJECT_REQUIRED, || {
        w.svc.begin(&agent(), elsewhere())
    });
    assert!(e.details.get("next").is_none(), "{e:?}");
    assert_eq!(e.details["synced_projects"], json!(["ATM", "EMP"]));
    assert!(
        e.message.contains("ATM「AyanamiTaskManager」")
            && e.message.contains("project 与 allow_project_create:true"),
        "{}",
        e.message
    );

    // 两个同名的：也由 Agent 挑，不替它选。
    w.exec("UPDATE projects SET name = 'AyanamiTaskManager' WHERE id = 'PE'");
    let e = w.refused(ErrorCode::PROJECT_REQUIRED, || {
        w.svc
            .begin(&agent(), begin_in("/src/AyanamiTaskManager", None, None))
    });
    assert!(e.details.get("next").is_none(), "{e:?}");

    // 真是新项目：说明了就照建。
    let new = BeginRequest {
        mode: Some("project".into()),
        ..elsewhere()
    };
    let code = code_of(&w, new);
    assert!(code != "ATM" && code != "EMP", "{code}");
    assert_eq!(w.count("SELECT count(*) FROM projects"), 3);
}

/// 在别的仓库里带着 `project` 看一眼它的任务：不占成它的目录。不然真正的仓库再来时不再提示认领，
/// 就会另建一个重复项目，那个别的仓库以后也都进错项目。
#[test]
fn looking_from_another_repository_does_not_take_it() {
    let w = second_computer("as-bind-look");
    let site = ("/src/website", "/src/website/.git");
    let real = ("/src/AyanamiTaskManager", "/src/AyanamiTaskManager/.git");
    let r = w
        .svc
        .begin(&agent(), just_looking(site.0, Some(site.1), "ATM"))
        .unwrap();
    assert_eq!(r.result["project"]["code"], "ATM");
    assert!(
        r.result.get("marker").is_none_or(Value::is_null),
        "{:?}",
        r.result
    );
    assert_eq!(w.count("SELECT count(*) FROM project_paths"), 0);

    let e = w.refused(ErrorCode::PROJECT_REQUIRED, || {
        w.svc.begin(&agent(), begin_in(real.0, Some(real.1), None))
    });
    assert_eq!(e.details["next"]["project"], "ATM", "{e:?}");
    // 仓库换了名字：说明是首次使用就登记。
    assert_eq!(
        code_of(
            &w,
            begin_in("/src/atm-fork", Some("/src/atm-fork/.git"), Some("ATM"))
        ),
        "ATM"
    );
    assert_eq!(
        w.scalar("SELECT canonical_path FROM project_paths"),
        "/src/atm-fork"
    );
}

/// 登记的仓库还在，就不换；搬走了，或者登记时还只是个空目录，说明了是首次使用就登记现在这个。别的项目的仓库不动。
#[test]
fn a_repository_that_moved_is_registered_again() {
    let w = second_computer("as-bind-moved");
    let place = |name: &str| {
        let dir = w.dir.join(name);
        let common = dir.join(".git");
        std::fs::create_dir_all(&common).unwrap();
        (dir.display().to_string(), common.display().to_string())
    };
    let known = || {
        w.scalar(
            "SELECT group_concat(canonical_path || is_primary, ',') FROM
               (SELECT * FROM project_paths WHERE project_id = 'PA' ORDER BY rowid)",
        )
    };
    // 先登记的是空目录，后来在里面 git init：别处来登记换不掉它；再在那里开工，同一条记上仓库。
    let (atm, repo) = place("AyanamiTaskManager");
    let (work, moved) = place("work");
    code_of(&w, begin_in(&atm, None, Some("ATM")));
    code_of(&w, begin_in(&work, Some(&moved), Some("ATM")));
    assert_eq!(known(), format!("{atm}1"));
    code_of(&w, begin_in(&atm, Some(&repo), Some("ATM")));
    assert_eq!(known(), format!("{atm}1"));
    assert_eq!(w.scalar("SELECT git_common_dir FROM project_paths"), repo);

    code_of(&w, begin_in(&work, Some(&moved), Some("ATM")));
    assert_eq!(known(), format!("{atm}1"), "the registered one is there");
    std::fs::remove_dir_all(&atm).unwrap();
    code_of(&w, just_looking(&work, Some(&moved), "ATM"));
    assert_eq!(known(), format!("{atm}1"), "only looking");
    let (other, theirs) = place("other");
    code_of(&w, begin_in(&other, Some(&theirs), Some("EMP")));
    code_of(&w, begin_in(&other, Some(&theirs), Some("ATM")));
    assert_eq!(known(), format!("{atm}1"), "that one belongs to EMP");
    code_of(&w, begin_in(&work, Some(&moved), Some("ATM")));
    assert_eq!(known(), format!("{atm}0,{work}1"));
    assert_eq!(code_of(&w, begin_in(&work, Some(&moved), None)), "ATM");
}

/// 这台自己建的、没填目录的项目，任务从那台交回来：照取代码的说明，带着原来的会话换到仓库里，就登记下来。
/// 登记的工作区移除了、主检出还在：同一个仓库换个目录登记。
#[test]
fn the_directory_is_registered_when_the_session_moves_there() {
    let w = second_computer("as-bind-own");
    w.exec("UPDATE projects SET home_site = 1");
    let place = |name: &str| {
        let dir = w.dir.join(name);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        dir.display().to_string()
    };
    let (main, linked) = (place("main"), place("linked"));
    let common = w.dir.join("main/.git").display().to_string();
    let above = begin_in(&w.dir.display().to_string(), None, Some("ATM"));
    let r = w.svc.begin(&agent(), above).unwrap().result;
    let session = r["session"]["id"].as_str().unwrap().to_owned();
    let moved = |dir: &str| BeginRequest {
        session: Some(session.clone()),
        ..begin_in(dir, Some(&common), Some("ATM"))
    };
    code_of(&w, begin_in(&linked, Some(&common), Some("ATM")));
    assert_eq!(w.count("SELECT count(*) FROM project_paths"), 0);
    let r = w.svc.begin(&agent(), moved(&linked)).unwrap().result;
    assert_eq!(r["session"]["id"], json!(session));
    assert_eq!(r["marker"]["directory"], json!(linked));
    // 同一个仓库的别处不另登记，直到登记的那个没了。
    let known = "SELECT group_concat(canonical_path, ',') FROM (SELECT * FROM project_paths ORDER BY rowid)";
    w.svc.begin(&agent(), moved(&main)).unwrap();
    assert_eq!(w.scalar(known), linked);
    std::fs::remove_dir_all(&linked).unwrap();
    w.svc.begin(&agent(), moved(&main)).unwrap();
    assert_eq!(w.scalar(known), format!("{linked},{main}"));
}

/// 在主目录之类的地方随手带个 project，不把它占成项目目录。
#[test]
fn a_directory_that_is_no_repository_is_not_taken() {
    let w = second_computer("as-bind-home");
    assert_eq!(code_of(&w, begin_in("/Users/me", None, Some("ATM"))), "ATM");
    assert_eq!(w.count("SELECT count(*) FROM project_paths"), 0);
    // 同名的目录不是仓库也行。
    assert_eq!(
        code_of(
            &w,
            begin_in("/Users/me/AyanamiTaskManager", None, Some("ATM"))
        ),
        "ATM"
    );
    assert_eq!(w.count("SELECT count(*) FROM project_paths"), 1);
}

/// 第一台电脑、没开同步的，行为不变：没有目录的本机项目不拦新建，也不登记目录。
#[test]
fn the_first_computer_creates_as_before() {
    let a = world("as-bind-first");
    join(&a, 0);
    let off = world("as-bind-off");
    off.exec("UPDATE projects SET home_site = 0");
    for w in [&a, &off] {
        assert_eq!(
            code_of(
                w,
                begin_in("/src/repo", Some("/src/repo/.git"), Some("ATM"))
            ),
            "ATM"
        );
        assert_eq!(w.count("SELECT count(*) FROM project_paths"), 0);
        code_of(w, begin_in("/src/atm", Some("/src/atm/.git"), None));
        assert_eq!(w.count("SELECT count(*) FROM projects"), 3);
    }
}

/// 一步操作：哪台（一台电脑上就是哪个会话）、动 `keys` 里哪个任务、做什么。
fn act(
    w: &World,
    session: &mut String,
    agent_id: &str,
    keys: &mut Vec<String>,
    (step, which, what): (usize, usize, u64),
) -> Result<&'static str, atm_domain::error::DomainError> {
    let key = &keys[which].clone();
    let by = |item: PatchItem| w.patch_as(&agent(), Some(session.as_str()), vec![item]);
    let said = |operation: Operation| PatchItem {
        note: Some(format!("说明 {step}")),
        ..p(key, operation)
    };
    let shelve = |who: Option<&str>, shelve: bool, note: bool| {
        let req = ShelveRequest {
            task_key: key.into(),
            shelve,
            until: shelve.then(|| format!("2099-01-{:02}", step + 1)),
            note: note.then(|| format!("说明 {step}")),
        };
        let principal = if who.is_some() { agent() } else { user() };
        w.svc.shelve_work_item(&principal, &w.target(who), req)
    };
    Ok(match what {
        0..=2 => {
            w.svc.add_progress(
                &agent(),
                &w.target(Some(session)),
                ProgressRequest::task(key, format!("进度 {step}")),
            )?;
            "progress"
        }
        3 | 4 => {
            shelve(None, true, false)?;
            "user shelves"
        }
        5 | 6 => {
            shelve(Some(session), true, true)?;
            "agent shelves with a note"
        }
        7 => {
            shelve(None, false, what == 7)?;
            "user unshelves with a note"
        }
        8 | 9 => {
            by(p(key, Operation::Start))?;
            "start"
        }
        10 => {
            by(said(Operation::Release))?;
            "release with a note"
        }
        11 => {
            let mut item = said(Operation::Block);
            item.blocked_reason = Some("卡住了".into());
            by(item)?;
            "block with a note"
        }
        12 => {
            by(wait(key, Operation::WaitUser, "等回复"))?;
            "wait_user"
        }
        13 => {
            w.svc.reply_work_item(
                &user(),
                &w.target(None),
                ReplyRequest {
                    task_key: key.into(),
                    text: format!("回复 {step}"),
                    question: None,
                },
            )?;
            "user replies"
        }
        14 => {
            by(said(Operation::Complete))?;
            "complete with a note"
        }
        15 => {
            let id = w.col(key, "id").to_string().replace('"', "'");
            let items = w.count(&format!(
                "SELECT count(*) FROM checklist_items WHERE work_item_id = {id}"
            ));
            let ticks = (1..=usize::try_from(items).unwrap()).map(|n| CompleteChecklist {
                item: ChecklistRef::Index(n),
                status: ChecklistStatus::Done,
                evidence: None,
            });
            by(PatchItem {
                checklist: Some(ticks.collect()),
                ..p(key, Operation::Complete)
            })?;
            "complete, ticking its checklist"
        }
        16 => {
            by(p(key, Operation::Reopen).version(w.version(key)))?;
            "reopen"
        }
        17 => {
            let mut item = said(Operation::Edit).version(w.version(key));
            item.edit.title = Some(format!("改名 {step}"));
            by(item)?;
            "edit with a note"
        }
        18 => {
            by(p(key, Operation::Cancel).version(w.version(key)))?;
            "cancel"
        }
        19 => {
            let item = CreateItem {
                parent_key: Some(key.clone()),
                ..item(&format!("新任务 {step}"))
            };
            let made = w.create_as(&agent(), Some(session), vec![item])?;
            keys.push(made.result["items"][0]["key"].as_str().unwrap().into());
            "create a child"
        }
        20 => {
            let mut item = p(key, Operation::Edit).version(w.version(key));
            item.edit.parent_key = Some((which != 3).then(|| keys[3].clone()));
            by(item)?;
            "move under another"
        }
        21 => {
            by(p(key, Operation::Claim))?;
            "claim"
        }
        22 => {
            by(said(Operation::Verify))?;
            "verify with a note"
        }
        23 => {
            by(wait(key, Operation::WaitAgent, "等另一个任务"))?;
            "wait_agent"
        }
        24 => {
            by(p(key, Operation::Ready))?;
            "ready"
        }
        25 => {
            let mut said = ProgressRequest::task(key, format!("进度 {step}"));
            said.percent = Some(f64::from(u32::try_from(step).unwrap()) * 5.0);
            said.evidence = vec![Evidence::Item {
                kind: EvidenceKind::TestResult,
                value: "测试过了".into(),
                note: None,
            }];
            w.svc
                .add_progress(&agent(), &w.target(Some(session)), said)?;
            "progress with a number"
        }
        26 | 27 => {
            let id = w.scalar(&format!(
                "SELECT coalesce(max(id), '') FROM checklist_items WHERE work_item_id = '{}'",
                w.col(key, "id").as_str().unwrap()
            ));
            let done = w.scalar(
                &format!(
                    "SELECT count(*) FROM checklist_items WHERE id = {id} AND status = 'DONE'"
                )
                .replace('"', "'"),
            );
            let status = if done == 1 {
                ChecklistStatus::Todo
            } else {
                ChecklistStatus::Done
            };
            let req = ChecklistBatch {
                task_key: key.clone(),
                expected_version: Some(w.version(key)),
                items: vec![ChecklistChange {
                    checklist_id: id.as_str().unwrap().into(),
                    status,
                    evidence: None,
                }],
                note: None,
            };
            w.svc
                .update_checklist_batch(&agent(), &w.target(Some(session)), req)?;
            "ticks the checklist"
        }
        _ => {
            let keeps = step % 2 == 1;
            leave(w, session, Outcome::Paused, !keeps);
            *session = begin(w, agent_id);
            if keeps {
                "ends keeping its claims, begins again"
            } else {
                "ends, begins again"
            }
        }
    })
}

/// 同一串操作，在两台连着的电脑上轮流做、和在一台电脑上做，搁置着的任务都一样：一半的局每步都同步，另一半时断时连，
/// 每次连上之后比。规则在触发器、服务层和同步的应用器三处，靠这一条对齐，不靠一种情况一条用例。
#[test]
fn shelving_on_two_computers_behaves_like_on_one() {
    let runs = std::env::var("ATM_SHELF_RUNS").map_or(6, |n| n.parse().unwrap());
    let mut dice = std::env::var("ATM_SHELF_SEED").map_or(0x2026_1231, |n| n.parse().unwrap());
    let mut roll = |n: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % n
    };
    let shelf = |w: &World| {
        w.scalar(
            "SELECT json_group_array(json_array(w.title, s.source, s.until)) FROM work_item_shelf s
               JOIN work_items w ON w.project_id = s.project_id AND w.id = s.work_item_id WHERE s.state = 'SHELVED'",
        )
    };
    let status = |w: &World| {
        w.scalar("SELECT json_group_array(title || status) FROM (SELECT title, status FROM work_items ORDER BY title)")
    };
    let ended = |w: &World| {
        w.scalar(
            "SELECT json_group_array(local_no) FROM (SELECT local_no FROM work_items
               WHERE status IN ('DONE', 'CANCELLED') ORDER BY local_no)",
        )
    };
    let sorted = |v: Value| {
        let mut rows: Vec<String> = serde_json::from_str::<Vec<Value>>(v.as_str().unwrap())
            .unwrap()
            .iter()
            .map(Value::to_string)
            .collect();
        rows.sort();
        rows
    };
    let (mut done, mut refused) = (0, 0);
    for run in 0..runs {
        let two = pair("shelf-two");
        let one = world("shelf-one");
        let grow = |w: &World| -> Vec<String> {
            let mut keys: Vec<String> = Vec::new();
            for (i, parent) in [None, Some(0), Some(0), Some(1)].into_iter().enumerate() {
                let item = CreateItem {
                    parent_key: parent.map(|i: usize| keys[i].clone()),
                    checklist: vec![
                        NewChecklist {
                            title: "一项".into(),
                            evidence_required: false,
                            weight: None,
                        };
                        usize::from(i >= 2)
                    ],
                    ..item(&format!("任务 {i}"))
                };
                let r = w.create_as(&agent(), Some("S1"), vec![item]).unwrap();
                keys.push(r.result["items"][0]["key"].as_str().unwrap().to_owned());
            }
            keys
        };
        let (mut keys, mut own) = (grow(&two.a), grow(&one));
        two.sync();
        let who = ["claude", "codex"];
        let mut here = [begin(&two.a, who[0]), begin(&two.b, who[1])];
        let mut alone = [begin(&one, who[0]), begin(&one, who[1])];
        two.sync();
        let mut story = Vec::new();
        // 手里有活的时候，另一台断着线搁置过东西，这台还不知道。
        let mut blind = [false; 2];
        for step in 0..18 {
            std::thread::sleep(std::time::Duration::from_millis(3));
            let me = usize::from(roll(2) == 1);
            let which = usize::try_from(roll(own.len() as u64)).unwrap();
            let what = roll(30);
            // 只在建项目的那台建任务，两边的 key 才一样。
            let me = if what == 19 { 0 } else { me };
            let holds = |session: &str| {
                one.count(&format!(
                    "SELECT count(*) FROM work_items WHERE claimed_by_session_id = '{session}'"
                )) > 0
            };
            // 回复按提问的会话在不在线放回去；另一台的会话在不在线这台看不见，它领着东西时不比。
            if what == 13 && holds(&alone[1 - me]) {
                continue;
            }
            let w = if me == 0 { &two.a } else { &two.b };
            let shelves = (3..=6).contains(&what);
            // 做什么取决于看得见什么的（整条线里有哪些、哪些做完了、搁置着没有）先连上再做，不然两边本来就不该一样。
            let depends = matches!(what, 7 | 14 | 15 | 18..=20)
                || (shelves && ended(w) != ended(&one))
                || (what >= 28 && blind[me]);
            if depends {
                two.sync();
                two.sync();
            }
            let there = act(w, &mut here[me], who[me], &mut keys, (step, which, what));
            let single = act(&one, &mut alone[me], who[me], &mut own, (step, which, what));
            let connected = run % 2 == 0 || depends || roll(3) == 0;
            if connected {
                two.sync();
                two.sync();
                blind = [false; 2];
            } else if shelves && there.is_ok() {
                blind[1 - me] |= holds(&alone[1 - me]);
            }
            match (&there, &single) {
                (Ok(name), Ok(_)) => {
                    done += 1;
                    story.push(format!("{step}: {me} {name} #{which}"));
                }
                (Err(_), Err(_)) => {
                    refused += 1;
                    continue;
                }
                // 能不能做本来就可以不同（另一台领着的要先接过来）：这一串到此为止。
                _ => {
                    refused += 1;
                    break;
                }
            }
            if !connected {
                continue;
            }
            // 没看过的回复只留在收到的那台，另一台会照样收掉做完的上层：状态不同了，之后就没得比。
            if status(&two.a) != status(&one) {
                break;
            }
            let want = sorted(shelf(&one));
            for (name, w) in [("A", &two.a), ("B", &two.b)] {
                assert_eq!(sorted(shelf(w)), want, "run {run}, {name}: {story:#?}");
            }
        }
    }
    assert!(done > refused, "{done} done, {refused} refused");
}
