//! Session 生命周期的验收（W2e；02 §2、S-001～S-022，00 02 C-06、C-07、C-08、C-14、C-17，03 C-04、P-006，
//! 10 R3、R4′、R11 A1、A3、P1-3）。拒绝一律按整库逐表逐行快照核对零变化。

mod support;

use atm_domain::error::ErrorCode;
use atm_domain::principal::{JobId, Principal};
use atm_domain::time::Timestamp;
use atm_domain::work::Operation;
use atm_service::memory::{ProgressRequest, ProgressScope, RecordRequest};
use atm_service::read::BeginBrief;
use atm_service::session::{
    BeginRequest, EndRequest, GitContext, Outcome, ProjectSelector, Resume, SweepPolicy,
};
use atm_service::work::Target;
use atm_service::write::Written;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use support::*;

// ---------- 助手 ----------

fn agent_in(group: &str) -> Principal {
    Principal::authenticated_agent(Some(group.to_owned()))
}

fn begin_req(agent: &str) -> BeginRequest {
    BeginRequest {
        selector: ProjectSelector {
            code: Some("ATM".into()),
            ..ProjectSelector::default()
        },
        cwd: Some("R:/repo".into()),
        ..BeginRequest::new(agent)
    }
}

fn sid(w: &Written) -> String {
    w.result["session"]["id"].as_str().unwrap().to_owned()
}

fn now_minus(minutes: i64) -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    Timestamp::from_millis(ms - minutes * 60_000).to_string()
}

fn end(outcome: Outcome, release: bool) -> EndRequest {
    EndRequest {
        outcome,
        summary: "收工".into(),
        next: vec!["接着做".into()],
        release_claims: release,
        retirement_reason: None,
        git: None,
        code: None,
    }
}

fn system() -> Principal {
    Principal::system_job(JobId::StartupRecover)
}

impl World {
    fn begin(&self, req: BeginRequest) -> Written {
        self.svc.begin(&agent(), req).unwrap()
    }

    fn end_as(
        &self,
        session: &str,
        req: EndRequest,
    ) -> Result<Written, atm_domain::error::DomainError> {
        self.svc
            .end_session(&agent(), &self.target(Some(session)), req)
    }

    fn record_as(
        &self,
        session: &str,
        title: &str,
    ) -> Result<Written, atm_domain::error::DomainError> {
        self.svc.create_record(
            &agent(),
            &self.target(Some(session)),
            RecordRequest::new("FACT", title, "摘要"),
        )
    }

    /// codex 在 R:/repo 开的新会话。
    fn fresh_session(&self) -> String {
        sid(&self.begin(BeginRequest {
            resume: Some(Resume::No),
            ..begin_req("codex")
        }))
    }

    /// 让会话领着一个新任务，返回 key。
    fn hold(&self, session: &str, title: &str) -> String {
        let k = self.task(title);
        self.patch_as(&agent(), Some(session), vec![p(&k, Operation::Start)])
            .unwrap();
        k
    }

    /// 心跳超时关闭：和真的关闭一样清掉 current_work_item_id，领取留着。
    fn drop_dead(&self, session: &str) {
        self.exec(&format!(
            "UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'HEARTBEAT_TIMEOUT',
               current_work_item_id = NULL WHERE id = '{session}'"
        ));
    }

    fn sessions(&self) -> i64 {
        self.count("SELECT count(*) FROM agent_sessions WHERE project_id = 'PA'")
    }

    /// 归档、垃圾箱两个项目（ARC、TRS）。
    fn more_projects(&self) {
        self.exec(&format!(
            "INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at) VALUES
               (3, 'PROJECT', 'PR', 'CREATED', 'ER', '{T0}'), (4, 'PROJECT', 'PT', 'CREATED', 'ET', '{T0}');
             UPDATE app_meta SET scope_gen_counter = 4;
             INSERT INTO projects (id, code, name, lifecycle, health, meta_version, scope_gen, epoch, created_at, updated_at) VALUES
               ('PR', 'ARC', '归档的', 'ARCHIVED', 'UNKNOWN', 0, 3, 'ER', '{T0}', '{T0}'),
               ('PT', 'TRS', '垃圾箱里的', 'TRASHED', 'UNKNOWN', 0, 4, 'ET', '{T0}', '{T0}');
             INSERT INTO counters (project_id, name, next_value) VALUES ('PR', 'work_item', 1), ('PR', 'record', 1), ('PR', 'blocker', 1);"
        ));
    }

    /// fixture 里的 session 心跳是 T0：扫描用例先把它们刷成现在，免得一起被扫掉。
    fn fresh_fixture(&self) {
        self.exec(&format!(
            "UPDATE agent_sessions SET heartbeat_at = '{}' WHERE connection_state = 'ONLINE'",
            now_minus(0)
        ));
    }

    fn session_col(&self, project: &str, id: &str, column: &str) -> Value {
        self.scalar(&format!(
            "SELECT {column} FROM agent_sessions WHERE project_id = '{project}' AND id = '{id}'"
        ))
    }
}

// ================= begin =================

/// S-001 + S-004：op_id trim 后 1–128；同 op_id 同请求重放同一 session、不加事件；改一个字段就冲突；
/// git 探测结果变化不算请求变化。
#[test]
fn s001_s004_atomic_begin() {
    let w = world("ss-begin-atomic");
    w.refused(ErrorCode::OPERATION_ID_INVALID, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                op_id: Some("   ".into()),
                ..begin_req("claude")
            },
        )
    });
    let req = BeginRequest {
        op_id: Some(" b1 ".into()),
        ..begin_req("claude")
    };
    let first = w.begin(req.clone());
    assert_eq!(first.result["outcome"], "CREATED");
    assert_eq!(
        w.scalar("SELECT op_id FROM idempotency_receipts WHERE call_operation = 'session.recover-or-begin'"),
        "b1"
    );
    let before = w.snapshot();
    let again = w.begin(BeginRequest {
        git: Some(GitContext {
            available: true,
            branch: Some("other".into()),
            ..GitContext::default()
        }),
        ..req.clone()
    });
    assert!(again.replayed);
    assert_eq!(sid(&again), sid(&first));
    assert_eq!(again.result["sessionState"], "ONLINE");
    assert_eq!(w.snapshot(), before);
    w.refused(ErrorCode::IDEMPOTENCY_CONFLICT, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                role: Some("REVIEWER".into()),
                ..req.clone()
            },
        )
    });
    // 02 C-17：session 关闭后再重放，回执照常给原 session，但如实报 sessionState=CLOSED。
    w.exec(&format!(
        "UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'EXPLICIT_END' WHERE id = '{}'",
        sid(&first)
    ));
    let late = w.begin(req.clone());
    assert!(late.replayed);
    assert_eq!(sid(&late), sid(&first));
    assert_eq!(late.result["sessionState"], "CLOSED");
}

/// R11 A3：3.0 的 begin 按 (principal, operation, op_id) 唯一，不按项目划分。
#[test]
fn a3_begin_op_id_is_shared_across_projects() {
    let w = world("ss-begin-call");
    w.more_projects();
    w.begin(BeginRequest {
        op_id: Some("same".into()),
        ..begin_req("claude")
    });
    w.refused(ErrorCode::IDEMPOTENCY_CONFLICT, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                op_id: Some("same".into()),
                selector: ProjectSelector {
                    code: Some("ARC".into()),
                    ..ProjectSelector::default()
                },
                ..begin_req("claude")
            },
        )
    });
}

/// S-003 + 04 L-008：TRASHED 项目登记 / 累加恢复请求并报错（提交了请求，没有 session）；ARCHIVED 照常可写。
#[test]
fn s003_l008_trashed_and_archived_projects() {
    let w = world("ss-begin-trash");
    w.more_projects();
    let trashed = || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                mode: Some("quick".into()),
                selector: ProjectSelector {
                    code: Some("trs".into()),
                    ..ProjectSelector::default()
                },
                ..begin_req("claude")
            },
        )
    };
    let e = trashed().unwrap_err();
    assert_eq!(e.code, ErrorCode::PROJECT_DB_UNAVAILABLE);
    assert_eq!(e.details["retryable"], false);
    assert_eq!(e.details["recovery"]["request_count"], 1);
    let e = trashed().unwrap_err();
    assert_eq!(e.details["recovery"]["request_count"], 2);
    assert_eq!(
        w.count("SELECT count(*) FROM agent_sessions WHERE project_id = 'PT'"),
        0
    );
    assert_eq!(w.count("SELECT count(*) FROM quick_tasks"), 0);
    assert_eq!(
        w.scalar("SELECT lifecycle FROM projects WHERE id = 'PT'"),
        "TRASHED"
    );
    let r = w.begin(BeginRequest {
        selector: ProjectSelector {
            code: Some("ARC".into()),
            ..ProjectSelector::default()
        },
        ..begin_req("claude")
    });
    assert_eq!(r.result["project"]["lifecycle"], "ARCHIVED");
    // 选择器里的项目不存在 → PROJECT_NOT_FOUND；什么都没认出来 → PROJECT_REQUIRED（带下一步）。
    w.refused(ErrorCode::PROJECT_NOT_FOUND, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                selector: ProjectSelector {
                    code: Some("NOPE".into()),
                    ..ProjectSelector::default()
                },
                ..begin_req("claude")
            },
        )
    });
    let e = w.refused(ErrorCode::PROJECT_REQUIRED, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                selector: ProjectSelector::default(),
                ..begin_req("claude")
            },
        )
    });
    assert_eq!(e.details["next"]["allow_project_create"], true);
}

/// 04 L-010：精确路径 → marker → git common dir。
#[test]
fn l010_project_is_found_by_path_marker_or_common_dir() {
    let w = world("ss-begin-locate");
    w.exec(&format!(
        "INSERT INTO project_paths (id, project_id, path_key, canonical_path, git_common_dir, is_primary, last_seen_at)
         VALUES ('PP1', 'PA', 'r:\\repo', 'R:\\Repo', 'r:\\repo\\.git', 1, '{T0}')"
    ));
    for selector in [
        ProjectSelector {
            path_key: Some("r:\\repo".into()),
            ..ProjectSelector::default()
        },
        ProjectSelector {
            marker_project_id: Some("PA".into()),
            ..ProjectSelector::default()
        },
        ProjectSelector {
            git_common_dir: Some("r:\\repo\\.git".into()),
            ..ProjectSelector::default()
        },
    ] {
        let r = w.begin(BeginRequest {
            selector,
            ..begin_req("claude")
        });
        assert_eq!(r.result["project"]["code"], "ATM");
    }
    let e = w.refused(ErrorCode::PROJECT_NOT_FOUND, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                selector: ProjectSelector {
                    marker_project_id: Some("GONE".into()),
                    ..ProjectSelector::default()
                },
                ..begin_req("claude")
            },
        )
    });
    assert_eq!(e.details["diagnostic"], "MARKER_PROJECT_MISSING");

    // Only a marker for an identity ATM itself purged is safe to ignore. This is what lets a
    // previously disconnected source directory start from zero after it reappears.
    w.exec("INSERT INTO settings(key,value_json,updated_at) VALUES ('internal.purged-project.GONE','{}','2026-01-01')");
    let fresh = w.begin(BeginRequest {
        selector: ProjectSelector {
            marker_project_id: Some("GONE".into()),
            canonical_path: Some(w.dir.to_string_lossy().into_owned()),
            ..ProjectSelector::default()
        },
        title: Some("从零开始".into()),
        allow_project_create: true,
        ..BeginRequest::new("claude")
    });
    assert_ne!(fresh.result["project"]["id"], "GONE");
}

/// S-006 + S-011：resume 接回同四元组唯一的未关闭 session；两条 → AMBIGUOUS。agents 每次都 upsert。
#[test]
fn s006_s011_resume_reattaches_the_open_session() {
    let w = world("ss-resume-open");
    let a = w.begin(BeginRequest {
        resume: Some(Resume::No),
        thread_id: Some("t1".into()),
        ..begin_req("codex")
    });
    let t2 = w.begin(BeginRequest {
        resume: Some(Resume::Yes),
        thread_id: Some("t2".into()),
        ..begin_req("codex")
    });
    assert_eq!(t2.result["outcome"], "CREATED");
    let r = w.begin(BeginRequest {
        resume: Some(Resume::Yes),
        thread_id: Some("t1".into()),
        display_name: Some("Codex 新名".into()),
        ..begin_req("codex")
    });
    assert_eq!(sid(&r), sid(&a));
    assert_eq!(r.result["outcome"], "RESUMED");
    assert_eq!(
        w.scalar("SELECT type FROM events WHERE project_id = 'PA' ORDER BY seq DESC LIMIT 1"),
        "agent.resumed"
    );
    // 接回不建新的 session，也就不 upsert agents；新建时才覆盖 display_name。
    w.begin(BeginRequest {
        resume: Some(Resume::No),
        thread_id: Some("t1".into()),
        display_name: Some("Codex 新名".into()),
        ..begin_req("codex")
    });
    assert_eq!(
        w.scalar("SELECT display_name FROM agents WHERE project_id = 'PA' AND id = 'codex'"),
        "Codex 新名"
    );
    let e = w.refused(ErrorCode::SESSION_SUCCESSOR_AMBIGUOUS, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                resume: Some(Resume::Yes),
                thread_id: Some("t1".into()),
                ..begin_req("codex")
            },
        )
    });
    assert_eq!(e.details["candidates"].as_array().unwrap().len(), 2);
}

/// S-007 + S-013 + S-016 + R4′：paused 留交接；resume 新建 session 接它并确认交接；只确认本线程的来源。
#[test]
fn s007_s013_s016_resume_through_a_pending_handoff() {
    let w = world("ss-resume-handoff");
    let a = sid(&w.begin(BeginRequest {
        resume: Some(Resume::No),
        thread_id: Some("A".into()),
        ..begin_req("codex")
    }));
    let b = sid(&w.begin(BeginRequest {
        resume: Some(Resume::No),
        thread_id: Some("B".into()),
        ..begin_req("codex")
    }));
    let k1 = w.task("一");
    let k2 = w.task("二");
    w.patch_as(&agent(), Some(&a), vec![p(&k1, Operation::Start)])
        .unwrap();
    w.patch_as(&agent(), Some(&b), vec![p(&k2, Operation::Start)])
        .unwrap();
    // S-013：paused + release_claims=false → 交接写入、领取保留。
    let r = w.end_as(&a, end(Outcome::Paused, false)).unwrap();
    assert_eq!(r.result["handoffs"], 1);
    assert_eq!(w.col(&k1, "claimed_by_session_id"), a.as_str());
    assert!(w.col(&k1, "last_session_closed_at").is_string());
    w.end_as(&b, end(Outcome::Paused, false)).unwrap();
    let n = w.begin(BeginRequest {
        resume: Some(Resume::Yes),
        thread_id: Some("A".into()),
        ..begin_req("codex")
    });
    assert_eq!(n.result["outcome"], "SUCCESSOR");
    assert_eq!(n.result["predecessorSessionId"], a.as_str());
    assert_eq!(n.result["acknowledgedHandoffs"], 1);
    let new = sid(&n);
    assert_eq!(
        w.scalar(&format!(
            "SELECT to_session_id FROM handoffs WHERE from_session_id = '{a}'"
        )),
        new.as_str()
    );
    // 线程 B 的交接不被确认。
    assert_eq!(
        w.scalar(&format!(
            "SELECT to_session_id FROM handoffs WHERE from_session_id = '{b}'"
        )),
        Value::Null
    );
    // R2：领取属于 lineage，新 session 直接写它（不需要 takeover），领取随之转移。
    w.patch_as(&agent(), Some(&new), vec![p(&k1, Operation::Verify)])
        .unwrap();
    assert_eq!(w.col(&k1, "claimed_by_session_id"), new.as_str());
}

/// S-007 反例：两个同四元组的待确认交接来源 → AMBIGUOUS(pending_handoff)，交接都不确认。
#[test]
fn s007_two_handoff_sources_are_ambiguous() {
    let w = world("ss-resume-two");
    for title in ["一", "二"] {
        let s = sid(&w.begin(BeginRequest {
            resume: Some(Resume::No),
            ..begin_req("codex")
        }));
        let k = w.task(title);
        w.patch_as(&agent(), Some(&s), vec![p(&k, Operation::Start)])
            .unwrap();
        w.end_as(&s, end(Outcome::Paused, false)).unwrap();
    }
    let e = w.refused(ErrorCode::SESSION_SUCCESSOR_AMBIGUOUS, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                resume: Some(Resume::Yes),
                ..begin_req("codex")
            },
        )
    });
    assert_eq!(e.details["pending_handoff"], true);
}

/// S-008、S-009、00 02 C-07、C-14 / R3：指名 predecessor 的判定表。
#[test]
fn s008_s009_c07_named_predecessor() {
    let w = world("ss-named");
    let open = sid(&w.begin(BeginRequest {
        resume: Some(Resume::No),
        thread_id: Some("t".into()),
        ..begin_req("codex")
    }));
    // ONLINE 且四元组全等 → 接回同一条。
    let r = w.begin(BeginRequest {
        resume: Some(Resume::Yes),
        thread_id: Some("t".into()),
        predecessor_session_id: Some(open.clone()),
        ..begin_req("codex")
    });
    assert_eq!(sid(&r), open);
    // 请求 role 不同 → IDENTITY_MISMATCH，原 session 不变。
    w.refused(ErrorCode::SESSION_SUCCESSOR_IDENTITY_MISMATCH, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                resume: Some(Resume::Yes),
                role: Some("REVIEWER".into()),
                thread_id: Some("t".into()),
                predecessor_session_id: Some(open.clone()),
                ..begin_req("codex")
            },
        )
    });
    w.refused(ErrorCode::SESSION_SUCCESSOR_AGENT_MISMATCH, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                resume: Some(Resume::Yes),
                predecessor_session_id: Some(open.clone()),
                ..begin_req("claude")
            },
        )
    });
    w.refused(ErrorCode::SESSION_NOT_FOUND, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                resume: Some(Resume::Yes),
                predecessor_session_id: Some("NOPE".into()),
                ..begin_req("codex")
            },
        )
    });
    // 正常结束、没有交接：照样开出后继（SESSION_CLOSED 的 fix 就是这次 begin，不再拒一次）。
    w.end_as(&open, end(Outcome::Completed, true)).unwrap();
    let after = w.begin(BeginRequest {
        resume: Some(Resume::Yes),
        predecessor_session_id: Some(open.clone()),
        ..begin_req("codex")
    });
    assert_eq!(after.result["outcome"], "SUCCESSOR");
    assert_eq!(after.result["predecessorSessionId"], open.as_str());
    assert_ne!(sid(&after), open);
    assert_eq!(after.result["acknowledgedHandoffs"], 0);
    // C-07：retired 的 predecessor，只校验 agent 与 role；cwd 与线程可以不同。
    let retired = sid(&w.begin(BeginRequest {
        resume: Some(Resume::No),
        thread_id: Some("old".into()),
        ..begin_req("codex")
    }));
    w.end_as(&retired, end(Outcome::Retired, true)).unwrap();
    assert_eq!(
        w.session_col("PA", &retired, "retirement_reason"),
        "context rotation"
    );
    assert_eq!(
        w.session_col("PA", &retired, "close_reason"),
        "EXPLICIT_RETIRE"
    );
    w.refused(ErrorCode::SESSION_SUCCESSOR_IDENTITY_MISMATCH, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                resume: Some(Resume::Yes),
                role: Some("REVIEWER".into()),
                predecessor_session_id: Some(retired.clone()),
                ..begin_req("codex")
            },
        )
    });
    let n = w.begin(BeginRequest {
        resume: Some(Resume::Yes),
        cwd: Some("R:/elsewhere".into()),
        thread_id: Some("new".into()),
        predecessor_session_id: Some(retired.clone()),
        ..begin_req("codex")
    });
    assert_eq!(n.result["predecessorSessionId"], retired.as_str());
    // C-14 + R3：非 resume 指名 predecessor 也要同 agent、同 role。
    w.refused(ErrorCode::SESSION_SUCCESSOR_IDENTITY_MISMATCH, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                resume: Some(Resume::No),
                role: Some("SUBAGENT".into()),
                predecessor_session_id: Some(retired.clone()),
                ..begin_req("codex")
            },
        )
    });
}

/// S-010：不带 resume 的 begin 总是新建，不确认任何交接。
#[test]
fn s010_plain_begin_acknowledges_nothing() {
    let w = world("ss-plain");
    let a = sid(&w.begin(BeginRequest {
        resume: Some(Resume::No),
        ..begin_req("codex")
    }));
    let k = w.task("一");
    w.patch_as(&agent(), Some(&a), vec![p(&k, Operation::Start)])
        .unwrap();
    w.end_as(&a, end(Outcome::Paused, false)).unwrap();
    let r = w.begin(BeginRequest {
        resume: Some(Resume::No),
        ..begin_req("codex")
    });
    assert_eq!(r.result["outcome"], "CREATED");
    assert_eq!(
        w.count("SELECT count(*) FROM handoffs WHERE to_session_id IS NULL"),
        1
    );
}

/// R11 P1-3：resume 默认 auto，只接续客户端已退出 / 心跳超时 / 带交接关闭的 session；永远不接回 ONLINE；
/// 多个候选不阻塞，列出来。
#[test]
fn p1_3_auto_resume() {
    let w = world("ss-auto");
    w.fresh_fixture();
    let done = sid(&w.begin(BeginRequest {
        resume: Some(Resume::No),
        ..begin_req("codex")
    }));
    w.end_as(&done, end(Outcome::Completed, true)).unwrap();
    let first = w
        .svc
        .begin(&agent_in("pid:dead"), begin_req("codex"))
        .unwrap();
    // 正常结束、没有交接的 done 不是候选。
    assert_eq!(first.result["outcome"], "CREATED");
    let a = sid(&first);
    // 客户端还在：不接回它。
    let r = w.begin(begin_req("codex"));
    assert_eq!(r.result["outcome"], "CREATED");
    assert_eq!(r.result["predecessorSessionId"], Value::Null);
    let other = sid(&r);
    // 客户端退出 → 扫描关闭（CLIENT_EXITED）→ 下一次 begin 自动接上它。
    let alive = |id: &str| (id == "pid:dead").then_some(false);
    let report = w
        .svc
        .sweep_sessions(&system(), SweepPolicy::default(), &alive)
        .unwrap();
    assert_eq!(
        report.closed,
        vec![("PA".into(), a.clone(), "CLIENT_EXITED".into())]
    );
    let n = w.begin(begin_req("codex"));
    assert_eq!(n.result["outcome"], "SUCCESSOR");
    assert_eq!(n.result["predecessorSessionId"], a.as_str());
    // 已经被接续过的不再是候选；两个都还领着任务时新建并列出。
    for (s, title) in [(&other, "甲"), (&sid(&n), "乙")] {
        w.hold(s, title);
        w.drop_dead(s);
    }
    let m = w.begin(begin_req("codex"));
    assert_eq!(m.result["outcome"], "CREATED");
    let listed = m.result["resumeCandidates"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    // ATM-T-1210：每个候选带接它要传的参数、最后活动时间，以及它领着的任务；不超过 3 个时不报总数。
    for c in listed {
        assert!(c["predecessor_session_id"].is_string(), "{c}");
        assert!(c["lastSeenAt"].is_string(), "{c}");
        assert!(c["task"].is_string(), "{c}");
        assert!(c.get("next").is_none(), "{c}");
    }
    assert!(m.result.get("resumeCandidateCount").is_none());
    // 再造到 8 个：只列最近 3 个，另报精确总数，不是查询上限截出来的数（peer r1 P2-03）。
    let long = "很长的标题".repeat(10);
    let mut last = String::new();
    for _ in 0..6 {
        let s = w.fresh_session();
        last = w.hold(&s, &long);
        w.drop_dead(&s);
    }
    let r = w.begin(begin_req("codex"));
    let listed = r.result["resumeCandidates"].as_array().unwrap();
    assert_eq!(listed.len(), 3, "{:?}", r.result);
    assert_eq!(r.result["resumeCandidateCount"], 8, "{:?}", r.result);
    assert_eq!(listed[0]["task"], json!(last), "{:?}", r.result);
    assert_eq!(
        listed[0]["taskTitle"],
        json!("很长的标题".repeat(6)),
        "标题截到 30 个字：{:?}",
        r.result
    );
    // 照候选里的参数就能接上。
    let chosen = &listed[0]["predecessor_session_id"];
    let n = w.begin(BeginRequest {
        predecessor_session_id: Some(chosen.as_str().unwrap().into()),
        ..begin_req("codex")
    });
    assert_eq!(n.result["outcome"], "SUCCESSOR");
    assert_eq!(&n.result["predecessorSessionId"], chosen);
}

/// AGENT-3：早已结束、什么都没留下的会话再多也不挡路——唯一写了交接的那个自动接上，交接送到，next 还在。
#[test]
fn auto_resume_takes_the_only_handoff_among_dead_sessions() {
    let w = world("ss-auto-handoff");
    w.fresh_fixture();
    for _ in 0..3 {
        let s = w.fresh_session();
        w.drop_dead(&s);
    }
    let left = w.fresh_session();
    let k = w.hold(&left, "干了一半的");
    w.end_as(&left, end(Outcome::Paused, true)).unwrap();
    let ready = w.task("还没开工的");
    let r = w.begin(begin_req("codex"));
    assert_eq!(r.result["outcome"], "SUCCESSOR", "{:?}", r.result);
    assert_eq!(r.result["predecessorSessionId"], left.as_str());
    assert_eq!(r.result["acknowledgedHandoffs"], 1);
    assert!(r.result.get("resumeCandidates").is_none());
    let b = w
        .svc
        .begin_brief(&agent(), &r, BeginBrief::Full, 1200)
        .unwrap();
    assert_eq!(b["handoff"]["nextAction"], "接着做", "{b}");
    assert_eq!(b["next"], json!(["接着做", k, ready]), "{b}");
    // 一条产物都没有时不占位，也就不会成为第一个被裁掉的分节。
    assert!(b.get("artifacts").is_none(), "{b}");

    // 交接接走之后，剩下的都是什么都没留下的：正常新建，一个也不列。
    w.end_as(&sid(&r), end(Outcome::Retired, true)).unwrap();
    let k2 = w.begin(begin_req("codex"));
    assert_eq!(k2.result["outcome"], "CREATED", "{:?}", k2.result);
    assert!(k2.result.get("resumeCandidates").is_none());
}

/// 评审 1317 r1 R1-1：一条连接上有好几个对话（Codex、Claude 桌面版）。甲闲置到超时，乙来开工：不接走甲的会话，
/// 甲回来带旧 session 照样写、照样收尾，两边不共用一个会话。
#[test]
fn a_conversation_on_a_shared_connection_never_takes_an_idle_ones_session() {
    const DESKTOP: &str = "1:2@local-agent-mode-app";
    // 甲的连接、甲怎么关的、乙的连接。甲的进程都还活着，或者（桌面版重启过）对话还在。
    for (i, (first, reason, second)) in [
        // 同一条连接上的两个对话。
        (DESKTOP, "HEARTBEAT_TIMEOUT", DESKTOP),
        (DESKTOP, "CLIENT_EXITED", DESKTOP),
        // agent 同名、一次只有一个对话的客户端。
        (DESKTOP, "HEARTBEAT_TIMEOUT", "3:4@claude-code"),
        // 两个窗口各开一个 Claude Code，前一个闲置（评审 r3 R3-1）。
        ("1:2@claude-code", "HEARTBEAT_TIMEOUT", "3:4@claude-code"),
        // 两边都没有连接身份（直连 HTTP）：分不出是不是同一个（评审 r4 R4-1）。
        ("", "HEARTBEAT_TIMEOUT", ""),
    ]
    .into_iter()
    .enumerate()
    {
        let w = world(&format!("ss-shared-{i}"));
        let w = World {
            svc: w
                .svc
                .with_liveness(std::sync::Arc::new(|_: &str| Some(true))),
            ..w
        };
        w.fresh_fixture();
        let client = |name: &str| match name {
            "" => agent(),
            _ => agent_in(name),
        };
        let shared = client(first);
        let begin_as = |name: &str| {
            let req = BeginRequest {
                single_conversation: name.ends_with("@claude-code"),
                ..begin_req("codex")
            };
            w.svc.begin(&client(name), req).unwrap()
        };
        let a = sid(&begin_as(first));
        let begin = || begin_as(second);
        let k = w.hold(&a, "甲做到一半的");
        w.drop_dead(&a);
        w.exec(&format!(
            "UPDATE agent_sessions SET close_reason = '{reason}' WHERE id = '{a}'"
        ));
        let b = begin();
        assert_eq!(b.result["outcome"], "CREATED", "{:?}", b.result);
        assert_eq!(b.result["predecessorSessionId"], Value::Null);
        // 甲还领着的那条列出来，要接就指名。
        assert_eq!(
            b.result["resumeCandidates"][0]["predecessor_session_id"],
            a.as_str()
        );
        let wrote = w
            .svc
            .patch_work_items(&shared, &w.target(Some(&a)), vec![p(&k, Operation::Verify)])
            .unwrap();
        let mine = wrote.result["session"].as_str().map(str::to_owned);
        assert_ne!(mine.as_deref(), Some(sid(&b).as_str()));
        let holder = w.scalar(
            "SELECT predecessor_session_id FROM agent_sessions WHERE id =
               (SELECT claimed_by_session_id FROM work_items WHERE title = '甲做到一半的')",
        );
        assert_eq!(holder, a.as_str(), "claim stays in the first line");
        w.svc
            .end_session(&shared, &w.target(Some(&a)), end(Outcome::Paused, true))
            .unwrap();
        // 甲收了尾，乙的会话还开着。
        assert_eq!(
            w.scalar(&format!(
                "SELECT connection_state FROM agent_sessions WHERE id = '{}'",
                sid(&b)
            )),
            "ONLINE"
        );
    }
}

/// 评审 r4 R4-2：乙接续了甲、还没写过甲的任务就退出，领取仍记在甲名下；同时丙留了交接。两条线都没做完：都列出来，
/// 不因为看不到乙而自动接走丙、确认它的交接。
#[test]
fn a_claim_still_in_the_predecessors_name_keeps_its_line_listed() {
    let w = world("ss-line-holds");
    w.fresh_fixture();
    let a = w.fresh_session();
    let first = w.hold(&a, "甲的任务");
    w.drop_dead(&a);
    let b = sid(&w.begin(BeginRequest {
        predecessor_session_id: Some(a.clone()),
        ..begin_req("codex")
    }));
    let c = w.fresh_session();
    let second = w.hold(&c, "丙的任务");
    w.end_as(&c, end(Outcome::Paused, true)).unwrap();
    w.drop_dead(&b);
    let r = w.begin(begin_req("codex"));
    assert_eq!(r.result["outcome"], "CREATED", "{:?}", r.result);
    assert_eq!(r.result["acknowledgedHandoffs"], 0);
    // 同一毫秒建的两个会话先后不定，不比次序。
    let listed: std::collections::BTreeSet<(&str, &str)> = r.result["resumeCandidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["predecessor_session_id"].as_str().unwrap(),
                c["task"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [(c.as_str(), second.as_str()), (b.as_str(), first.as_str())].into()
    );
}

/// 闲置超时之后窗口关掉了，第二天再开一个：旧的那个进程确实不在了，照样自动接上，领取跟着过来。
#[test]
fn a_timed_out_session_is_resumed_once_its_client_is_gone() {
    let w = world("ss-timed-out-gone");
    let w = World {
        svc: w
            .svc
            .with_liveness(std::sync::Arc::new(|id: &str| Some(id.starts_with("3:")))),
        ..w
    };
    w.fresh_fixture();
    let begin = |client: &str| {
        let req = BeginRequest {
            single_conversation: true,
            ..begin_req("codex")
        };
        w.svc.begin(&agent_in(client), req).unwrap()
    };
    let old = sid(&begin("1:2@claude-code"));
    w.hold(&old, "昨天的");
    w.drop_dead(&old);
    let r = begin("3:4@claude-code");
    assert_eq!(r.result["outcome"], "SUCCESSOR", "{:?}", r.result);
    assert_eq!(r.result["predecessorSessionId"], old.as_str());
}

/// AGENT-3：唯一留着东西的会话只是还领着任务、没写交接——它的客户端可能还会回来，只列出来，不自动接续。
#[test]
fn auto_resume_lists_a_lone_holder_without_taking_it() {
    let w = world("ss-auto-holder");
    w.fresh_fixture();
    for _ in 0..2 {
        let s = w.fresh_session();
        w.drop_dead(&s);
    }
    let holder = w.fresh_session();
    let k = w.hold(&holder, "还领着的");
    w.drop_dead(&holder);
    let r = w.begin(begin_req("codex"));
    assert_eq!(r.result["outcome"], "CREATED", "{:?}", r.result);
    assert_eq!(r.result["predecessorSessionId"], Value::Null);
    let listed = r.result["resumeCandidates"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{:?}", r.result);
    assert_eq!(listed[0]["predecessor_session_id"], holder.as_str());
    assert_eq!(listed[0]["task"], k.as_str());
    // 任务做完了，它就没留下什么：不再列。
    w.exec(&format!(
        "UPDATE work_items SET status = 'DONE', phase = 'DONE' WHERE claimed_by_session_id = '{holder}'"
    ));
    let r = w.begin(begin_req("codex"));
    assert_eq!(r.result["outcome"], "CREATED", "{:?}", r.result);
    assert!(r.result.get("resumeCandidates").is_none());
}

/// 00 C-08「超时阈值沿用 2.0」：扫描读存着的 `recovery.sessionTimeoutMinutes`，读法与 2.x 一样
/// （`Math.min(1440, Math.max(1, Number(value ?? 5)))`：2.x 原样转来的字符串照样认、不取整、越界夹取；
/// 不是数时退回默认 5）。反例：没存这个设置时 10 分钟没心跳就关；存了 30 分钟就不关。
#[test]
fn c08_the_sweep_uses_the_stored_timeout_read_like_2_x() {
    let w = world("ss-timeout");
    let s = sid(&w.begin(BeginRequest {
        resume: Some(Resume::No),
        ..begin_req("codex")
    }));
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let ago = atm_domain::time::Timestamp::from_millis(now_ms - 10 * 60_000).to_string();
    w.exec(&format!(
        "UPDATE agent_sessions SET heartbeat_at = '{ago}', updated_at = '{ago}', client_identity = NULL WHERE id = '{s}'"
    ));
    let store = |json: &str| {
        w.exec(&format!(
            "INSERT INTO settings (key, value_json, version, updated_at)
             VALUES ('recovery.sessionTimeoutMinutes', '{json}', 1, '2026-01-01T00:00:00.000Z')
             ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json"
        ))
    };
    let timeout = || w.svc.stored_sweep_policy().unwrap().timeout_ms;
    assert_eq!(timeout(), 5 * 60_000);
    for (json, ms) in [
        (r#""30""#, 30 * 60_000),
        (r#""12.5""#, 750_000),
        ("12.5", 750_000),
        (r#""abc""#, 5 * 60_000),
        ("null", 5 * 60_000),
        ("0", 60_000),
        (r#""""#, 60_000),
        ("true", 60_000),
        ("5000", 1440 * 60_000),
        (r#""Infinity""#, 1440 * 60_000),
    ] {
        store(json);
        assert_eq!(timeout(), ms, "{json}");
    }
    let unknown = |_: &str| None;
    store(r#""30""#);
    let report = w
        .svc
        .sweep_sessions(&system(), w.svc.stored_sweep_policy().unwrap(), &unknown)
        .unwrap();
    // 夹具里别的 session 心跳早就旧了，只看这一个。
    assert!(!report.closed.iter().any(|c| c.1 == s), "{report:?}");
    w.exec("DELETE FROM settings WHERE key = 'recovery.sessionTimeoutMinutes'");
    let report = w
        .svc
        .sweep_sessions(&system(), w.svc.stored_sweep_policy().unwrap(), &unknown)
        .unwrap();
    assert!(
        report
            .closed
            .contains(&("PA".into(), s.clone(), "HEARTBEAT_TIMEOUT".into())),
        "{report:?}"
    );
}

/// R11 P1-3 第 2 条「客户端进程一退出就关闭」：不等周期扫描，begin 自己把客户端已经退出的同 agent / role / cwd
/// ONLINE session 按 CLIENT_EXITED 关掉，于是 auto resume 立即接上它（Agent 崩溃后马上重启，U-2 W8）。
/// 客户端还活着的、探测说不清的（`None`）、别的 cwd 的、resume:false 的，都不动。
#[test]
fn p1_3_a_crashed_client_is_closed_and_resumed_at_begin() {
    let w = world("ss-crash");
    let w = World {
        svc: w.svc.with_liveness(std::sync::Arc::new(|id: &str| {
            if id.starts_with("pid:dead") {
                Some(false)
            } else if id.starts_with("pid:live") {
                Some(true)
            } else {
                None
            }
        })),
        ..w
    };
    w.fresh_fixture();
    let at = |cwd: &str| BeginRequest {
        cwd: Some(cwd.into()),
        single_conversation: true,
        ..begin_req("codex")
    };
    let crashed = sid(&w.svc.begin(&agent_in("pid:dead-1"), at("D:/repo")).unwrap());
    let alive = sid(&w.svc.begin(&agent_in("pid:live-1"), at("D:/live")).unwrap());
    let unknown = sid(&w
        .svc
        .begin(&agent_in("pid:unknown-1"), at("D:/unknown"))
        .unwrap());
    let elsewhere = sid(&w
        .svc
        .begin(&agent_in("pid:dead-2"), at("D:/other"))
        .unwrap());

    // resume:false 不碰别人：崩溃的那个还是 ONLINE。
    let no = w
        .svc
        .begin(
            &agent_in("pid:live-9"),
            BeginRequest {
                resume: Some(Resume::No),
                ..at("D:/repo")
            },
        )
        .unwrap();
    assert_eq!(no.result["outcome"], "CREATED");
    let state = |id: &str| {
        w.scalar(&format!("SELECT connection_state || ':' || COALESCE(close_reason, '') FROM agent_sessions WHERE id = '{id}'"))
    };
    assert_eq!(state(&crashed), "ONLINE:");

    // 新进程在同一个 cwd begin：崩溃的就地关闭并被接上。
    let n = w.svc.begin(&agent_in("pid:live-2"), at("D:/repo")).unwrap();
    assert_eq!(n.result["outcome"], "SUCCESSOR", "{}", n.result);
    assert_eq!(n.result["predecessorSessionId"], crashed.as_str());
    assert_eq!(state(&crashed), "CLOSED:CLIENT_EXITED");
    // 别的 cwd 下客户端也退出了的那个不在这次 begin 的范围里，留给扫描。
    assert_eq!(state(&elsewhere), "ONLINE:");

    // 客户端还活着、探测说不清：都不关、不接回。
    for (cwd, id) in [("D:/live", &alive), ("D:/unknown", &unknown)] {
        let r = w.svc.begin(&agent_in("pid:live-3"), at(cwd)).unwrap();
        assert_eq!(r.result["outcome"], "CREATED", "{cwd}");
        assert_eq!(state(id), "ONLINE:", "{cwd}");
    }
}

/// R11 A1：白名单客户端的同一连接组再 begin → 同一个 PRIMARY（CURRENT）；resume:false 新建；
/// 非白名单不接回；REVIEWER 不替换 PRIMARY。
#[test]
fn a1_single_conversation_reattach() {
    let w = world("ss-a1");
    let p = agent_in("pid:1");
    let wl = BeginRequest {
        single_conversation: true,
        ..begin_req("claude")
    };
    let first = sid(&w.svc.begin(&p, wl.clone()).unwrap());
    let elsewhere = w.svc.begin(&agent_in("pid:2"), wl.clone()).unwrap();
    assert_eq!(elsewhere.result["outcome"], "CREATED");
    let again = w.svc.begin(&p, wl.clone()).unwrap();
    assert_eq!(again.result["outcome"], "CURRENT");
    assert_eq!(sid(&again), first);
    let reviewer = w
        .svc
        .begin(
            &p,
            BeginRequest {
                role: Some("REVIEWER".into()),
                ..wl.clone()
            },
        )
        .unwrap();
    assert_ne!(sid(&reviewer), first);
    let fresh = w
        .svc
        .begin(
            &p,
            BeginRequest {
                resume: Some(Resume::No),
                ..wl.clone()
            },
        )
        .unwrap();
    assert_ne!(sid(&fresh), first);
    // 同一连接组的非白名单客户端（同一进程里的第二个对话）、另一个连接组：都不拿到第一个对话的 session。
    for (principal, single) in [(agent_in("pid:1"), false), (agent_in("pid:3"), true)] {
        let r = w
            .svc
            .begin(
                &principal,
                BeginRequest {
                    single_conversation: single,
                    ..begin_req("claude")
                },
            )
            .unwrap();
        assert_eq!(r.result["outcome"], "CREATED");
    }
    let other = w
        .svc
        .begin(
            &agent_in("pid:2"),
            BeginRequest {
                single_conversation: false,
                ..begin_req("claude")
            },
        )
        .unwrap();
    assert_eq!(other.result["outcome"], "CREATED");
}

// ================= 超时扫描 =================

/// S-012 + 00 02 C-08 + R11 P1-3：只扫 ACTIVE；无身份按 5 分钟；客户端存活按 120 分钟兜底；不释放领取。
#[test]
fn s012_c08_p1_3_sweep() {
    let w = world("ss-sweep");
    w.more_projects();
    w.fresh_fixture();
    let stale = sid(&w.begin(begin_req("codex")));
    let fresh = sid(&w.begin(BeginRequest {
        resume: Some(Resume::No),
        ..begin_req("codex")
    }));
    let alive = sid(&w
        .svc
        .begin(&agent_in("pid:alive"), begin_req("claude"))
        .unwrap());
    let archived = sid(&w.begin(BeginRequest {
        selector: ProjectSelector {
            code: Some("ARC".into()),
            ..ProjectSelector::default()
        },
        ..begin_req("codex")
    }));
    let k = w.task("一");
    w.patch_as(&agent(), Some(&stale), vec![p(&k, Operation::Start)])
        .unwrap();
    w.exec(&format!(
        "UPDATE agent_sessions SET heartbeat_at = '{}' WHERE id IN ('{stale}', '{alive}', '{archived}');
         UPDATE agent_sessions SET heartbeat_at = '{}' WHERE id = '{fresh}';",
        now_minus(6),
        now_minus(4)
    ));
    let liveness = |id: &str| (id == "pid:alive").then_some(true);
    let report = w
        .svc
        .sweep_sessions(&system(), SweepPolicy::default(), &liveness)
        .unwrap();
    assert_eq!(
        report.closed,
        vec![("PA".into(), stale.clone(), "HEARTBEAT_TIMEOUT".into())]
    );
    assert_eq!(w.session_col("PA", &stale, "connection_state"), "CLOSED");
    assert_eq!(
        w.col(&k, "claimed_by_session_id"),
        stale.as_str(),
        "claim kept"
    );
    assert!(w.col(&k, "last_session_closed_at").is_string());
    assert_eq!(
        w.scalar("SELECT actor_type || ':' || type FROM events WHERE project_id = 'PA' ORDER BY seq DESC LIMIT 1"),
        "SYSTEM:agent.recovered_stale"
    );
    // 存活的客户端到 120 分钟才算超时。
    w.exec(&format!(
        "UPDATE agent_sessions SET heartbeat_at = '{}' WHERE id = '{alive}'",
        now_minus(121)
    ));
    let report = w
        .svc
        .sweep_sessions(&system(), SweepPolicy::default(), &liveness)
        .unwrap();
    assert_eq!(
        report.closed,
        vec![("PA".into(), alive, "HEARTBEAT_TIMEOUT".into())]
    );
    assert_eq!(w.session_col("PR", &archived, "connection_state"), "ONLINE");
    // 能力：Agent 不能跑扫描。
    w.refused(ErrorCode::PRINCIPAL_CAPABILITY_DENIED, || {
        w.svc
            .sweep_sessions(&agent(), SweepPolicy::default(), &liveness)
            .map(|_| unreachable!())
    });
}

// ================= end 与强制关闭 =================

/// S-014 + 00 02 C-06：只把 CLAIMED 变回 READY 并清 assignee；IN_PROGRESS 保留状态、清领取。
#[test]
fn s014_c06_end_releases_claims() {
    let w = world("ss-end-release");
    let s = sid(&w.begin(begin_req("codex")));
    let claimed = w.task("占住");
    let started = w.task("开工");
    w.patch_as(
        &agent(),
        Some(&s),
        vec![p(&claimed, Operation::Claim), p(&started, Operation::Start)],
    )
    .unwrap();
    let v = w.version(&claimed);
    // completed 会被 UNFINISHED_CLAIMS 拦下（见下一个用例）；error 收尾照旧释放。
    let r = w.end_as(&s, end(Outcome::Error, true)).unwrap();
    assert_eq!(r.result["handoffs"], 0);
    assert_eq!(
        r.result["releasedItems"],
        json!([{ "key": claimed, "version": v + 1, "status": "READY" },
               { "key": started, "version": w.version(&started), "status": "IN_PROGRESS" }])
    );
    assert_eq!(w.col(&claimed, "status"), "READY");
    assert_eq!(w.col(&claimed, "assignee_agent_id"), Value::Null);
    assert_eq!(w.col(&started, "status"), "IN_PROGRESS");
    assert_eq!(w.col(&started, "assignee_agent_id"), "codex");
    assert_eq!(w.col(&started, "claimed_by_session_id"), Value::Null);
    assert_eq!(w.session_col("PA", &s, "close_reason"), "EXPLICIT_END");
    assert_eq!(
        w.scalar("SELECT payload_json FROM events WHERE project_id = 'PA' AND type = 'agent.left'"),
        "{\"outcome\":\"error\",\"summary\":\"收工\",\"next\":[\"接着做\"]}"
    );
}

/// ATM-T-1191：说 completed 却还攥着在做的任务，整次 end 拒绝且零写入；BLOCKED / WAITING_* 是交代过的去向，不拦；
/// lineage 祖先领着的也算；收拾干净后照常结束。
#[test]
fn completed_end_refuses_to_leave_work_in_flight() {
    let w = world("ss-end-unfinished");
    let s = sid(&w.begin(begin_req("codex")));
    let doing = w.task("在做");
    let checking = w.task("在验");
    let stuck = w.task("卡住");
    let held = w.task("只占住");
    w.patch_as(
        &agent(),
        Some(&s),
        vec![
            p(&held, Operation::Claim),
            p(&doing, Operation::Start),
            p(&checking, Operation::Start),
            p(&checking, Operation::Verify),
            p(&stuck, Operation::Start),
            block(&stuck, "等上游"),
        ],
    )
    .unwrap();
    let seq = w.scalar("SELECT COUNT(*) FROM events WHERE project_id = 'PA'");
    let e = w.end_as(&s, end(Outcome::Completed, true)).unwrap_err();
    assert_eq!(e.code, ErrorCode::UNFINISHED_CLAIMS);
    assert_eq!(
        e.details["items"],
        json!([{ "task_key": doing, "status": "IN_PROGRESS", "version": w.version(&doing) },
               { "task_key": checking, "status": "VERIFYING", "version": w.version(&checking) }])
    );
    assert_eq!(w.session_col("PA", &s, "connection_state"), "ONLINE");
    assert_eq!(w.col(&doing, "claimed_by_session_id"), s.as_str());
    assert_eq!(
        w.scalar("SELECT COUNT(*) FROM events WHERE project_id = 'PA'"),
        seq
    );
    // 做完一个、另一个转成受阻：都有了去向，completed 照常结束。
    w.patch_as(
        &agent(),
        Some(&s),
        vec![
            p(&doing, Operation::Complete),
            block(&checking, "等用户验收"),
        ],
    )
    .unwrap();
    // 只占住没开工的 CLAIMED 不拦：释放时退回 READY。
    let r = w.end_as(&s, end(Outcome::Completed, true)).unwrap();
    assert_eq!(
        r.result["releasedItems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["status"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["BLOCKED", "BLOCKED", "READY"]
    );
    // lineage：S1 领着在做的任务，接班的 S2 说 completed 也一样被拦。
    let inherited = w.task("祖先在做");
    w.s1(p(&inherited, Operation::Start)).unwrap();
    let e = w.end_as("S2", end(Outcome::Completed, true)).unwrap_err();
    assert_eq!(e.code, ErrorCode::UNFINISHED_CLAIMS);
    assert_eq!(e.details["items"][0]["task_key"], inherited.as_str());
    // 其他 outcome 不拦。
    w.end_as("S2", end(Outcome::Paused, true)).unwrap();
}

/// S-018 + S-036：关闭的 session 不能写新请求（SESSION_CLOSED，零写入），但成功过的请求仍然 REPLAY。
#[test]
fn s018_s036_closed_sessions_replay_but_do_not_write() {
    let w = world("ss-closed");
    let s = sid(&w.begin(begin_req("codex")));
    let t = Target::new("PA", Some(&s), "rec-1");
    let req = RecordRequest::new("FACT", "事实", "摘要");
    let first = w.svc.create_record(&agent(), &t, req.clone()).unwrap();
    w.end_as(&s, end(Outcome::Completed, true)).unwrap();
    let again = w.svc.create_record(&agent(), &t, req).unwrap();
    assert!(again.replayed);
    assert_eq!(again.result, first.result);
    let e = w.refused(ErrorCode::SESSION_CLOSED, || w.record_as(&s, "新的"));
    assert_eq!(e.details["next"]["predecessor_session_id"], s.as_str());
    // S-036 反例：先查幂等，所以已关闭 session 上同 op_id 换内容是 IDEMPOTENCY_CONFLICT，不是 SESSION_CLOSED。
    w.refused(ErrorCode::IDEMPOTENCY_CONFLICT, || {
        w.svc.create_record(
            &agent(),
            &t,
            RecordRequest::new("FACT", "事实", "改过的摘要"),
        )
    });
}

/// S-035：服务写出的事件带请求的 op_id；不带 op_id 的普通 begin 写的 agent.joined 没有 op_id。
#[test]
fn s035_events_carry_the_request_op_id() {
    let w = world("ss-s035");
    let k = w.task("一");
    w.svc
        .patch_work_items(
            &agent(),
            &Target::new("PA", Some("S1"), "op-claim"),
            vec![p(&k, Operation::Claim)],
        )
        .unwrap();
    assert_eq!(
        w.scalar("SELECT op_id FROM events WHERE project_id = 'PA' AND type = 'work.claimed'"),
        "op-claim"
    );
    let s = sid(&w.begin(begin_req("codex")));
    assert_eq!(
        w.scalar(&format!(
            "SELECT op_id FROM events WHERE project_id = 'PA' AND type = 'agent.joined' AND session_id = '{s}'"
        )),
        Value::Null
    );
}

/// S-019 + S-020：心跳超时后用旧 id 写入 → 同事务新建 successor（REBOUND）；再写一次接到同一个 successor；
/// 写入失败时 successor 不留下。
#[test]
fn s019_s020_rebind_on_heartbeat_timeout() {
    let w = world("ss-rebind");
    // 旧 session 带着一个客户端身份：无连接身份的写入建出的后继不能继承它（见文末）。
    w.exec(
        "UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'HEARTBEAT_TIMEOUT',
              client_identity = '71752:1@local-agent-mode-core' WHERE id = 'S2'",
    );
    let before = w.sessions();
    w.refused(ErrorCode::WORK_ITEM_NOT_FOUND, || {
        w.svc.add_progress(
            &agent(),
            &w.target(Some("S2")),
            ProgressRequest::task("ATM-T-0099", "做了一点"),
        )
    });
    assert_eq!(w.sessions(), before);
    let r = w.record_as("S2", "一").unwrap();
    let successor = r.rebound_to.clone().expect("rebound");
    assert_eq!(
        w.session_col("PA", &successor, "predecessor_session_id"),
        "S2"
    );
    assert_eq!(w.session_col("PA", &successor, "agent_id"), "claude");
    assert_eq!(
        w.scalar(&format!(
            "SELECT author_session FROM idempotency_receipts WHERE receipt_id = {}",
            r.receipt_id
        )),
        successor.as_str()
    );
    assert_eq!(
        w.scalar("SELECT source_session_id FROM records WHERE local_no = 1"),
        successor.as_str()
    );
    let retry = w
        .svc
        .create_record(
            &agent(),
            &Target::new(
                "PA",
                Some("S2"),
                format!("op-{}", w.op.load(std::sync::atomic::Ordering::SeqCst)),
            ),
            RecordRequest::new("FACT", "一", "摘要"),
        )
        .unwrap();
    assert!(retry.replayed);
    let again = w.record_as("S2", "二").unwrap();
    assert_eq!(again.rebound_to.as_deref(), Some(successor.as_str()));
    assert_eq!(w.sessions(), before + 1);
    // 没有连接身份的写入建出的后继不记身份，按心跳超时判定。
    assert_eq!(
        w.session_col("PA", &successor, "client_identity"),
        Value::Null
    );
}

/// 客户端退出关掉的 session 被写入接续时，后继记的是这次写入所在连接的身份。照抄旧身份的话，扫描看到那个
/// 客户端不在，又把后继按 CLIENT_EXITED 关掉，之后每次写入都再建一个（3.1.0 实测：同一对话几秒一换）。
#[test]
fn a_successor_takes_the_writing_connection_not_the_exited_one() {
    let w = world("ss-rebind-client");
    w.fresh_fixture();
    let (old, new) = (
        "71752:1@local-agent-mode-core",
        "80001:2@local-agent-mode-core",
    );
    w.exec(&format!(
        "UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'CLIENT_EXITED',
           client_identity = '{old}' WHERE id = 'S2'"
    ));
    let write = |session: &str, title: &str| {
        w.svc
            .create_record(
                &agent_in(new),
                &w.target(Some(session)),
                RecordRequest::new("FACT", title, "摘要"),
            )
            .unwrap()
    };
    let first = write("S2", "一");
    let successor = first.rebound_to.clone().expect("rebound");
    assert_eq!(w.session_col("PA", &successor, "client_identity"), new);

    // 旧客户端不在、新连接在：扫描不碰后继。
    let alive = |id: &str| match id {
        x if x == old => Some(false),
        x if x == new => Some(true),
        _ => None,
    };
    let report = w
        .svc
        .sweep_sessions(&system(), SweepPolicy::default(), &alive)
        .unwrap();
    assert!(
        report.closed.iter().all(|(_, id, _)| *id != successor),
        "后继被扫描关掉了：{report:?}"
    );
    assert_eq!(
        w.session_col("PA", &successor, "connection_state"),
        "ONLINE"
    );

    // 之后用后继写不再接续；还拿旧 id 写，接到同一个后继，不再新建。
    let before = w.sessions();
    assert_eq!(write(&successor, "二").rebound_to, None);
    assert_eq!(
        write("S2", "三").rebound_to.as_deref(),
        Some(successor.as_str())
    );
    assert_eq!(w.sessions(), before);
}

/// S-019 反例：两个在线 successor → AMBIGUOUS；successor 身份不同 → IDENTITY_MISMATCH。都零写入。
#[test]
fn s019_rebind_refusals() {
    let w = world("ss-rebind-no");
    w.exec(&format!(
        "UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'HEARTBEAT_TIMEOUT' WHERE id = 'S1';
         INSERT INTO agent_sessions (project_id, id, agent_id, role, work_state, connection_state, started_at, updated_at, predecessor_session_id)
           VALUES ('PA', 'S3', 'claude', 'PRIMARY', 'IDLE', 'ONLINE', '{T1}', '{T1}', 'S1');"
    ));
    // S2 与 S3 都是 S1 的在线 successor。
    w.refused(ErrorCode::SESSION_SUCCESSOR_AMBIGUOUS, || {
        w.record_as("S1", "x")
    });
    w.exec("UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'EXPLICIT_END' WHERE id = 'S3';
            UPDATE agent_sessions SET role = 'SUBAGENT' WHERE id = 'S2';");
    w.refused(ErrorCode::SESSION_SUCCESSOR_IDENTITY_MISMATCH, || {
        w.record_as("S1", "x")
    });
}

/// S-021：end 不建 successor；有唯一 successor 时结束的是 successor。
#[test]
fn s021_end_does_not_create_a_successor() {
    let w = world("ss-end-rebind");
    w.exec("UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'HEARTBEAT_TIMEOUT' WHERE id = 'SX'");
    let before = w.sessions();
    w.refused(ErrorCode::SESSION_CLOSED, || {
        w.end_as("SX", end(Outcome::Completed, true))
    });
    assert_eq!(w.sessions(), before);
    w.exec("UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'HEARTBEAT_TIMEOUT' WHERE id = 'S1'");
    let r = w.end_as("S1", end(Outcome::Completed, true)).unwrap();
    assert_eq!(r.rebound_to.as_deref(), Some("S2"));
    assert_eq!(w.session_col("PA", "S2", "connection_state"), "CLOSED");
}

/// S-017 + 03 §5.1：强制关闭只给 User；Agent 调用被拒，整库零变化。强制关闭覆盖 close_reason，之后不能 rebind。
#[test]
fn s017_force_close() {
    let w = world("ss-force");
    let k = w.task("占住");
    w.s1(p(&k, Operation::Claim)).unwrap();
    w.exec("UPDATE agent_sessions SET connection_state = 'CLOSED', close_reason = 'HEARTBEAT_TIMEOUT' WHERE id = 'S1'");
    w.refused(ErrorCode::USER_AUTHORIZATION_REQUIRED, || {
        w.svc
            .force_close_session(&agent(), &w.target(None), "S1", true)
    });
    let r = w
        .svc
        .force_close_session(&user(), &w.target(None), "S1", true)
        .unwrap();
    assert_eq!(r.result["released"], 1);
    assert_eq!(w.col(&k, "status"), "READY");
    assert_eq!(w.col(&k, "assignee_agent_id"), Value::Null);
    assert_eq!(w.session_col("PA", "S1", "close_reason"), "FORCE_CLOSE");
    assert_eq!(
        w.session_col("PA", "S1", "retirement_reason"),
        "closed by user"
    );
    assert_eq!(
        w.scalar(
            "SELECT actor_type FROM events WHERE project_id = 'PA' AND type = 'agent.force_closed'"
        ),
        "USER"
    );
    // S2 是 S1 的 successor，但 FORCE_CLOSE 不可 rebind：用 S1 写入 → SESSION_CLOSED。
    w.refused(ErrorCode::SESSION_CLOSED, || w.record_as("S1", "x"));
    w.refused(ErrorCode::SESSION_NOT_FOUND, || {
        w.svc
            .force_close_session(&user(), &w.target(None), "NOPE", true)
    });
}

/// 03 P-006：Agent 写入的 session 必须属于目标项目。
#[test]
fn p006_the_session_must_belong_to_the_project() {
    let w = world("ss-p006");
    let e = w.refused(ErrorCode::SESSION_NOT_FOUND, || w.record_as("EX", "x"));
    assert_eq!(e.details["session_id"], "EX");
    w.record_as("S1", "x").unwrap();
}

/// 00 02 C-08 + 10 R2：任何写入都刷新心跳，并给这个 session 持有的领取续租。
#[test]
fn c08_r2_writes_refresh_heartbeat_and_renew_leases() {
    let w = world("ss-heartbeat");
    let k = w.task("一");
    w.s1(p(&k, Operation::Claim)).unwrap();
    w.exec(&format!(
        "UPDATE work_items SET claim_lease_until = '{}' WHERE local_no = 1;
         UPDATE agent_sessions SET heartbeat_at = '{T0}' WHERE id = 'S1';",
        now_minus(1)
    ));
    let version = w.version(&k);
    w.record_as("S1", "写点别的").unwrap();
    let lease = w.col(&k, "claim_lease_until");
    assert!(lease.as_str().unwrap() > now_minus(-9).as_str(), "{lease}");
    assert_eq!(
        w.version(&k),
        version,
        "lease renewal is not a content change"
    );
    assert!(w.session_col("PA", "S1", "heartbeat_at").as_str().unwrap() > T0);
}

/// S-022：available 时取新值；无变化不写不发事件。界面入口只给 User。
#[test]
fn s022_git_context() {
    let w = world("ss-git");
    let git = GitContext {
        available: true,
        branch: Some("main".into()),
        head: Some("abc1234".into()),
        ..GitContext::default()
    };
    let v = w.session_col("PA", "S1", "version").as_i64().unwrap();
    let r = w
        .svc
        .refresh_git_context(&user(), "PA", "S1", git.clone())
        .unwrap();
    assert_eq!(r["updated"], true);
    assert_eq!(w.session_col("PA", "S1", "git_branch"), "main");
    assert_eq!(w.session_col("PA", "S1", "version"), v + 1);
    let before = w.snapshot();
    let r = w.svc.refresh_git_context(&user(), "PA", "S1", git).unwrap();
    assert_eq!(r["updated"], false);
    assert_eq!(w.snapshot(), before);
    // 不可用时保留旧值，只更新 available / error。
    w.svc
        .refresh_git_context(
            &user(),
            "PA",
            "S1",
            GitContext {
                available: false,
                error: Some("git not found".into()),
                ..GitContext::default()
            },
        )
        .unwrap();
    assert_eq!(w.session_col("PA", "S1", "git_branch"), "main");
    assert_eq!(w.session_col("PA", "S1", "git_error"), "git not found");
    w.refused(ErrorCode::USER_AUTHORIZATION_REQUIRED, || {
        w.svc
            .refresh_git_context(&agent(), "PA", "S1", GitContext::default())
            .map(|_| unreachable!())
    });
}

/// R11 A1 优先级 1 + A3：显式 session 接回（CURRENT）；要同 agent、同 role、未关闭；与 predecessor 互斥；进指纹。
#[test]
fn a1_explicit_session_reattach() {
    let w = world("ss-explicit");
    let s = sid(&w.begin(begin_req("codex")));
    let r = w.begin(BeginRequest {
        session: Some(s.clone()),
        cwd: Some("R:/elsewhere".into()),
        ..begin_req("codex")
    });
    assert_eq!(r.result["outcome"], "CURRENT");
    assert_eq!(sid(&r), s);
    for (code, req) in [
        (
            ErrorCode::INVALID_ARGUMENT,
            BeginRequest {
                session: Some(s.clone()),
                predecessor_session_id: Some(s.clone()),
                ..begin_req("codex")
            },
        ),
        (
            ErrorCode::SESSION_SUCCESSOR_AGENT_MISMATCH,
            BeginRequest {
                session: Some(s.clone()),
                ..begin_req("claude")
            },
        ),
        (
            ErrorCode::SESSION_SUCCESSOR_IDENTITY_MISMATCH,
            BeginRequest {
                session: Some(s.clone()),
                role: Some("REVIEWER".into()),
                ..begin_req("codex")
            },
        ),
        (
            ErrorCode::SESSION_NOT_FOUND,
            BeginRequest {
                session: Some("EX".into()),
                ..begin_req("codex")
            },
        ),
    ] {
        w.refused(code, || w.svc.begin(&agent(), req));
    }
    // 显式 session 是业务字段：同一个 op_id 换 session 就冲突。
    let op = BeginRequest {
        op_id: Some("x".into()),
        session: Some(s.clone()),
        ..begin_req("codex")
    };
    w.begin(op.clone());
    w.refused(ErrorCode::IDEMPOTENCY_CONFLICT, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                session: Some("SX".into()),
                ..op.clone()
            },
        )
    });
    w.end_as(&s, end(Outcome::Completed, true)).unwrap();
    let e = w.refused(ErrorCode::SESSION_CLOSED, || {
        w.svc.begin(
            &agent(),
            BeginRequest {
                session: Some(s.clone()),
                ..begin_req("codex")
            },
        )
    });
    assert_eq!(e.details["next"]["predecessor_session_id"], s.as_str());
}

/// S-091：每种写入发出 02 §6.3 表里的事件（类型 + aggregate_type）；REPLAY 不发事件。
/// 任务操作、检查项、review 的事件在 work / composite 的用例里逐个断言；这里覆盖 session、进度、记录与规划根。
#[test]
fn s091_each_write_emits_its_event() {
    let w = world("ss-s091");
    let last = || w.count("SELECT coalesce(max(seq), 0) FROM events WHERE project_id = 'PA'");
    let since = |after: i64| -> Vec<String> {
        let rows = w.scalar(&format!(
            "SELECT json_group_array(type || '/' || aggregate_type) FROM
               (SELECT type, aggregate_type FROM events WHERE project_id = 'PA' AND seq > {after} ORDER BY seq)"
        ));
        serde_json::from_str(rows.as_str().unwrap()).unwrap()
    };
    let mut at = last();
    let mut expect = |what: &str, events: &[&str]| {
        let now = last();
        assert_eq!(since(at), events, "{what}");
        at = now;
    };
    let joined = w.begin(BeginRequest {
        resume: Some(Resume::No),
        ..begin_req("codex")
    });
    let s = sid(&joined);
    expect("new session", &["agent.joined/SESSION"]);
    w.begin(BeginRequest {
        resume: Some(Resume::Yes),
        ..begin_req("codex")
    });
    expect("resume", &["agent.resumed/SESSION"]);
    w.svc
        .refresh_git_context(
            &user(),
            "PA",
            &s,
            GitContext {
                available: true,
                branch: Some("main".into()),
                ..GitContext::default()
            },
        )
        .unwrap();
    expect("git refresh", &["agent.git_context.updated/SESSION"]);
    let k = w.task("一");
    expect("create", &["work.created/WORK_ITEM"]);
    w.s1(p(&k, Operation::Start)).unwrap();
    expect("start", &["work.started/WORK_ITEM"]);
    w.svc
        .add_progress(
            &agent(),
            &w.target(Some("S1")),
            ProgressRequest::task(&k, "进展"),
        )
        .unwrap();
    expect("task progress", &["work.progressed/WORK_ITEM"]);
    w.svc
        .add_progress(
            &agent(),
            &w.target(Some("S1")),
            ProgressRequest {
                blocker: Some("等 CI".into()),
                ..ProgressRequest::task(&k, "卡住")
            },
        )
        .unwrap();
    expect("blocker", &["work.blocked/WORK_ITEM"]);
    w.svc
        .add_progress(
            &agent(),
            &w.target(Some("S1")),
            ProgressRequest {
                scope: ProgressScope::Project,
                task_key: None,
                ..ProgressRequest::task("", "周报")
            },
        )
        .unwrap();
    expect(
        "project progress",
        &["project.update.published/PROJECT_UPDATE"],
    );
    let t = w.target(Some("S1"));
    let req = RecordRequest::new("FACT", "事实", "摘要");
    w.svc.create_record(&agent(), &t, req.clone()).unwrap();
    expect("record", &["record.created/RECORD"]);
    w.svc.create_record(&agent(), &t, req).unwrap();
    expect("replay", &[]);
    w.end_as(&s, end(Outcome::Completed, true)).unwrap();
    expect("end", &["agent.left/SESSION"]);
    w.svc
        .force_close_session(&user(), &w.target(None), "SX", true)
        .unwrap();
    expect("force close", &["agent.force_closed/SESSION"]);
}

/// 10 R4′ 验收：待确认交接 → 后继确认 → 范围恢复把交接退回待确认 → 后继 resume 时再次确认并继续工作；
/// 确认方后来 CLOSED，交接作为历史保留，不让 CLOSED 的 session 复活。
#[test]
fn r4_handoffs_are_reconfirmed_after_a_restore() {
    let w = world("ss-r4-handoff");
    let thread_a = |resume: Resume| BeginRequest {
        resume: Some(resume),
        thread_id: Some("A".into()),
        ..begin_req("codex")
    };
    let a = sid(&w.begin(thread_a(Resume::No)));
    let k = w.task("一");
    w.patch_as(&agent(), Some(&a), vec![p(&k, Operation::Start)])
        .unwrap();
    w.end_as(&a, end(Outcome::Paused, false)).unwrap();
    let backups = w.dir.join("backups");
    let backup = atm_store::backup::create_backup(w.svc.store(), &backups, "MANUAL", &now_minus(0))
        .unwrap()
        .id;
    let n = w.begin(thread_a(Resume::Yes));
    assert_eq!(n.result["outcome"], "SUCCESSOR");
    assert_eq!(n.result["acknowledgedHandoffs"], 1);
    let n = sid(&n);
    let to = || {
        w.scalar(&format!(
            "SELECT to_session_id FROM handoffs WHERE from_session_id = '{a}'"
        ))
    };
    assert_eq!(to(), n.as_str());
    let at = now_minus(0);
    atm_store::restore::restore_project(
        w.svc.store(),
        &backup,
        "PA",
        &atm_store::restore::RestoreOptions {
            backups_root: &backups,
            at: &at,
            pin_until: &at,
            budget: std::time::Duration::from_secs(60),
        },
    )
    .unwrap();
    assert_eq!(
        to(),
        Value::Null,
        "the restore brought the handoff back to pending"
    );
    assert_eq!(w.session_col("PA", &n, "connection_state"), "ONLINE");
    let again = w.begin(thread_a(Resume::Yes));
    assert_eq!(sid(&again), n);
    assert_eq!(again.result["outcome"], "RESUMED");
    assert_eq!(again.result["acknowledgedHandoffs"], 1);
    assert_eq!(to(), n.as_str());
    w.patch_as(&agent(), Some(&n), vec![p(&k, Operation::Verify)])
        .unwrap();
    // 确认方结束：交接留作历史，n 不会因此复活；新的 resume 开新的 session。
    // （手上还有 VERIFYING 的任务，completed 会被 UNFINISHED_CLAIMS 拦下；这里只关心交接，用 error 收尾。）
    w.end_as(&n, end(Outcome::Error, true)).unwrap();
    let later = w.begin(thread_a(Resume::Yes));
    assert_ne!(sid(&later), n);
    assert_eq!(to(), n.as_str());
    assert_eq!(w.session_col("PA", &n, "connection_state"), "CLOSED");
}

/// peer W2 r1 P1-01：选择器里的项目代码含汉字、表情、二字节字符时，找不到就是 PROJECT_NOT_FOUND，
/// 不在拼「你是不是要找」时按字节切片 panic；前缀按字符取（`AT中` 提示 ATM）。
#[test]
fn unicode_project_codes_are_domain_errors() {
    let w = world("ss-begin-unicode");
    for code in ["中文", "a中", "😀", "é", "AT中"] {
        let e = w.refused(ErrorCode::PROJECT_NOT_FOUND, || {
            w.svc.begin(
                &agent(),
                BeginRequest {
                    selector: ProjectSelector {
                        code: Some(code.into()),
                        ..ProjectSelector::default()
                    },
                    ..begin_req("claude")
                },
            )
        });
        if code == "AT中" {
            assert_eq!(e.details["did_you_mean"], json!(["ATM"]), "{e:?}");
        }
    }
}

/// begin 之前关闭已退出客户端的 session 是一个独立的维护事务：begin 本身随后失败（这里是 op_id 冲突）时，
/// begin 没有提交，但那次关闭已经提交了——错误里如实列出关掉的 session（peer W4 r1 P1-05）。
#[test]
fn p1_05_a_failed_begin_lists_what_its_maintenance_already_closed() {
    let w = world("ss-p105");
    let w = World {
        svc: w.svc.with_liveness(std::sync::Arc::new(|id: &str| {
            Some(!id.starts_with("pid:dead"))
        })),
        ..w
    };
    w.fresh_fixture();
    let at = |title: &str| BeginRequest {
        cwd: Some("D:/repo".into()),
        title: Some(title.into()),
        op_id: Some("p105".into()),
        ..begin_req("codex")
    };
    let crashed = sid(&w.svc.begin(&agent_in("pid:dead-1"), at("first")).unwrap());
    let e = w
        .svc
        .begin(&agent_in("pid:live-2"), at("second"))
        .unwrap_err();
    assert_eq!(e.code.as_str(), "IDEMPOTENCY_CONFLICT", "{e:?}");
    assert_eq!(e.committed, None, "begin 自己没有提交：{e:?}");
    assert_eq!(
        e.details["closed_exited_sessions"],
        serde_json::json!([crashed]),
        "{e:?}"
    );
    assert_eq!(
        w.scalar(&format!(
            "SELECT connection_state || ':' || close_reason FROM agent_sessions WHERE id = '{crashed}'"
        )),
        "CLOSED:CLIENT_EXITED"
    );
}

/// peer r1 P1-02：承载多个对话的连接（带客户端身份、不在单对话白名单）上，resume:true 不隐式接回同 agent、
/// 同目录唯一一个还在线的会话——它可能是另一个对话的；开新的。显式带 session 照旧接回。
#[test]
fn shared_connections_never_resume_an_online_session_implicitly() {
    let w = world("ss-shared-resume");
    let shared = agent_in("7:1@local-agent-mode-ayanami-task-manager-core");
    let a = w
        .svc
        .begin(
            &shared,
            BeginRequest {
                resume: Some(Resume::No),
                ..begin_req("claude-code")
            },
        )
        .unwrap();
    let a_id = sid(&a);
    let b = w
        .svc
        .begin(
            &shared,
            BeginRequest {
                resume: Some(Resume::Yes),
                ..begin_req("claude-code")
            },
        )
        .unwrap();
    assert_eq!(b.result["outcome"], "CREATED", "{:?}", b.result);
    assert_ne!(sid(&b), a_id);
    let again = w
        .svc
        .begin(
            &shared,
            BeginRequest {
                session: Some(a_id.clone()),
                ..begin_req("claude-code")
            },
        )
        .unwrap();
    assert_eq!(sid(&again), a_id);
    assert_eq!(again.result["outcome"], "CURRENT");
}

/// 有的客户端把 MCP 服务名拼进自己的名字（Grok Build `grok-shell-<服务名>`、Claude 桌面版
/// `local-agent-mode-<服务名>`）：同一个进程的 core 与 memory 两条连接名字不同，仍是同一个客户端。进程重启后由
/// memory 那条的写入接出来的后继，从 core 那条也能结束；漏带 session 时两条都列得出它。别的进程照旧不行。
#[test]
fn two_connections_of_one_client_process_are_the_same_client() {
    for (i, name) in ["grok-shell", "local-agent-mode"].into_iter().enumerate() {
        let w = world(&format!("ss-one-process-{i}"));
        let at = |pid: &str, server: &str| {
            agent_in(&format!("{pid}@{name}-ayanami-task-manager-{server}"))
        };
        let begun = w
            .svc
            .begin(
                &at("10:1", "core"),
                BeginRequest {
                    resume: Some(Resume::No),
                    ..begin_req("grok")
                },
            )
            .unwrap();
        let old = sid(&begun);
        w.drop_dead(&old);
        let memory = at("20:2", "memory");
        let wrote = w
            .svc
            .create_record(
                &memory,
                &w.target(Some(&old)),
                RecordRequest::new("FACT", "续上", "摘要"),
            )
            .unwrap();
        let new = wrote.rebound_to.clone().expect("a successor");
        let core = at("20:2", "core");
        for connection in [&core, &memory] {
            let group = connection.client_group().unwrap();
            let listed = w
                .svc
                .connection_sessions(connection, group, None, 5)
                .unwrap();
            assert_eq!(listed.len(), 1, "{listed:?}");
            assert_eq!(listed[0]["session"], new.as_str());
        }
        let stop = |p: &Principal| {
            w.svc
                .end_session(p, &w.target(Some(&new)), end(Outcome::Completed, true))
        };
        // 进程号相同、创建时间不同是另一个进程；名字相同也不行。
        for other in ["20:3", "2:2", "20:22"] {
            w.refused(ErrorCode::USER_AUTHORIZATION_REQUIRED, || {
                stop(&at(other, "memory"))
            });
        }
        stop(&core).unwrap();
        assert_eq!(w.session_col("PA", &new, "connection_state"), "CLOSED");
    }
}

/// 父会话只是说明谁派的活：不在这个项目里（子代理去别的仓库干活、ID 抄错）就不记，会话照样开
/// （以前撞外键，报 INTERNAL_ERROR，ATM-T-1327）。
#[test]
fn a_parent_session_from_elsewhere_does_not_block_begin() {
    let w = world("ss-foreign-parent");
    let sub = |parent: &str, op: &str| {
        let got = w.begin(BeginRequest {
            parent_session_id: Some(parent.into()),
            role: Some("SUBAGENT".into()),
            op_id: Some(op.into()),
            ..begin_req("helper")
        });
        w.session(&sid(&got), "parent_session_id")
    };
    // EX 在另一个项目（PE）里。
    assert_eq!(sub("EX", "op-other-project"), Value::Null);
    assert_eq!(sub("no-such-session", "op-typo"), Value::Null);
    assert_eq!(sub("S1", "op-same-project"), "S1");
}
