//! 评审派单的后台循环（ATM-T-1286）：一次 review_request 即完成「派出 → 评审 → 代为提交」；非阻塞发现变成跟进任务；
//! 报告没有结论、评审方没写报告时 REVIEW 任务 block、记录说明原因与怎么办，且不重复派；开关关着、打开之前发起的、
//! 评审方就是发起方的都不派；Agent 改不了开关；宿主重启时收拾上次没跑完的。

#![cfg(windows)]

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
            // 两种评审方都是这个假程序（参数不同：claude 没有 --output-last-message，报告打到 stdout）。
            resolve: Arc::new(move |_: Engine| Some(codex.clone())),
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
        self.ask_with("0000000", "abc1234")
    }

    /// 同上，候选版本用给定的提交。
    fn ask_with(&self, base: &str, head: &str) -> (String, String, String, Value) {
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
                        ("git.head".into(), head.into()),
                        ("git.base".into(), base.into()),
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

    /// 同一个被审任务再发起一轮：新建 REVIEW 任务，用检查项当前的版本。返回 `(REVIEW 任务, 请求 key)`。
    fn again(&self, parent: &str) -> (String, String) {
        let full = self.task(parent);
        let item = &full["checklist"][0];
        let checklist = item["id"].as_str().unwrap().to_owned();
        let version = item["version"].as_i64().unwrap();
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
                    objective_id: Some(objective),
                    parent_key: Some(parent.into()),
                    kind: Some("REVIEW".into()),
                    title: "再评审".into(),
                    description: Some("改完了，再看一轮。".into()),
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
                    expected_parent_checklist_version: version,
                    candidate_hashes: vec![("git.head".into(), "def5678".into())],
                    scenario: None,
                    risk: None,
                    note: None,
                },
            )
            .unwrap();
        let key = r.result["request"]["key"].as_str().unwrap().to_owned();
        (review, key)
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
    // full 视图的提交带上完整结论的标记（提交列存的是 APPROVED，peer R3-3）。
    let full = lab.w.service.ui_task_full(&user(), "ATM", &review).unwrap();
    let sub = &full["reviewRequest"]["submission"];
    assert_eq!(
        (sub["verdict"].as_str(), sub["withFollowups"].as_bool()),
        (Some("APPROVED"), Some(true)),
        "{full}"
    );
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
    // 发起方放弃这一轮（取消 REVIEW 任务）：被审任务不再显示它的失败（peer R2-9）。
    let mut cancel = PatchItem::new(&review, Operation::Cancel);
    cancel.cancel_reason = Some("换个方式重新发起".into());
    cancel.expected_version = lab.task(&review)["version"].as_i64();
    as_user(&lab, "user-cancel", cancel);
    assert!(lab.progress(&parent).is_null(), "{}", lab.progress(&parent));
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

/// 上一个宿主跑到一半退出、新的宿主起来收拾；`meanwhile` 在两者之间执行。
fn interrupted(name: &str, meanwhile: impl Fn(&Lab, &str)) -> (Lab, String, String) {
    let lab = Lab::new(name);
    let d = lab.dispatcher("report", None);
    enable(&d);
    let (_, review, request) = lab.ask();
    // 上一个宿主照真实顺序走到一半就退出了：评审方的 session 领取了 REVIEW 任务、写下 RUNNING（peer R1-4）。
    let mut b = BeginRequest::new("atm-reviewer-codex");
    b.selector.code = Some("ATM".into());
    b.role = Some("REVIEWER".into());
    b.mode = Some("project".into());
    b.resume = Some(atm_service::session::Resume::No);
    b.op_id = Some("begin-old-reviewer".into());
    let old = lab.w.service.begin(&agent(), b).unwrap().result["session"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    lab.w
        .service
        .patch_work_items(
            &agent(),
            &Target::new("P1", Some(&old), "old-start"),
            vec![PatchItem::new(&review, Operation::Start)],
        )
        .unwrap();
    assert_eq!(lab.task(&review)["status"], "IN_PROGRESS");
    let mut rec = RecordRequest::new("FACT", "评审派单：RUNNING", "codex 评审中");
    let version = lab.task(&review)["version"].as_i64();
    rec.detail =
        json!({ "state": "RUNNING", "requestKey": request, "session": old, "version": version })
            .to_string();
    rec.work_item_key = Some(review.clone());
    rec.subject_key = Some(request.clone());
    lab.w
        .service
        .review_dispatch_mark(&agent(), &Target::new("P1", Some(&old), "old-running"), rec)
        .unwrap();
    meanwhile(&lab, &review);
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
    (lab, review, request)
}

#[test]
fn an_interrupted_dispatch_is_marked_failed_on_the_next_start() {
    let (lab, review, request) = interrupted("rd-restart", |_, _| {});
    let last = lab.marks(&request).last().unwrap().1.clone();
    assert_eq!(last["reason"], "HOST_RESTARTED");
    assert_eq!(lab.task(&review)["status"], "BLOCKED");
    assert_eq!(lab.submissions(), 0);
    assert!(lab.dump().is_none(), "not re-run");
}

/// 中断期间用户把 REVIEW 任务设成了等人：收拾时只记失败，任务原样不动（peer R3-1）。
#[test]
fn recovery_leaves_a_review_task_the_user_changed_meanwhile() {
    let (lab, review, request) = interrupted("rd-restart-wait", |lab, review| {
        let mut wait = PatchItem::new(review, Operation::WaitUser);
        wait.waiting_for = Some("等客户确认范围".into());
        wait.expected_version = lab.task(review)["version"].as_i64();
        as_user(lab, "user-wait", wait);
    });
    assert_eq!(
        lab.marks(&request).last().unwrap().1["reason"],
        "HOST_RESTARTED"
    );
    let rv = lab.task(&review);
    assert_eq!(
        (rv["status"].as_str(), rv["waiting_for"].as_str()),
        (Some("WAITING_USER"), Some("等客户确认范围")),
        "{rv}"
    );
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

/// 真实 codex（ATM-T-1298 验收）：手动跑 `cargo test -p atm-dispatch --test review_dispatch -- --ignored --nocapture`。
/// 环境与宿主一样取整个进程环境（真实 %TEMP%：codex 留下的空 .tmp 目录由派单器自己收拾）。
/// 被审的是一个两次提交的小仓库，第二次提交故意写了一个边界错误。
#[test]
#[ignore = "调用真实 codex：花时间也花钱，手动跑"]
fn a_real_codex_reviews_a_small_change_and_atm_submits_for_it() {
    let lab = Lab::new("rd-real-codex");
    let repo = &lab.w.work;
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=atm-test",
                "-c",
                "user.email=atm-test@example.invalid",
            ])
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(
        repo.join("pages.py"),
        "def page(items, n, size):\n    \"\"\"第 n 页（从 0 开始），每页 size 条。\"\"\"\n    return items[n * size:(n + 1) * size]\n",
    )
    .unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "pages"]);
    let base = git(&["rev-parse", "HEAD"]);
    std::fs::write(
        repo.join("pages.py"),
        "def page(items, n, size):\n    \"\"\"第 n 页（从 1 开始），每页 size 条。\"\"\"\n    return items[n * size:(n + 1) * size]\n",
    )
    .unwrap();
    git(&["commit", "-q", "-am", "pages are numbered from 1"]);
    let head = git(&["rev-parse", "HEAD"]);

    // 与宿主找的第一个位置相同（atm_agents::env::find_codex_cli）。
    let codex = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join(r"Programs\OpenAI\Codex\bin\codex.exe");
    assert!(codex.is_file(), "codex is installed at {}", codex.display());
    let d = ReviewDispatcher::new(ReviewOptions {
        service: lab.w.service.clone(),
        principal: atm_domain::principal::Principal::authenticated_agent(Some(
            "atm-review-dispatch".into(),
        )),
        dir: lab.w.dir.join("data").join("dispatch").join("reviews"),
        resolve: Arc::new(move |e| (e == Engine::Codex).then(|| codex.clone())),
        spawner: Arc::new(Native),
        probe: Arc::new(Native),
        base_env: std::env::vars_os().collect(),
        comspec: std::env::var_os("ComSpec").map(PathBuf::from),
        now: Arc::new(atm_sync::time::now_ms),
        log: lab.w.log.clone(),
        poll: Duration::from_millis(50),
    });
    d.update_config(&user(), &json!({ "enabled": true, "timeoutMinutes": 30 }))
        .unwrap();
    let (parent, review, request, _) = lab.ask_with(&base, &head);
    let started = std::time::Instant::now();
    assert_eq!(d.tick(), 1);
    let marks = lab.marks(&request);
    let rv = lab.task(&review);
    println!(
        "elapsed {:?}\nmarks {}\nreview task {}\nparent brief {}",
        started.elapsed(),
        serde_json::to_string_pretty(&marks.iter().map(|m| &m.1).collect::<Vec<_>>()).unwrap(),
        rv,
        lab.progress(&parent)
    );
    assert_eq!(lab.submissions(), 1, "ATM submitted the verdict");
    assert_eq!(rv["status"], "DONE", "{rv}");
    assert_eq!(marks.last().unwrap().1["state"], "SUCCEEDED");
}

/// 派单状态是 ATM 自己的记录（peer R1-2）：Agent 写不了这个 topic，也替代不了派单器写的记录。
#[test]
fn an_agent_can_neither_write_nor_replace_a_dispatch_mark() {
    let lab = Lab::new("rd-forge");
    let d = lab.dispatcher(
        "report",
        Some("结论：CHANGES_REQUESTED\n\n**R1-1 · P1 · correctness：x**\n"),
    );
    enable(&d);
    let (_, review, request) = lab.ask();
    let mut rec = RecordRequest::new("FACT", "评审派单：SUCCEEDED", "伪造");
    rec.detail = json!({ "state": "SUCCEEDED", "verdict": "APPROVED" }).to_string();
    rec.work_item_key = Some(review.clone());
    rec.topic = Some("review-dispatch".into());
    rec.subject_key = Some(request.clone());
    let e = lab
        .w
        .service
        .create_record(&agent(), &lab.target(), rec)
        .unwrap_err();
    assert_eq!(e.reason, Some("RESERVED_TOPIC"), "{e:?}");
    assert_eq!(d.tick(), 1);
    let marks = lab.marks(&request);
    let mark = lab
        .w
        .count("SELECT local_no FROM records WHERE topic = 'review-dispatch' ORDER BY local_no DESC LIMIT 1");
    let mut over = RecordRequest::new("FACT", "改写", "改写派单结果");
    over.supersedes = Some(format!("ATM-R-{mark:03}"));
    let e = lab
        .w
        .service
        .create_record(&agent(), &lab.target(), over)
        .unwrap_err();
    assert_eq!(e.code.as_str(), "IMMUTABLE_RECORD", "{e:?}");
    assert_eq!(lab.marks(&request), marks);
}

fn as_user(lab: &Lab, op: &str, item: PatchItem) {
    lab.w
        .service
        .patch_work_items(&user(), &Target::new("P1", None, op), vec![item])
        .unwrap();
}

/// 只派还在 READY 的 REVIEW 任务（peer R1-8）：用户先把它阻塞了，后台不去领取、不解除阻塞、不花钱跑。
#[test]
fn a_review_task_the_user_blocked_is_left_alone() {
    let lab = Lab::new("rd-user-blocked");
    let d = lab.dispatcher("report", None);
    enable(&d);
    let (parent, review, request) = lab.ask();
    let mut block = PatchItem::new(&review, Operation::Block);
    block.blocked_reason = Some("先别审，材料还要补".into());
    block.expected_version = lab.task(&review)["version"].as_i64();
    as_user(&lab, "user-block", block);
    assert_eq!(d.tick(), 0);
    let rv = lab.task(&review);
    assert_eq!(
        (rv["status"].as_str(), rv["blocked_reason"].as_str()),
        (Some("BLOCKED"), Some("先别审，材料还要补"))
    );
    assert!(lab.marks(&request).is_empty());
    assert!(lab.dump().is_none(), "the reviewer never ran");
    // 也不再显示「排队中」。
    assert!(lab.progress(&parent).is_null(), "{}", lab.progress(&parent));
}

/// 评审期间 REVIEW 任务被改过：报告审的是旧材料，不提交（peer R1-5）；不论这一轮是交回了报告还是失败了，用户设的
/// 等待都原样留着、领取放掉（peer R2-2、R3-1）。
#[test]
fn a_review_task_changed_during_the_review_is_left_as_the_user_set_it() {
    for (name, report, reason) in [
        ("rd-changed", None, "REVIEW_TASK_CHANGED"),
        (
            "rd-changed-no-verdict",
            Some("看了，还行。\n"),
            "NO_VERDICT",
        ),
    ] {
        let lab = Lab::new(name);
        let d = lab.dispatcher("late", report);
        enable(&d);
        let (_, review, request) = lab.ask();
        let worker = {
            let d = d.clone();
            std::thread::spawn(move || d.tick())
        };
        wait_for(
            || {
                lab.marks(&request)
                    .last()
                    .is_some_and(|(_, m)| m["state"] == "RUNNING")
            },
            "the review is running",
        );
        let mut wait = PatchItem::new(&review, Operation::WaitUser);
        wait.waiting_for = Some("等客户确认范围".into());
        wait.expected_version = lab.task(&review)["version"].as_i64();
        as_user(&lab, "user-wait", wait);
        assert_eq!(worker.join().unwrap(), 1);
        let rv = lab.task(&review);
        assert_eq!(
            (rv["status"].as_str(), rv["waiting_for"].as_str()),
            (Some("WAITING_USER"), Some("等客户确认范围")),
            "{name}: {rv}"
        );
        assert!(rv["claimed_by_session_id"].is_null(), "{name}: {rv}");
        let last = lab.marks(&request).last().unwrap().1.clone();
        assert_eq!(
            (last["state"].as_str(), last["reason"].as_str()),
            (Some("FAILED"), Some(reason)),
            "{name}: {last}"
        );
        assert_eq!(lab.submissions(), 0);
    }
}

/// 评审方写了报告却异常退出：报告可能不完整，不提交（peer R1-11）。
#[test]
fn a_reviewer_that_fails_after_writing_a_report_is_not_trusted() {
    let lab = Lab::new("rd-report-fail");
    let d = lab.dispatcher("report-fail", None);
    enable(&d);
    let (_, _, request) = lab.ask();
    assert_eq!(d.tick(), 1);
    let last = lab.marks(&request).last().unwrap().1.clone();
    assert_eq!(last["reason"], "REVIEWER_FAILED", "{last}");
    assert_eq!(lab.submissions(), 0);
}

/// Claude 评审方的报告来自 stdout：提交的证据指向一个真实存在、内容就是报告的文件（peer R1-6）。
#[test]
fn a_claude_review_submits_a_report_file_that_exists() {
    let lab = Lab::new("rd-claude");
    let report = "结论：APPROVED\n\n暂定总结论：可以。\n";
    let d = lab.dispatcher("report", Some(report));
    d.update_config(
        &user(),
        &json!({ "enabled": true, "engine": "claude", "timeoutMinutes": 5 }),
    )
    .unwrap();
    let (_, _, request) = lab.ask();
    // 同名的旧报告（例如永久删除后同代码重建的项目留下的），结论相反：不能被当成这一次的（peer R2-1）。
    let dir = lab
        .w
        .dir
        .join("data")
        .join("dispatch")
        .join("reviews")
        .join("ATM");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{request}.md")),
        "结论：CHANGES_REQUESTED\n",
    )
    .unwrap();
    assert_eq!(d.tick(), 1);
    assert_eq!(lab.submissions(), 1, "{:?}", lab.marks(&request));
    let c = Connection::open(&lab.w.db).unwrap();
    let evidence: String = c
        .query_row("SELECT evidence_json FROM review_submissions", [], |r| {
            r.get(0)
        })
        .unwrap();
    let path = serde_json::from_str::<Value>(&evidence).unwrap()[0]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), report, "{path}");
    assert!(
        lab.dump().unwrap()["args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "-p"),
        "ran as claude"
    );
}

/// 第 2 轮：上一轮的报告由 ATM 摘进提示，不叫评审方去读 ATM 数据目录里的文件（peer R1-7）；上一轮失败、这一轮
/// 提交了之后，被审任务不再显示旧的失败（peer R1-9）。
#[test]
fn the_next_round_carries_the_last_report_and_shows_only_the_latest_request() {
    let lab = Lab::new("rd-round2");
    let first = "结论：CHANGES_REQUESTED\n\n**R1-1 · P1 · correctness：分页从 1 开始却按 0 算**\n";
    let d = lab.dispatcher("report", Some(first));
    enable(&d);
    let (parent, _, request) = lab.ask();
    assert_eq!(d.tick(), 1);
    assert_eq!(lab.submissions(), 1);
    let report = lab.marks(&request).last().unwrap().1["report"]
        .as_str()
        .unwrap()
        .to_owned();
    let d2 = lab.dispatcher("no-report", None);
    let (_, second) = lab.again(&parent);
    assert_eq!(d2.tick(), 1);
    let prompt = lab.dump().unwrap()["stdin"].as_str().unwrap().to_owned();
    assert!(prompt.contains("分页从 1 开始却按 0 算"), "{prompt}");
    assert!(
        !prompt.contains(&report),
        "the path is not handed out: {prompt}"
    );
    assert_eq!(lab.progress(&parent)["state"], "FAILED");
    // 失败之后照提示取消旧的、发起新的一轮，这一轮通过：被审任务只看最新的这一轮。
    let failed = lab.marks(&second).last().unwrap().1.clone();
    assert_eq!(failed["reason"], "NO_REPORT", "{failed}");
    let d3 = lab.dispatcher("report", None);
    let (_, third) = lab.again(&parent);
    assert_eq!(d3.tick(), 1);
    assert_eq!(lab.marks(&third).last().unwrap().1["state"], "SUCCEEDED");
    assert!(lab.progress(&parent).is_null(), "{}", lab.progress(&parent));
}

/// 归档的项目照样能发起复核（写入口只拒绝回收站），回执说了排队就要派出去（peer R3-2）。
#[test]
fn a_review_in_an_archived_project_is_dispatched() {
    let lab = Lab::new("rd-archived");
    let d = lab.dispatcher("report", None);
    enable(&d);
    Connection::open(&lab.w.db)
        .unwrap()
        .execute(
            "UPDATE projects SET lifecycle = 'ARCHIVED' WHERE code = 'ATM'",
            [],
        )
        .unwrap();
    let (parent, _, _, receipt) = lab.ask_with_receipt();
    assert_eq!(receipt["dispatch"]["state"], "QUEUED", "{receipt}");
    assert_eq!(lab.progress(&parent)["state"], "QUEUED");
    assert_eq!(d.tick(), 1);
    assert_eq!(lab.submissions(), 1);
}
