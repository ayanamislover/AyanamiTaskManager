//! 复核的出口标准（ATM-T-1278）：使用场景与风险、APPROVED_WITH_FOLLOWUPS、轮次预算。

mod support;

use atm_domain::error::ErrorCode;
use atm_domain::evidence::{Evidence, EvidenceKind};
use atm_domain::work::Operation;
use atm_service::read::{BriefRequest, TaskGetRequest, TaskView};
use atm_service::work::{CreateItem, NewChecklist, ReviewRequest, ReviewSubmit, Verdict};
use atm_service::write::Written;
use serde_json::{Value, json};
use support::*;

/// S1 建被审任务 P（带检查项「独立评审」）并 start。返回 `(P, 检查项 id)`。
fn parent(w: &World) -> (String, String) {
    let r = w
        .create_as(
            &agent(),
            Some("S1"),
            vec![CreateItem {
                checklist: vec![NewChecklist {
                    title: "独立评审".into(),
                    evidence_required: false,
                    weight: None,
                }],
                ..item("被审任务")
            }],
        )
        .unwrap();
    let key = r.result["items"][0]["key"].as_str().unwrap().to_owned();
    let checklist = r.result["checklist"][&key][0].as_str().unwrap().to_owned();
    w.patch_as(&agent(), Some("S1"), vec![p(&key, Operation::Start)])
        .unwrap();
    (key, checklist)
}

/// 在 P 下面建一轮 REVIEW 任务。
fn review_task(w: &World, parent: &str) -> String {
    let r = w
        .create_as(
            &agent(),
            Some("S1"),
            vec![CreateItem {
                parent_key: Some(parent.into()),
                kind: Some("REVIEW".into()),
                ..item("评审")
            }],
        )
        .unwrap();
    r.result["items"][0]["key"].as_str().unwrap().to_owned()
}

fn request(review: &str, checklist: &str) -> ReviewRequest {
    ReviewRequest {
        review_task_key: review.into(),
        expected_review_task_version: Some(1),
        parent_checklist_id: checklist.into(),
        expected_parent_checklist_version: 0,
        candidate_hashes: vec![("git.head".into(), "abcdef1".into())],
        scenario: None,
        risk: None,
        note: None,
    }
}

fn submit(request_key: &str, review: &str, verdict: Verdict, followups: &[&str]) -> ReviewSubmit {
    ReviewSubmit {
        request_key: request_key.into(),
        review_task_key: Some(review.into()),
        expected_review_task_version: Some(2),
        verdict,
        reviewed_hashes: vec![("git.head".into(), "abcdef1".into())],
        evidence: vec![Evidence::Item {
            kind: EvidenceKind::File,
            value: "output/review.md".into(),
            note: None,
        }],
        followups: followups.iter().map(|f| (*f).to_owned()).collect(),
        note: None,
    }
}

impl World {
    fn ask(&self, req: ReviewRequest) -> Result<Written, atm_domain::error::DomainError> {
        self.svc
            .request_review(&agent(), &self.target(Some("S1")), req)
    }

    /// RV 领取并提交。
    fn answer(&self, req: ReviewSubmit) -> Result<Written, atm_domain::error::DomainError> {
        let review = req.review_task_key.clone().unwrap();
        self.patch_as(&agent(), Some("RV"), vec![p(&review, Operation::Start)])
            .unwrap();
        self.svc
            .submit_review(&agent(), &self.target(Some("RV")), req)
    }

    /// 已经领取之后提交。
    fn answer_started(&self, req: ReviewSubmit) {
        self.svc
            .submit_review(&agent(), &self.target(Some("RV")), req)
            .unwrap();
    }

    /// 一整轮：建 REVIEW 任务、发起、按 verdict 提交。返回请求 key。
    fn round(&self, parent: &str, checklist: &str, verdict: Verdict) -> String {
        let review = review_task(self, parent);
        let r = self.ask(request(&review, checklist)).unwrap();
        let key = r.result["request"]["key"].as_str().unwrap().to_owned();
        self.answer(submit(&key, &review, verdict, &[])).unwrap();
        key
    }

    fn current(&self, session: &str) -> Value {
        let b = self
            .svc
            .brief(
                &agent(),
                "ATM",
                &BriefRequest {
                    session: Some(session.into()),
                    max_chars: 5000,
                    ..BriefRequest::default()
                },
            )
            .unwrap();
        b["currentTask"].clone()
    }
}

/// 验收 1：场景与风险随请求记下，复核方的 brief 与 task_get 都能看到；没声明场景的单轮复核，brief 不变。
#[test]
fn scenario_and_risk_reach_the_reviewer() {
    let w = world("rx-scope");
    let (a, ac) = parent(&w);
    let plain = review_task(&w, &a);
    w.ask(request(&plain, &ac)).unwrap();
    w.patch_as(&agent(), Some("RV"), vec![p_(&plain)]).unwrap();
    assert!(
        w.current("RV").get("review").is_none(),
        "old shape unchanged"
    );
    w.answer_started(submit("ATM-RR-0001", &plain, Verdict::Approved, &[]));

    let (p, c) = parent(&w);
    let review = review_task(&w, &p);
    let r = w
        .ask(ReviewRequest {
            scenario: Some("  本机单用户，多个 Agent 共用一个 ATM ".into()),
            risk: Some("normal".into()),
            ..request(&review, &c)
        })
        .unwrap();
    assert!(r.result["scopeRecordKey"].is_string());
    w.patch_as(&agent(), Some("RV"), vec![p_(&review)]).unwrap();
    let cur = w.current("RV");
    assert_eq!(cur["key"], review);
    assert_eq!(cur["review"]["request"], "ATM-RR-0002");
    assert_eq!(
        cur["review"]["scenario"],
        "本机单用户，多个 Agent 共用一个 ATM"
    );
    assert_eq!(cur["review"]["risk"], "NORMAL");
    assert!(cur["review"]["rule"].as_str().unwrap().contains("判阻塞"));

    let got = w
        .svc
        .task_get(
            &agent(),
            "ATM",
            &TaskGetRequest {
                view: TaskView::Full,
                ..TaskGetRequest::new(&review)
            },
        )
        .unwrap();
    let rr = &got["review_request"];
    assert_eq!(
        rr["scenario"], "本机单用户，多个 Agent 共用一个 ATM",
        "{got}"
    );
    assert_eq!(rr["risk"], "NORMAL");

    // 风险只收三个值。
    let bad = review_task(&w, &p);
    w.refused(ErrorCode::INVALID_ARGUMENT, || {
        w.ask(ReviewRequest {
            risk: Some("EXTREME".into()),
            ..request(&bad, &c)
        })
    });
}

fn p_(key: &str) -> atm_service::work::PatchItem {
    p(key, Operation::Start)
}

/// 验收 2：APPROVED_WITH_FOLLOWUPS 关掉检查项，非阻塞发现各成一个跟进任务，不挡被审任务完成。
#[test]
fn approved_with_followups_spins_off_tasks() {
    let w = world("rx-followups");
    let (p, c) = parent(&w);
    let review = review_task(&w, &p);
    let key = w.ask(request(&review, &c)).unwrap().result["request"]["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = w
        .answer(submit(
            &key,
            &review,
            Verdict::ApprovedWithFollowups,
            &["错误文案可以更具体", "  补一条空列表的用例 "],
        ))
        .unwrap();
    assert_eq!(r.result["verdict"], "APPROVED_WITH_FOLLOWUPS");
    assert_eq!(r.result["parentChecklist"]["status"], "DONE");
    let followups: Vec<String> = r.result["followups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            assert_eq!(v["status"], "BACKLOG");
            assert_eq!(v["version"], 1);
            v["key"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(followups.len(), 2);
    for f in &followups {
        assert_eq!(w.col(f, "parent_id"), Value::Null, "not under {p}");
        assert_eq!(w.col(f, "priority"), "LOW");
        assert_eq!(w.col(f, "status"), "BACKLOG", "not competing for next");
        assert_eq!(w.col(f, "milestone_id"), w.col(&p, "milestone_id"));
    }
    assert_eq!(w.col(&followups[1], "title"), "补一条空列表的用例");
    assert_eq!(
        w.count(
            "SELECT COUNT(*) FROM work_item_relations WHERE project_id = 'PA' AND relation_type = 'DISCOVERED_FROM'"
        ),
        2
    );
    // 提交列仍是两值；真实结论在 VERIFICATION 记录里。
    assert_eq!(
        w.scalar("SELECT verdict FROM review_submissions WHERE project_id = 'PA'"),
        "APPROVED"
    );
    assert_eq!(
        w.scalar("SELECT title FROM records WHERE project_id = 'PA' AND kind = 'VERIFICATION'"),
        format!("Review APPROVED_WITH_FOLLOWUPS: {review}")
    );
    // 被审任务完成前，发起方的 brief 一直列出仍在 BACKLOG 的跟进；转 ready 的就不再列。
    assert_eq!(w.current("S1")["review"]["followups"], json!(followups));
    w.patch_as(
        &agent(),
        Some("S1"),
        vec![atm_service::work::PatchItem {
            expected_version: Some(1),
            ..support::p(&followups[0], Operation::Ready)
        }],
    )
    .unwrap();
    assert_eq!(
        w.current("S1")["review"]["followups"],
        json!([followups[1]])
    );
    // 跟进任务不挡被审任务的完成门。
    w.patch_as(
        &agent(),
        Some("S1"),
        vec![support::p(&p, Operation::Complete)],
    )
    .unwrap();
    assert_eq!(w.col(&p, "status"), "DONE");
}

/// APPROVED 不带 followups，APPROVED_WITH_FOLLOWUPS 必须带；都在入参校验就拒绝。
#[test]
fn followups_go_with_the_right_verdict() {
    let w = world("rx-followups-no");
    let (p, c) = parent(&w);
    let review = review_task(&w, &p);
    w.ask(request(&review, &c)).unwrap();
    w.patch_as(&agent(), Some("RV"), vec![p_(&review)]).unwrap();
    for (verdict, followups) in [
        (Verdict::Approved, vec!["顺手的建议"]),
        (Verdict::ApprovedWithFollowups, vec![]),
    ] {
        let e = w.refused(ErrorCode::INVALID_ARGUMENT, || {
            w.svc.submit_review(
                &agent(),
                &w.target(Some("RV")),
                submit("ATM-RR-0001", &review, verdict, &followups),
            )
        });
        assert_eq!(e.details["field"], "followups", "{verdict:?}");
    }
}

/// 验收 3：连续两轮 CHANGES_REQUESTED 后，第三次发起没有 note 就拒绝；带 note 记一条重新评估、计数清零。
/// 发起方的 brief 在需要重新评估时标出来。
#[test]
fn two_changes_requested_in_a_row_need_a_reevaluation() {
    let w = world("rx-budget");
    let (p, c) = parent(&w);
    w.round(&p, &c, Verdict::ChangesRequested);
    assert!(
        w.current("S1").get("review").is_none(),
        "one round: unchanged"
    );
    w.round(&p, &c, Verdict::ChangesRequested);
    let cur = w.current("S1");
    assert_eq!(cur["key"], p);
    assert_eq!(cur["review"]["rounds"], 2);
    assert_eq!(cur["review"]["changesRequested"], 2);
    assert_eq!(cur["review"]["reevaluationRequired"], true);

    let third = review_task(&w, &p);
    let e = w.refused(ErrorCode::REVIEW_REEVALUATION_REQUIRED, || {
        w.ask(request(&third, &c))
    });
    assert_eq!(e.details["task_key"], p);
    assert_eq!(e.details["review_task_key"], json!(third));
    assert_eq!(e.details["rounds"], 2);
    assert_eq!(e.details["changes_requested"], 2);

    let r = w
        .ask(ReviewRequest {
            note: Some("缩范围：边界情形转跟进，只修阻塞项".into()),
            ..request(&third, &c)
        })
        .unwrap();
    let record = r.result["reevaluationRecordKey"].as_str().unwrap();
    assert!(record.starts_with("ATM-D-"), "{record}");
    assert_eq!(
        w.scalar(
            "SELECT summary FROM records WHERE project_id = 'PA' AND topic = 'review-reevaluation'"
        ),
        "缩范围：边界情形转跟进，只修阻塞项"
    );
    let cur = w.current("S1");
    assert_eq!(cur["review"]["changesRequested"], 0);
    assert!(cur["review"].get("reevaluationRequired").is_none());

    // 第三轮复核方看到的是增量复核的规则。
    let key = r.result["request"]["key"].as_str().unwrap().to_owned();
    w.patch_as(&agent(), Some("RV"), vec![p_(&third)]).unwrap();
    let rv = w.current("RV");
    assert_eq!(rv["review"]["round"], 3);
    assert!(rv["review"]["rule"].as_str().unwrap().contains("增量"));
    w.svc
        .submit_review(
            &agent(),
            &w.target(Some("RV")),
            submit(&key, &third, Verdict::ChangesRequested, &["次要：日志措辞"]),
        )
        .unwrap();
    // 重新评估之后只连续一轮，第四次照常发起。
    let fourth = review_task(&w, &p);
    w.ask(request(&fourth, &c)).unwrap();
}

/// ATM-T-1335：复核是最后一个子任务时，通过之后没人领、没写验收条件的父任务跟着关；要求修改就不关。
#[test]
fn an_approved_last_review_settles_the_parent() {
    let w = world("review-closeout");
    let (key, checklist) = parent(&w);
    w.s1(p(&key, Operation::Release)).unwrap();
    let r = w
        .create_as(
            &agent(),
            Some("S1"),
            vec![CreateItem {
                parent_key: Some(key.clone()),
                ..item("实现")
            }],
        )
        .unwrap();
    let work = r.result["items"][0]["key"].as_str().unwrap().to_owned();
    w.s1(p(&work, Operation::Complete)).unwrap();
    let review = review_task(&w, &key);
    let r = w.ask(request(&review, &checklist)).unwrap();
    let request_key = r.result["request"]["key"].as_str().unwrap().to_owned();
    let r = w
        .answer(submit(
            &request_key,
            &review,
            Verdict::ChangesRequested,
            &[],
        ))
        .unwrap();
    assert!(
        r.result.get("parentsReady").is_none(),
        "刚要求修改，不提可以关"
    );
    assert_eq!(status(&w, &key), "READY");
    let review = review_task(&w, &key);
    let r = w.ask(request(&review, &checklist)).unwrap();
    let request_key = r.result["request"]["key"].as_str().unwrap().to_owned();
    let r = w
        .answer(submit(&request_key, &review, Verdict::Approved, &[]))
        .unwrap();
    assert_eq!(r.result["parentsClosed"][0]["taskKey"], key.as_str());
    assert_eq!(status(&w, &key), "DONE");
}

/// 评审方不接手父任务：用户在父任务上的回复留给接着做的会话，不会被评审提交顺手拿走。
#[test]
fn a_review_leaves_the_reply_on_the_parent_alone() {
    let w = world("review-reply");
    let (key, checklist) = parent(&w);
    let r = w
        .create_as(
            &agent(),
            Some("S1"),
            vec![CreateItem {
                parent_key: Some(key.clone()),
                ..item("实现")
            }],
        )
        .unwrap();
    let work = r.result["items"][0]["key"].as_str().unwrap().to_owned();
    w.s1(p(&work, Operation::Complete)).unwrap();
    let review = review_task(&w, &key);
    let r = w.ask(request(&review, &checklist)).unwrap();
    let request_key = r.result["request"]["key"].as_str().unwrap().to_owned();
    w.s1(p(&key, Operation::Release)).unwrap();
    w.svc
        .reply_work_item(
            &user(),
            &w.target(None),
            atm_service::work::ReplyRequest {
                task_key: key.clone(),
                text: "先别发".into(),
                question: None,
            },
        )
        .unwrap();
    let r = w
        .answer(submit(&request_key, &review, Verdict::Approved, &[]))
        .unwrap();
    assert!(r.result.get("replies").is_none(), "{}", r.result);
    assert_eq!(r.result["parentsReady"][0]["taskKey"], key.as_str());
    let r = w.s1(p(&key, Operation::Start)).unwrap();
    assert_eq!(r.result["replies"][0]["reply"], "先别发");
}
