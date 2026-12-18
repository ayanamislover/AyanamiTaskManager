//! 评审派单的后台循环（ATM-T-1286）：一次 review_request 即完成「派出 → 评审 → 代为提交」；非阻塞发现变成跟进任务；
//! 报告没有结论、评审方没写报告时 REVIEW 任务 block、记录说明原因与怎么办，且不重复派；开关关着、打开之前发起的、
//! 评审方就是发起方的都不派；Agent 改不了开关；宿主重启时收拾上次没跑完的。

mod support;

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use atm_dispatch::process::Native;
use atm_dispatch::review_dispatch::{ReviewDispatcher, ReviewOptions};
use atm_dispatch::reviewer::Engine;
use atm_domain::work::Operation;
use atm_service::memory::RecordRequest;
use atm_service::read::{BriefRequest, TaskGetRequest, TaskView};
use atm_service::session::BeginRequest;
use atm_service::work::{CreateItem, NewChecklist, PatchItem, ReviewRequest, Target};
use rusqlite::Connection;
use serde_json::{Value, json};
use support::*;

const FAKE_CODEX: &str = env!("CARGO_BIN_EXE_atm-fake-codex");

struct Lab {
    w: World,
    /// 发起方（claude-code）的 session。
    s: String,
    codex: PathBuf,
    op: std::cell::Cell<u32>,
}

impl Lab {
    fn new(name: &str) -> Lab {
        let w = world(name);
        let codex = w.dir.join(format!("codex-{}.exe", std::process::id()));
        std::fs::copy(FAKE_CODEX, &codex).unwrap();
        let mut b = BeginRequest::new("claude-code");
        b.selector.code = Some("ATM".into());
        b.cwd = Some(w.work.to_string_lossy().into_owned());
        b.mode = Some("project".into());
        b.op_id = Some("begin-requester".into());
        let s = w.service.begin(&agent(), b).unwrap().result["session"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        Lab {
            w,
            s,
            codex,
            op: std::cell::Cell::new(0),
        }
    }

    fn target(&self) -> Target {
        self.op.set(self.op.get() + 1);
        Target::new("P1", Some(&self.s), format!("lab-{}", self.op.get()))
    }

    fn dispatcher(&self, mode: &str, report: Option<&str>) -> ReviewDispatcher {
        let mut env: Vec<(OsString, OsString)> = ["SystemRoot", "SYSTEMDRIVE", "PATH"]
            .iter()
            .filter_map(|k| std::env::var_os(k).map(|v| (OsString::from(k), v)))
            .collect();
        let temp = self.w.dir.join("temp");
        std::fs::create_dir_all(&temp).unwrap();
        env.extend([
            ("TEMP".into(), temp.clone().into_os_string()),
            ("TMP".into(), temp.into_os_string()),
            ("FAKE_CODEX_MODE".into(), mode.into()),
            (
                "FAKE_CODEX_DUMP".into(),
                self.w.dir.join("codex-dump.json").into_os_string(),
            ),
        ]);
        if let Some(r) = report {
            env.push(("FAKE_CODEX_REPORT".into(), r.into()));
        }
        let codex = self.codex.clone();
        ReviewDispatcher::new(ReviewOptions {
            service: self.w.service.clone(),
            principal: atm_domain::principal::Principal::authenticated_agent(Some(
                "atm-review-dispatch".into(),
            )),
            dir: self.w.dir.join("data").join("dispatch").join("reviews"),
            resolve: Arc::new(move |e| (e == Engine::Codex).then(|| codex.clone())),
            spawner: Arc::new(Native),
            probe: Arc::new(Native),
            base_env: env,
            comspec: None,
            now: Arc::new(atm_sync::time::now_ms),
            log: self.w.log.clone(),
            poll: Duration::from_millis(50),
        })
    }

    /// 被审任务（带检查项）、它下面的 REVIEW 任务，发起复核。返回 `(被审任务, REVIEW 任务, 请求 key)`。
    fn ask(&self) -> (String, String, String) {
        let (parent, review, key, _) = self.ask_with_receipt();
        (parent, review, key)
    }

    /// 被审任务的 brief 里 `currentTask.review.dispatch`。
    fn progress(&self, parent: &str) -> Value {
        let brief = self
            .w
            .service
            .brief(
                &agent(),
                "ATM",
                &BriefRequest {
                    session: Some(self.s.clone()),
                    task_key: Some(parent.into()),
                    max_chars: 5000,
                    ..BriefRequest::default()
                },
            )
            .unwrap();
        brief["currentTask"]["review"]["dispatch"].clone()
    }

    fn ask_with_receipt(&self) -> (String, String, String, Value) {
        let objective = self.w.service.ui_objectives(&user(), "ATM").unwrap()[0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let r = self
            .w
            .service
            .create_work_items(
                &agent(),
                &self.target(),
                vec![CreateItem {
                    objective_id: Some(objective.clone()),
                    title: "被审任务".into(),
                    checklist: vec![NewChecklist {
                        title: "独立评审".into(),
                        evidence_required: false,
                        weight: None,
                    }],
                    ..Default::default()
                }],
            )
            .unwrap();
        let parent = r.result["items"][0]["key"].as_str().unwrap().to_owned();
        let checklist = r.result["checklist"][&parent][0]
            .as_str()
            .unwrap()
            .to_owned();
        self.w
            .service
            .patch_work_items(
                &agent(),
                &self.target(),
                vec![PatchItem::new(&parent, Operation::Start)],
            )
            .unwrap();
        let r = self
            .w
            .service
            .create_work_items(
                &agent(),
                &self.target(),
                vec![CreateItem {
                    objective_id: Some(objective),
                    parent_key: Some(parent.clone()),
                    kind: Some("REVIEW".into()),
                    assignee_agent_id: Some("codex".into()),
                    title: "评审".into(),
                    description: Some("看 desk_vault.rs 的取较新逻辑。".into()),
                    ..Default::default()
                }],
            )
            .unwrap();
        let review = r.result["items"][0]["key"].as_str().unwrap().to_owned();
        let r = self
            .w
            .service
            .request_review(
                &agent(),
                &self.target(),
                ReviewRequest {
                    review_task_key: review.clone(),
                    expected_review_task_version: Some(1),
                    parent_checklist_id: checklist,
                    expected_parent_checklist_version: 0,
                    candidate_hashes: vec![
                        ("git.head".into(), "abc1234".into()),
                        ("git.base".into(), "0000000".into()),
                    ],
                    scenario: Some("两台电脑之间同步".into()),
                    risk: Some("HIGH".into()),
                    note: None,
                },
            )
            .unwrap();
        let key = r.result["request"]["key"].as_str().unwrap().to_owned();
        (parent, review, key, r.result)
    }

    fn task(&self, key: &str) -> Value {
        self.w
            .service
            .task_get(
                &agent(),
                "ATM",
                &TaskGetRequest {
                    view: TaskView::Full,
                    max_chars: 50_000,
                    ..TaskGetRequest::new(key)
                },
            )
            .unwrap()
    }

    /// 派单记录（topic review-dispatch）：`(状态, detail)`，按写入先后。
    fn marks(&self, request: &str) -> Vec<(String, Value)> {
        let c = Connection::open(&self.w.db).unwrap();
        let mut st = c
            .prepare(
                "SELECT status, detail FROM records WHERE topic = 'review-dispatch' AND subject_key = ?1 ORDER BY local_no",
            )
            .unwrap();
        st.query_map([request], |r| {
            Ok((
                r.get::<_, String>(0)?,
                serde_json::from_str(&r.get::<_, String>(1)?).unwrap(),
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    fn submissions(&self) -> i64 {
        self.w.count("SELECT count(*) FROM review_submissions")
    }

    fn dump(&self) -> Option<Value> {
        std::fs::read_to_string(self.w.dir.join("codex-dump.json"))
            .ok()
            .map(|t| serde_json::from_str(&t).unwrap())
    }
}

fn enable(d: &ReviewDispatcher) {
    d.update_config(&user(), &json!({ "enabled": true, "timeoutMinutes": 5 }))
        .unwrap();
}

#[test]
fn one_review_request_is_dispatched_reviewed_and_submitted() {
    let lab = Lab::new("rd-approved");
    let d = lab.dispatcher(
        "report",
        Some("结论：APPROVED\n\n暂定总结论：可以合。\n\n**R1-1 · P2 · test：缺一条回退用例**\n依据 a.rs:1\n"),
    );
    enable(&d);
    let (parent, review, request) = lab.ask();
    assert_eq!(d.tick(), 1);
    // 评审方收到的提示：场景、风险、按提交审，材料包在本轮说明里。
    let dump = lab.dump().unwrap();
    let prompt = dump["stdin"].as_str().unwrap();
    for want in [
        "两台电脑之间同步",
        "风险等级：HIGH",
        "`git diff 0000000 abc1234` 的全部改动",
        "git show abc1234:<路径>",
        "看 desk_vault.rs 的取较新逻辑。",
        request.as_str(),
    ] {
        assert!(prompt.contains(want), "{want} not in {prompt}");
    }
    assert_eq!(lab.submissions(), 1, "{:?}", lab.marks(&request));
    let rv = lab.task(&review);
    assert_eq!(rv["status"], "DONE", "{rv}");
    // 非阻塞发现变成跟进任务；发起方读被审任务能看到这一轮的结论与跟进。
    let followups = lab.w.count("SELECT count(*) FROM work_items WHERE status = 'BACKLOG' AND title LIKE '%缺一条回退用例%'");
    assert_eq!(followups, 1);
    let brief = lab
        .w
        .service
        .brief(
            &agent(),
            "ATM",
            &BriefRequest {
                session: Some(lab.s.clone()),
                task_key: Some(parent.clone()),
                max_chars: 5000,
                ..BriefRequest::default()
            },
        )
        .unwrap();
    let review_view = &brief["currentTask"]["review"];
    assert_eq!(review_view["rounds"], 1, "{brief}");
    let followup_keys = review_view["followups"].as_array().unwrap();
    assert_eq!(followup_keys.len(), 1, "{brief}");
    let followup = lab.task(followup_keys[0].as_str().unwrap());
    assert!(
        followup["title"]
            .as_str()
            .unwrap()
            .contains("缺一条回退用例"),
        "{followup}"
    );
    let marks = lab.marks(&request);
    let states: Vec<(&str, &str)> = marks
        .iter()
        .map(|(s, d)| (s.as_str(), d["state"].as_str().unwrap()))
        .collect();
    assert_eq!(states, [("SUPERSEDED", "RUNNING"), ("ACTIVE", "SUCCEEDED")]);
    assert_eq!(marks[1].1["verdict"], "APPROVED_WITH_FOLLOWUPS");
    assert!(PathBuf::from(marks[1].1["report"].as_str().unwrap()).is_file());
    // 已经派过：不会再派。
    assert_eq!(d.tick(), 0);
}

#[test]
fn a_report_without_a_verdict_blocks_the_review_task_and_says_why() {
    let lab = Lab::new("rd-no-verdict");
    let d = lab.dispatcher("report", Some("我看了一下，大体还行。\n"));
    enable(&d);
    let (parent, review, request, receipt) = lab.ask_with_receipt();
    // 回执告诉发起方这一轮会自动派出去；派之前 brief 里是排队中。
    assert_eq!(
        (
            receipt["dispatch"]["engine"].as_str(),
            receipt["dispatch"]["state"].as_str()
        ),
        (Some("codex"), Some("QUEUED")),
        "{receipt}"
    );
    assert_eq!(lab.progress(&parent)["state"], "QUEUED");
    assert_eq!(lab.progress(&parent)["request"], request.as_str());
    assert_eq!(d.tick(), 1);
    assert_eq!(lab.submissions(), 0);
    // 失败：发起方的 brief 里有原因与怎么办。
    let p = lab.progress(&parent);
    assert_eq!(
        (p["state"].as_str(), p["reason"].as_str()),
        (Some("FAILED"), Some("NO_VERDICT")),
        "{p}"
    );
    assert!(p["fix"].as_str().unwrap().contains("重新发起复核"), "{p}");
    let rv = lab.task(&review);
    assert_eq!(rv["status"], "BLOCKED", "{rv}");
    let why = rv["blocked_reason"].as_str().unwrap();
    assert!(
        why.contains("NO_VERDICT") && why.contains("重新发起复核"),
        "{rv}"
    );
    let marks = lab.marks(&request);
    let last = &marks.last().unwrap().1;
    assert_eq!(
        (last["state"].as_str(), last["reason"].as_str()),
        (Some("FAILED"), Some("NO_VERDICT"))
    );
    assert!(last["fix"].as_str().unwrap().contains("重新发起复核"));
    // 界面的任务抽屉（full 视图）：REVIEW 任务的 reviewRequest、被审任务的 review 里都有这次派单。
    let ui = |key: &str| lab.w.service.ui_task_full(&user(), "ATM", key).unwrap();
    let r = ui(&review);
    assert_eq!(r["reviewRequest"]["dispatch"]["state"], "FAILED", "{r}");
    assert_eq!(
        r["reviewRequest"]["dispatch"]["reason"], "NO_VERDICT",
        "{r}"
    );
    let p = ui(&parent);
    assert_eq!(p["review"]["dispatch"]["state"], "FAILED", "{p}");
    assert!(p.get("reviewRequest").is_none(), "{p}");
    // 失败的也不重派（重派要花钱，由人决定）；新的 Dispatcher（宿主重启）也一样。
    assert_eq!(d.tick(), 0);
    assert_eq!(lab.dispatcher("report", None).tick(), 0);
    assert_eq!(lab.submissions(), 0);
}

#[test]
fn a_reviewer_that_leaves_no_report_fails_visibly() {
    let lab = Lab::new("rd-no-report");
    let d = lab.dispatcher("no-report", None);
    enable(&d);
    let (_, review, request) = lab.ask();
    assert_eq!(d.tick(), 1);
    assert_eq!(lab.task(&review)["status"], "BLOCKED");
    assert_eq!(lab.marks(&request).last().unwrap().1["reason"], "NO_REPORT");
}

#[test]
fn nothing_is_dispatched_while_off_or_for_requests_made_before_turning_it_on() {
    let lab = Lab::new("rd-off");
    let d = lab.dispatcher("report", None);
    let (early_parent, _, early, receipt) = lab.ask_with_receipt();
    assert!(receipt.get("dispatch").is_none(), "{receipt}");
    assert_eq!(d.tick(), 0, "off");
    enable(&d);
    assert_eq!(d.tick(), 0, "made before turning it on");
    assert!(lab.dump().is_none());
    assert!(lab.marks(&early).is_empty());
    assert!(
        lab.progress(&early_parent).is_null(),
        "made before turning it on: never queued"
    );
    // Agent 改不了开关；设置页读得到配置与评审方是否可用。
    assert!(
        d.update_config(&agent(), &json!({ "enabled": false }))
            .is_err()
    );
    let view = d.config_view(&user()).unwrap();
    assert_eq!(
        (view["enabled"].as_bool(), view["available"].as_bool()),
        (Some(true), Some(true))
    );
    assert!(view["enabledAt"].is_string());
    d.update_config(&user(), &json!({ "enabled": false }))
        .unwrap();
    lab.ask();
    assert_eq!(d.tick(), 0, "turned off again");
}

#[test]
fn an_interrupted_dispatch_is_marked_failed_on_the_next_start() {
    let lab = Lab::new("rd-restart");
    let d = lab.dispatcher("report", None);
    enable(&d);
    let (_, review, request) = lab.ask();
    // 上一个宿主写下 RUNNING 之后就退出了：用评审方的身份补这条记录。
    let mut b = BeginRequest::new("atm-reviewer-codex");
    b.selector.code = Some("ATM".into());
    b.role = Some("REVIEWER".into());
    b.mode = Some("project".into());
    b.op_id = Some("begin-old-reviewer".into());
    let old = lab.w.service.begin(&agent(), b).unwrap().result["session"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut rec = RecordRequest::new("FACT", "评审派单：RUNNING", "codex 评审中");
    rec.detail = json!({ "state": "RUNNING", "requestKey": request }).to_string();
    rec.work_item_key = Some(review.clone());
    rec.topic = Some("review-dispatch".into());
    rec.subject_key = Some(request.clone());
    lab.w
        .service
        .create_record(&agent(), &Target::new("P1", Some(&old), "old-running"), rec)
        .unwrap();
    let fresh = lab.dispatcher("report", None);
    fresh.start();
    wait_for(
        || {
            lab.marks(&request)
                .last()
                .is_some_and(|(_, d)| d["state"] == "FAILED")
        },
        "the interrupted dispatch is marked failed",
    );
    fresh.close();
    let last = lab.marks(&request).last().unwrap().1.clone();
    assert_eq!(last["reason"], "HOST_RESTARTED");
    assert_eq!(lab.task(&review)["status"], "BLOCKED");
    assert_eq!(lab.submissions(), 0);
    assert!(lab.dump().is_none(), "not re-run");
}

#[test]
fn the_reviewer_never_reviews_its_own_request() {
    let lab = Lab::new("rd-self");
    // 发起方用的就是评审方的 agent id。
    let mut b = BeginRequest::new("atm-reviewer-codex");
    b.selector.code = Some("ATM".into());
    b.mode = Some("project".into());
    b.op_id = Some("begin-self".into());
    let s = lab.w.service.begin(&agent(), b).unwrap().result["session"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let lab = Lab { s, ..lab };
    let d = lab.dispatcher("report", None);
    enable(&d);
    let (_, _, request) = lab.ask();
    assert_eq!(d.tick(), 1);
    assert!(lab.dump().is_none(), "never launched");
    assert_eq!(
        lab.marks(&request).last().unwrap().1["reason"],
        "REVIEWER_IS_REQUESTER"
    );
}
