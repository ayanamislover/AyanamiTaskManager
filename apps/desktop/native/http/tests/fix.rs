//! W4e 统一错误信封与 fix 生成器（11 §3；§5 U-3、U-4；R11 A3 的 add_param）。
//!
//! - U-4 静态：`ErrorCode::ALL` 里每个码都登记了生成器，不重复；`none` 只给 INTERNAL_ERROR；
//! - U-4 全码扫：每个码在几种上下文下给出的信封都过 [`atm_http::fix::check`]（包括推不出 agent_id 的上下文）；
//! - U-4 动态：夹具里所有工具调用出错时都过同一个检查（`support::call_as`）；
//! - U-3：猜错语料，每条要么规范化后直接成功，要么照 `fix.call` 执行一次就成功。

mod support;

use atm_domain::error::{Committed, DomainError, ErrorCode};
use atm_domain::principal::Principal;
use atm_http::fix::{self, Ctx, GENERATORS};
use atm_http::tools::{self, PROFILES};
use serde_json::{Map, Value, json};
use support::*;

/// 工具由哪个 profile 发布或接受（core 优先）。
fn profile_of(tool: &str) -> &'static str {
    PROFILES
        .iter()
        .find(|p| p.find(tool).is_some())
        .map(|p| p.name)
        .unwrap()
}

#[test]
fn every_error_code_has_one_generator() {
    for &code in ErrorCode::ALL {
        let n = GENERATORS.iter().filter(|(c, _)| *c == code).count();
        assert_eq!(n, 1, "{code}: {n} 个生成器");
    }
    assert_eq!(GENERATORS.len(), ErrorCode::ALL.len());
}

fn sweep(w: &World, principal: &Principal, tool: &str, args: Value, details: Value) {
    let tool = tools::find(tool).unwrap();
    let args = match args {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    for &code in ErrorCode::ALL {
        let mut e = DomainError::new(code, "合成的错误");
        if let Value::Object(d) = &details {
            for (k, v) in d {
                e = e.detail(k, v.clone());
            }
        }
        let ctx = Ctx {
            svc: &w.svc,
            principal,
            tool,
            args: &args,
        };
        let envelope = serde_json::to_value(fix::envelope(e, Committed::No, &ctx)).unwrap();
        if let Err(problem) = fix::check(&envelope) {
            panic!("{} / {details}: {problem}\n{envelope}", tool.name);
        }
    }
}

/// 每个码、几种上下文：带 session 的 patch、只给 project 的 patch（推不出 agent_id）、begin、读工具；
/// details 里放服务常写的线索（next 指向 begin、指向 checklist、没有 operation）。
#[test]
fn every_code_yields_an_executable_fix() {
    let w = world("fix-sweep");
    let agent = Principal::authenticated_agent(None);
    let patch = json!({"session": w.session, "task_key": w.task, "operation": "complete"});
    let bare = json!({"project": w.project, "task_key": w.task, "operation": "complete"});
    let begin = json!({"agent_id": "codex", "cwd": "D:/nowhere"});
    let read = json!({"project": w.project, "task_key": w.task, "max_chars": 300, "cursor": "c"});
    let hints = [
        json!({}),
        json!({"task_key": w.task, "current_version": 1}),
        json!({"next": {"operation": "begin", "resume": true, "predecessor_session_id": "S0"}}),
        json!({"next": {"operation": "checklist", "task_key": w.task, "checklist_id": "C1", "expected_checklist_version": 2}}),
        json!({"next": {"task_key": w.task, "takeover_stale": true}}),
        json!({"next": {"operation": "task_list", "ready_only": true}}),
        json!({"candidates": ["S1", "S2"], "resolution": "session"}),
        json!({"did_you_mean": [w.project]}),
        json!({"reasons": [{"code": "CHECKLIST_INCOMPLETE", "checklist_id": "C1", "status": "TODO"}]}),
        json!({"input": w.task, "candidates": [{"key": "ATM-S1-T-0001", "site": 1, "siteName": null, "title": "t", "version": 4}]}),
    ];
    for details in &hints {
        sweep(&w, &agent, "atm_task_patch", patch.clone(), details.clone());
        sweep(&w, &agent, "atm_task_patch", bare.clone(), details.clone());
        sweep(&w, &agent, "atm_begin", begin.clone(), details.clone());
        sweep(&w, &agent, "atm_task_get", read.clone(), details.clone());
    }
}

/// KEY_AMBIGUOUS（规格 §6.7.3）：fix 是原调用把输入的编号换成第一个候选；带 expected_version 的换成候选版本。
#[test]
fn an_ambiguous_key_is_retried_with_the_first_candidate() {
    let w = world("fix-key-ambiguous");
    let agent = Principal::authenticated_agent(None);
    let tool = tools::find("atm_task_patch").unwrap();
    let candidates = json!([
        {"key": "ATM-S1-T-0001", "site": 1, "siteName": null, "title": "a", "version": 7},
        {"key": "ATM-T-0002", "site": null, "siteName": null, "title": "b", "version": 3},
    ]);
    for (args, want) in [
        (
            json!({"session": w.session, "task_key": "atm-t-0001", "operation": "start"}),
            json!({"session": w.session, "task_key": "ATM-S1-T-0001", "operation": "start"}),
        ),
        (
            json!({"session": w.session, "items": [
                {"task_key": "ATM-T-0001", "operation": "edit", "expected_version": 2, "title": "ATM-T-0001",
                 "description": "ATM-T-0001", "acceptance": ["ATM-T-0001"]},
                {"task_key": "ATM-T-0009", "operation": "start"},
            ]}),
            // 只换装编号的参数：标题、正文、验收条件里同样的文字原样保留。
            json!({"session": w.session, "items": [
                {"task_key": "ATM-S1-T-0001", "operation": "edit", "expected_version": 7, "title": "ATM-T-0001",
                 "description": "ATM-T-0001", "acceptance": ["ATM-T-0001"]},
                {"task_key": "ATM-T-0009", "operation": "start"},
            ]}),
        ),
        (
            // 编号出现在引用参数里（不是操作目标）：只换引用，expected_version 不动；
            // 纯文本证据（Evidence::Text）与 url 证据、note 原样（评审第 2 轮 P1-01）。
            json!({"session": w.session, "task_key": "ATM-T-0009", "operation": "edit", "expected_version": 2,
                   "depends_on": ["ATM-T-0001"], "note": "ATM-T-0001",
                   "evidence": [{"kind": "atm_task", "value": "ATM-T-0001"}, {"kind": "url", "value": "ATM-T-0001"}, "ATM-T-0001"]}),
            json!({"session": w.session, "task_key": "ATM-T-0009", "operation": "edit", "expected_version": 2,
                   "depends_on": ["ATM-S1-T-0001"], "note": "ATM-T-0001",
                   "evidence": [{"kind": "atm_task", "value": "ATM-S1-T-0001"}, {"kind": "url", "value": "ATM-T-0001"}, "ATM-T-0001"]}),
        ),
        (
            // 歧义的是操作目标，同一请求里有一模一样的纯文本证据：只换 task_key 与版本。
            json!({"session": w.session, "task_key": "ATM-T-0001", "operation": "complete", "expected_version": 2,
                   "evidence": ["ATM-T-0001", "cargo test 全绿"], "note": "ATM-T-0001"}),
            json!({"session": w.session, "task_key": "ATM-S1-T-0001", "operation": "complete", "expected_version": 7,
                   "evidence": ["ATM-T-0001", "cargo test 全绿"], "note": "ATM-T-0001"}),
        ),
    ] {
        let args = args.as_object().unwrap().clone();
        let ctx = Ctx {
            svc: &w.svc,
            principal: &agent,
            tool,
            args: &args,
        };
        let e = DomainError::new(ErrorCode::KEY_AMBIGUOUS, "两种含义")
            .reason("RENUMBERED")
            .detail("input", "ATM-T-0001")
            .detail("candidates", candidates.clone());
        let envelope = serde_json::to_value(fix::envelope(e, Committed::No, &ctx)).unwrap();
        fix::check(&envelope).unwrap();
        assert_eq!(envelope["fix"]["kind"], "call", "{envelope}");
        assert_eq!(envelope["fix"]["call"]["name"], "atm_task_patch");
        let mut got = envelope["fix"]["call"]["arguments"].clone();
        // 调用另外补上的上下文（项目、op_id）不在比较之内。
        if let Some(m) = got.as_object_mut() {
            m.remove("op_id");
            m.remove("project");
        }
        assert_eq!(got, want, "{envelope}");
    }
}

/// KEY_AMBIGUOUS（`PROJECT_CODE`）：编号本身不变，带上第一个候选的项目重试。
#[test]
fn a_project_code_ambiguity_is_retried_with_the_first_project() {
    let w = world("fix-project-code");
    let agent = Principal::authenticated_agent(None);
    let tool = tools::find("atm_task_get").unwrap();
    let args = json!({"task_key": "ATM-S2-T-0012", "max_chars": 300})
        .as_object()
        .unwrap()
        .clone();
    let ctx = Ctx {
        svc: &w.svc,
        principal: &agent,
        tool,
        args: &args,
    };
    let e = DomainError::new(ErrorCode::KEY_AMBIGUOUS, "两个项目")
        .reason("PROJECT_CODE")
        .detail("input", "ATM-S2-T-0012")
        .detail(
            "candidates",
            json!([
                {"key": "ATM-S2-T-0012", "project": "ATM", "site": 2, "siteName": null, "title": "a", "version": 1},
                {"key": "ATM-S2-T-0012", "project": "ATM-S2", "site": null, "siteName": null, "title": "b", "version": 1},
            ]),
        );
    let envelope = serde_json::to_value(fix::envelope(e, Committed::No, &ctx)).unwrap();
    fix::check(&envelope).unwrap();
    assert_eq!(envelope["fix"]["kind"], "call", "{envelope}");
    assert_eq!(envelope["fix"]["call"]["arguments"]["project"], "ATM");
    assert_eq!(
        envelope["fix"]["call"]["arguments"]["task_key"],
        "ATM-S2-T-0012"
    );
}

/// 任务相关的错误带 state：当前版本、状态、领取者是不是自己、合法操作。
#[test]
fn task_errors_carry_the_current_state() {
    let w = world("fix-state");
    let r = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": w.session, "task_key": w.task, "operation": "reopen", "expected_version": 1}),
    );
    let e = &r["structuredContent"];
    assert_eq!(e["code"], json!("INVALID_TRANSITION"), "{e}");
    let s = &e["state"];
    assert_eq!(
        (&s["task_key"], &s["version"], &s["status"]),
        (&json!(w.task), &json!(1), &json!("READY"))
    );
    assert!(
        s["legal_operations"]
            .as_array()
            .unwrap()
            .contains(&json!("start")),
        "{s}"
    );
    assert_eq!(s["claimed_by"], Value::Null);
    // 领取之后：state 说是自己的。
    call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": w.session, "task_key": w.task, "operation": "start"}),
    );
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": w.session, "task_key": w.task, "operation": "reopen", "expected_version": 2}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["state"]["claimed_by"]["mine"], json!(true), "{e}");
    assert_eq!(e["state"]["claimed_by"]["session"], json!(w.session));
    // 自己领着的任务拿旧版本 complete：fix 直接省掉 expected_version（11 §3「owner 路径直接省掉版本」）。
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": w.session, "task_key": w.task, "operation": "complete", "expected_version": 1}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["code"], json!("VERSION_CONFLICT"), "{e}");
    let args = &e["fix"]["call"]["arguments"];
    assert_eq!(args["operation"], json!("complete"), "{e}");
    assert!(args.get("expected_version").is_none(), "{e}");
}

/// 守卫自己的阳性与阴性对照：过不了 schema 的调用、缺 committed、非内部错误给 none、退回兜底，都要报出来。
#[test]
fn the_fix_checks_reject_what_they_must() {
    use atm_domain::error::{Fix, ToolCall};
    let good = Fix::Call {
        call: ToolCall {
            name: "atm_task_list".into(),
            arguments: json!({"ready_only": true}),
        },
        why: String::new(),
    };
    let bad = Fix::Call {
        call: ToolCall {
            name: "atm_begin".into(),
            arguments: json!({"cwd": "D:/x", "role": "BOSS"}),
        },
        why: String::new(),
    };
    assert!(fix::valid(&good));
    assert!(!fix::valid(&bad), "begin 的 role 不在枚举里");
    let envelope = |fix: Value, extra: Value| {
        let mut v = json!({"code": "VERSION_CONFLICT", "committed": false, "fix": fix});
        if let (Value::Object(m), Value::Object(x)) = (&mut v, extra) {
            m.extend(x);
        }
        v
    };
    let ok = json!({"kind": "call", "call": {"name": "atm_task_list", "arguments": {"ready_only": true}}});
    assert_eq!(fix::check(&envelope(ok.clone(), json!({}))), Ok(()));
    for (fix_value, extra) in [
        (
            json!({"kind": "call", "call": {"name": "atm_begin", "arguments": {"role": "BOSS"}}}),
            json!({}),
        ),
        (json!({"kind": "none"}), json!({})),
        (json!({"kind": "call"}), json!({})),
        (
            json!({"kind": "add_param", "tool": "atm_record"}),
            json!({}),
        ),
        (ok.clone(), json!({"committed": null})),
        (ok.clone(), json!({"details": {"fix_degraded": true}})),
    ] {
        let v = envelope(fix_value, extra);
        assert!(fix::check(&v).is_err(), "应当被拒：{v}");
    }
}

/// 没有 session 的写：`add_param`（A3）；op_id 撞了别的内容：`reread` 回查它。
#[test]
fn missing_sessions_and_reused_op_ids() {
    let w = world("fix-session");
    let e = call(
        &w,
        "core",
        "atm_record",
        json!({"project": w.project, "kind": "fact", "title": "t", "summary": "s"}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["code"], json!("SESSION_REQUIRED"));
    assert_eq!(
        (&e["fix"]["kind"], &e["fix"]["param"], &e["fix"]["tool"]),
        (&json!("add_param"), &json!("session"), &json!("atm_record"))
    );
    let first = json!({"session": w.session, "kind": "fact", "title": "一", "summary": "s", "op_id": "dup-1"});
    assert_ne!(
        call(&w, "core", "atm_record", first)["isError"],
        json!(true)
    );
    let e = call(
        &w,
        "core",
        "atm_record",
        json!({"session": w.session, "kind": "fact", "title": "二", "summary": "s", "op_id": "dup-1"}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["code"], json!("IDEMPOTENCY_CONFLICT"), "{e}");
    assert_eq!(e["fix"]["kind"], json!("reread"));
    let c = &e["fix"]["call"];
    assert_eq!(c["name"], json!("atm_search"));
    let found = call(&w, "memory", "atm_search", c["arguments"].clone());
    assert_ne!(found["isError"], json!(true), "{found}");
    assert!(found.to_string().contains("dup-1"), "{found}");
}

/// ATM-T-1208/1209/1210：Claude 桌面版共用一条连接（`local-agent-mode-*`）。begin 省略 agent_id 推出
/// `claude-code`，回执标 `session_required`；之后漏带 session 的写报 SESSION_REQUIRED，附上这条连接上
/// 在线的会话让它认出自己，但不替它挑。单对话客户端回执不标。
#[test]
fn shared_connections_say_session_is_required_and_list_their_sessions() {
    let w = world("fix-shared");
    let shared = "4242:99@local-agent-mode-ayanami-task-manager-core";
    let begun = call_as(
        &w,
        Some(shared),
        "core",
        "atm_begin",
        json!({"project": w.project, "resume": false, "brief": "none"}),
    )["structuredContent"]
        .clone();
    assert_eq!(begun["session_required"], json!(true), "{begun}");
    let sid = begun["session"].as_str().unwrap().to_owned();
    let scope = w
        .svc
        .session_scope(&Principal::authenticated_agent(None), &sid)
        .unwrap();
    assert_eq!(scope.agent_id, "claude-code");
    let e = call_as(
        &w,
        Some(shared),
        "core",
        "atm_record",
        json!({"kind": "fact", "title": "t", "summary": "s"}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["code"], json!("SESSION_REQUIRED"), "{e}");
    assert_eq!(e["fix"]["kind"], json!("add_param"));
    let listed = e["details"]["connection_sessions"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{e}");
    assert_eq!(listed[0]["session"], json!(sid));
    assert_eq!(listed[0]["project"], json!(w.project));
    // 带上之后照常写入。
    let ok = call_as(
        &w,
        Some(shared),
        "core",
        "atm_record",
        json!({"session": sid, "kind": "fact", "title": "t", "summary": "s"}),
    );
    assert_ne!(ok["isError"], json!(true), "{ok}");

    let single = "4243:99@claude-code";
    let begun = call_as(
        &w,
        Some(single),
        "core",
        "atm_begin",
        json!({"project": w.project, "resume": false, "brief": "none"}),
    )["structuredContent"]
        .clone();
    // 默认 session 由桥经 /mcp/resolve 补（这里直连 HTTP，没有桥），回执不标 session_required。
    assert!(begun.get("session_required").is_none(), "{begun}");
}

/// 参数校验失败：能更正就是更正后的调用，不能就是 add_param 指向要补的参数；problems 在信封顶层。
#[test]
fn schema_rejections_point_at_the_parameter() {
    let w = world("fix-schema");
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": w.session, "task_key": w.task, "operation": "block"}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["code"], json!("INVALID_ARGUMENT"));
    assert_eq!(e["problems"][0]["path"], json!("blocked_reason"), "{e}");
    assert!(e["details"].get("problems").is_none(), "{e}");
    assert_eq!(
        (&e["fix"]["kind"], &e["fix"]["param"]),
        (&json!("add_param"), &json!("blocked_reason"))
    );
    // MCP 层的 schema 校验拒绝、又没法自动更正（缺必填项）：add_param 点名缺的那个参数。
    let e = call(
        &w,
        "core",
        "atm_record",
        json!({"session": w.session, "kind": "DECISION"}),
    )["structuredContent"]
        .clone();
    assert_eq!(
        (&e["code"], &e["fix"]["kind"], &e["fix"]["param"]),
        (
            &json!("INVALID_ARGUMENT"),
            &json!("add_param"),
            &json!("summary")
        ),
        "{e}"
    );
    // 2.x 单条形状 checklist_id 不带 status：要求补上，不能悄悄当成 TODO。
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": w.session, "task_key": w.task, "operation": "checklist", "checklist_id": "C1"}),
    )["structuredContent"]
        .clone();
    assert_eq!(
        (&e["code"], &e["problems"][0]["path"], &e["fix"]["param"]),
        (
            &json!("INVALID_ARGUMENT"),
            &json!("status"),
            &json!("status")
        ),
        "{e}"
    );
}

/// 工具或 operation 不收的参数：fix 是去掉它们的同一调用，不是 add_param（3.1.0 实测：create 带 start
/// 被告知「补上」这个参数）。问题里还有别的时，add_param 不指向不收的那个。
#[test]
fn parameters_that_are_not_accepted_are_dropped_not_added() {
    let w = world("fix-unknown");
    let version = call(
        &w,
        "core",
        "atm_task_get",
        json!({"project": w.project, "task_key": w.task}),
    )["structuredContent"]["version"]
        .clone();
    // 操作层：edit 不收 blocked_reason（批量里的第 1 条）。
    let args = json!({"session": w.session, "items": [{
        "task_key": w.task, "operation": "edit", "expected_version": version,
        "title": "改过的标题", "blocked_reason": "等人"}]});
    let e = call(&w, "core", "atm_task_patch", args.clone())["structuredContent"].clone();
    assert_eq!(
        (&e["code"], &e["problems"][0]["path"], &e["fix"]["kind"]),
        (
            &json!("INVALID_ARGUMENT"),
            &json!("items[0].blocked_reason"),
            &json!("call")
        ),
        "{e}"
    );
    let item = &e["fix"]["call"]["arguments"]["items"][0];
    assert!(item.get("blocked_reason").is_none(), "{e}");
    assert_eq!(item["title"], json!("改过的标题"), "{e}");
    assert!(
        e["fix"]["why"]
            .as_str()
            .unwrap()
            .contains("`items[0].blocked_reason`"),
        "{e}"
    );
    let done = guess(&w, "atm_task_patch", args);
    assert_eq!(done["entities"][0]["key"], json!(w.task), "{done}");

    // schema 层：items[].start 不是 atm_task_create 的参数，也没有近似的名字。
    let args = json!({"session": w.session, "items": [{"title": "样本", "start": true}]});
    let e = call(&w, "core", "atm_task_create", args.clone())["structuredContent"].clone();
    assert_eq!(
        (
            &e["problems"][0]["path"],
            &e["problems"][0]["problem"],
            &e["fix"]["kind"]
        ),
        (&json!("items[0].start"), &json!("unknown"), &json!("call")),
        "{e}"
    );
    assert!(
        e["fix"]["call"]["arguments"]["items"][0]
            .get("start")
            .is_none(),
        "{e}"
    );
    assert!(
        e["fix"]["why"]
            .as_str()
            .unwrap()
            .contains("problems[].allowed"),
        "{e}"
    );
    let created = guess(&w, "atm_task_create", args);
    assert_eq!(created["entity_count"], json!(1), "{created}");

    // 与别的参数冲突的也是去掉，不是补上：health 只用于项目进度，complete 之类的复合操作不能接管过期领取。
    for (tool, args, param) in [
        (
            "atm_progress_add",
            json!({"session": w.session, "task_key": w.task, "summary": "s", "health": "AT_RISK"}),
            "health",
        ),
        // 不认识的参数和冲突叠在一起：一次都去掉。
        (
            "atm_progress_add",
            json!({"session": w.session, "summary": "s", "percent": 50, "zzzzzz": 1}),
            "percent",
        ),
        (
            "atm_task_patch",
            json!({"session": w.session, "task_key": w.task, "operation": "verify_and_complete", "takeover_stale": true}),
            "takeover_stale",
        ),
    ] {
        let e = call(&w, "core", tool, args.clone())["structuredContent"].clone();
        assert_eq!(e["fix"]["kind"], json!("call"), "{tool}: {e}");
        assert!(
            e["fix"]["call"]["arguments"].get(param).is_none(),
            "{tool}: {e}"
        );
        assert!(
            e["fix"]["why"]
                .as_str()
                .unwrap()
                .contains(&format!("`{param}` 与别的参数冲突")),
            "{tool}: {e}"
        );
        guess(&w, tool, args);
    }

    // 单条顶层写法：路径就是 `blocked_reason`。
    let version = call(
        &w,
        "core",
        "atm_task_get",
        json!({"project": w.project, "task_key": w.task}),
    )["structuredContent"]["version"]
        .clone();
    let args = json!({"session": w.session, "task_key": w.task, "operation": "edit",
        "expected_version": version, "title": "又改了一次", "blocked_reason": "等人"});
    let e = call(&w, "core", "atm_task_patch", args.clone())["structuredContent"].clone();
    assert_eq!(
        (&e["problems"][0]["path"], &e["fix"]["kind"]),
        (&json!("blocked_reason"), &json!("call")),
        "{e}"
    );
    assert!(
        e["fix"]["call"]["arguments"]
            .get("blocked_reason")
            .is_none(),
        "{e}"
    );
    guess(&w, "atm_task_patch", args);

    // 去掉不收的参数之后才露出来的组合规则问题（顶层 patch 缺 operation）：并进 problems，
    // add_param 指向 operation，而不是那个不收的参数。
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": w.session, "task_key": w.task, "zzzzzzzzzzzz": 1}),
    )["structuredContent"]
        .clone();
    let paths: Vec<&str> = e["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["path"].as_str().unwrap())
        .collect();
    assert!(
        paths.contains(&"operation") && paths.contains(&"zzzzzzzzzzzz"),
        "{e}"
    );
    assert_eq!(
        (&e["fix"]["kind"], &e["fix"]["param"]),
        (&json!("add_param"), &json!("operation")),
        "{e}"
    );

    // 还有别的问题：add_param 指向写错的值，不指向排在前面的不收参数。
    let e = call(
        &w,
        "core",
        "atm_brief",
        json!({"session": w.session, "aaaa": 1, "max_chars": "很多"}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["problems"][0]["path"], json!("aaaa"), "{e}");
    assert_eq!(
        (&e["fix"]["kind"], &e["fix"]["param"]),
        (&json!("add_param"), &json!("max_chars")),
        "{e}"
    );
}

/// 一条猜错的调用：直接成功，或者照 fix.call 执行一次就成功。返回最终成功的结果。
fn guess(w: &World, tool: &str, args: Value) -> Value {
    let r = call(w, profile_of(tool), tool, args.clone());
    if r["isError"] != json!(true) {
        return r["structuredContent"].clone();
    }
    let e = &r["structuredContent"];
    assert_eq!(
        e["fix"]["kind"],
        json!("call"),
        "U-3：{tool} {args} 既没有直接成功，也没有给出可执行的 fix：{e}"
    );
    let c = &e["fix"]["call"];
    let name = c["name"].as_str().unwrap();
    let again = call(w, profile_of(name), name, c["arguments"].clone());
    assert_ne!(
        again["isError"],
        json!(true),
        "U-3：{tool} {args} 的 fix.call 执行一次没有成功：{c}\n{again}"
    );
    again["structuredContent"].clone()
}

/// U-3 猜错语料：11 §1.1 的猜错，加上别名与大小写的变体。
#[test]
fn u3_guesses_succeed_directly_or_after_one_fix() {
    let w = world("fix-u3");
    let s = w.session.clone();
    // W3：不写 client_ref、依赖写序号、默认就是 READY。
    let created = guess(
        &w,
        "atm_task_create",
        json!({"session": s, "items": [{"title": "甲"}, {"title": "乙", "depends_on": ["1"]},
               {"title": "带检查项", "checklist": [{"title": "一"}, {"title": "二"}]}]}),
    );
    let a = created["refs"]["1"].as_str().unwrap().to_owned();
    let c = created["refs"]["3"].as_str().unwrap().to_owned();
    let ids: Vec<String> = created["checklist"][&c]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    // 新目录里先想好了项目代码：照 fix 不带 project 再来一次，就按目录建好。
    let cwd = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("fix-u3-new");
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let begun = guess(
        &w,
        "atm_begin",
        json!({"agent_id": "claude-code", "cwd": cwd, "project": "NOPE", "allow_project_create": true}),
    );
    assert_eq!(begun["project_created"], json!(true), "{begun}");
    // 参数名猜法：key、content、details、work_item_key；枚举大小写。
    guess(&w, "atm_task_get", json!({"project": w.project, "key": a}));
    // 展示上限猜大了：fix.call 是夹到上限的同一调用。
    let found = guess(
        &w,
        "atm_search",
        json!({"project": w.project, "list": "records", "limit": 50}),
    );
    assert!(found.is_object(), "{found}");
    guess(
        &w,
        "atm_task_get",
        json!({"project": w.project, "task_key": a, "last_progress": 99}),
    );
    // 习惯性地处处带 session：列表与全文搜索用不上，照收。
    guess(
        &w,
        "atm_search",
        json!({"project": w.project, "session": s, "list": "records"}),
    );
    guess(
        &w,
        "atm_search",
        json!({"project": w.project, "session": s, "query": "甲"}),
    );
    // 带着 session 又把 limit 猜大了：一次 fix 就好。
    guess(
        &w,
        "atm_search",
        json!({"project": w.project, "session": s, "list": "records", "limit": 50}),
    );
    guess(
        &w,
        "atm_progress_add",
        json!({"session": s, "work_item_key": a, "content": "开个头"}),
    );
    guess(
        &w,
        "atm_record",
        json!({"session": s, "kind": "decision", "title": "定了", "summary": "用 Rust", "details": "长说明"}),
    );
    // W4：claim 与 start 同批都写同一个版本。
    guess(
        &w,
        "atm_task_patch",
        json!({"session": s, "items": [
            {"task_key": w.task, "operation": "claim", "expected_version": 1},
            {"task_key": w.task, "operation": "start", "expected_version": 1},
        ]}),
    );
    // W4：progress 推高了版本，拿旧版本去 complete。
    let before = guess(
        &w,
        "atm_task_get",
        json!({"project": w.project, "task_key": w.task}),
    )["version"]
        .as_i64()
        .unwrap();
    guess(
        &w,
        "atm_progress_add",
        json!({"session": s, "task_key": w.task, "summary": "快好了"}),
    );
    guess(
        &w,
        "atm_task_patch",
        json!({"session": s, "task_key": w.task, "op": "COMPLETE", "expected_version": before}),
    );
    // W4：从没开工的任务直接 complete；W6：在 READY 上 wait_user。
    guess(
        &w,
        "atm_task_patch",
        json!({"session": s, "task_key": a, "operation": "complete"}),
    );
    let b = created["refs"]["2"].as_str().unwrap().to_owned();
    guess(
        &w,
        "atm_task_patch",
        json!({"session": s, "task_key": b, "operation": "wait_user", "waiting_for": "用户确认"}),
    );
    // 检查项：拿任务版本当检查项版本（旧名 checklist_single）。
    guess(
        &w,
        "atm_task_patch",
        json!({"session": s, "task_key": c, "operation": "claim", "expected_version": 1}),
    );
    let task_version = guess(
        &w,
        "atm_task_get",
        json!({"project": w.project, "task_key": c}),
    )["version"]
        .clone();
    guess(
        &w,
        "atm_task_patch",
        json!({"session": s, "task_key": c, "operation": "checklist_single", "expected_version": task_version,
               "checklist_items": [{"id": ids[0], "status": "DONE"}]}),
    );
    // 逐条带了过期的检查项版本（又一种猜法）：换上当前版本，逐条的旧版本作废。
    guess(
        &w,
        "atm_task_patch",
        json!({"session": s, "task_key": c, "operation": "checklist",
               "checklist": [{"item": ids[0], "status": "DONE", "expected_checklist_version": 7}]}),
    );
    // edit 不带版本。
    guess(
        &w,
        "atm_task_patch",
        json!({"session": s, "task_key": c, "operation": "edit", "title": "改个名"}),
    );
    // 键名拼错（能按 did_you_mean 更正）。
    guess(
        &w,
        "atm_task_patch",
        json!({"session": s, "task_key": c, "opration": "start"}),
    );
    // 完成门：还有一项检查项没勾就 complete，fix 是预填了检查项的同一个 complete。
    let args = json!({"session": s, "task_key": c, "operation": "complete"});
    let gate = call(&w, "core", "atm_task_patch", args.clone())["structuredContent"].clone();
    assert_eq!(gate["code"], json!("COMPLETION_GATE_FAILED"), "{gate}");
    assert_eq!(
        gate["fix"]["call"]["arguments"]["checklist"],
        json!([{"item": ids[1], "status": "DONE"}]),
        "{gate}"
    );
    guess(&w, "atm_task_patch", args);
    // W9：end 不写 outcome。
    let ended = guess(&w, "atm_end", json!({"session": s, "summary": "收工"}));
    assert_eq!(ended["outcome"], json!("paused"), "还领着任务：{ended}");
}

/// 生成的调用过不了 schema 时退回兜底，并在 details 里标出 fix_degraded（U-4 的动态检查以它为红）。
#[test]
fn degraded_fixes_fall_back_and_are_flagged() {
    let w = world("fix-degraded");
    let agent = Principal::authenticated_agent(None);
    let tool = tools::find("atm_task_get").unwrap();
    let args = match json!({"project": w.project, "task_key": w.task}) {
        Value::Object(m) => m,
        _ => unreachable!(),
    };
    // did_you_mean 是一个超出 project 上限的代码：「换成它重发」过不了 schema。
    let e = DomainError::new(ErrorCode::PROJECT_NOT_FOUND, "没有这个项目")
        .detail("did_you_mean", json!(["X".repeat(30)]));
    let ctx = Ctx {
        svc: &w.svc,
        principal: &agent,
        tool,
        args: &args,
    };
    let v = serde_json::to_value(fix::envelope(e, Committed::No, &ctx)).unwrap();
    assert_eq!(v["details"]["fix_degraded"], json!(true), "{v}");
    assert!(fix::check(&v).is_err(), "降级必须被动态检查抓到：{v}");
    // 兜底本身仍然是能执行的出路。
    let kind = v["fix"]["kind"].as_str().unwrap();
    assert_ne!(kind, "none", "{v}");
    if let Some(c) = v["fix"].get("call") {
        let name = c["name"].as_str().unwrap();
        assert!(
            tools::find(name).unwrap().validate(&c["arguments"]).is_ok(),
            "{v}"
        );
    }
}

/// 排不上队（STORE_BUSY）：一行都没执行，wait 带着原样的同一调用。
#[test]
fn busy_calls_wait_with_the_same_call() {
    let calls = atm_http::Calls::new(1, std::time::Duration::from_millis(200));
    let w = world_with("fix-busy", calls.clone());
    let hold = calls.clone();
    w._rt.spawn(async move {
        let _ = hold
            .run(|| std::thread::sleep(std::time::Duration::from_millis(1500)))
            .await;
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    let args = json!({"project": w.project, "task_key": w.task});
    let r = call(&w, "core", "atm_task_get", args.clone());
    let e = &r["structuredContent"];
    assert_eq!(e["code"], json!("STORE_BUSY"), "{e}");
    assert_eq!(e["fix"]["kind"], json!("wait"));
    assert_eq!(
        e["fix"]["call"],
        json!({"name": "atm_task_get", "arguments": args}),
        "{e}"
    );
}

/// ATM-T-1211：收尾少试错。等待中的任务直接 complete：服务先补 start，一次就 DONE。阻塞中的任务
/// 直接 complete：fix 是一次原子的 [start, complete]，原 complete 的 note 照留，照抄执行一次就 DONE。
/// 卡在前置或子任务上：fix 按 key 列出它们（带版本）。
#[test]
fn completion_gates_point_at_one_call_or_at_the_blocking_tasks() {
    let w = world("fix-gates");
    let s = w.session.clone();
    let mk = |title: &str, extra: Value| -> String {
        let mut item = json!({"title": title});
        if let (Value::Object(m), Value::Object(x)) = (&mut item, extra) {
            m.extend(x);
        }
        call(
            &w,
            "core",
            "atm_task_create",
            json!({"session": s, "items": [item]}),
        )["structuredContent"]["entities"][0]["key"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let version = |k: &str| -> i64 {
        call(
            &w,
            "core",
            "atm_task_get",
            json!({"session": s, "task_key": k}),
        )["structuredContent"]["version"]
            .as_i64()
            .unwrap()
    };
    // 等待中：complete 自己补 start（等待不建 blocker，start 不会顺手解除拦截条件）。
    for (op, waiting_for) in [("wait_user", "等确认"), ("wait_agent", "等别的 Agent")] {
        let k = mk(op, json!({}));
        call(
            &w,
            "core",
            "atm_task_patch",
            json!({"session": s, "task_key": k, "operation": op, "waiting_for": waiting_for}),
        );
        let r = call(
            &w,
            "core",
            "atm_task_patch",
            json!({"session": s, "task_key": k, "operation": "complete", "note": "做完了"}),
        );
        let done = &r["structuredContent"];
        assert_eq!(done["entities"][0]["status"], json!("DONE"), "{op}: {r}");
        assert_eq!(
            done["auto_applied"][0]["operations"],
            json!(["start"]),
            "{op}: {r}"
        );
    }
    // 阻塞中：不补 start（start 会解除 ACTIVE blocker）。三种写法：不带版本、顶层带版本、
    // 单元素 items 带版本（peer r1 P1-01）。
    for n in 0..3 {
        let k = mk("block", json!({}));
        call(
            &w,
            "core",
            "atm_task_patch",
            json!({"session": s, "task_key": k, "operation": "block", "blocked_reason": "卡住"}),
        );
        let v = version(&k);
        let complete = match n {
            0 => json!({"session": s, "task_key": k, "operation": "complete", "note": "做完了"}),
            1 => {
                json!({"session": s, "task_key": k, "operation": "complete", "note": "做完了", "expected_version": v})
            }
            _ => {
                json!({"session": s, "items": [{"task_key": k, "operation": "complete", "note": "做完了", "expected_version": v}]})
            }
        };
        let e = call(&w, "core", "atm_task_patch", complete)["structuredContent"].clone();
        assert_eq!(e["code"], json!("COMPLETION_GATE_FAILED"), "{e}");
        let fix = &e["fix"]["call"];
        let items = fix["arguments"]["items"].as_array().unwrap();
        assert_eq!(
            (
                &items[0]["operation"],
                &items[1]["operation"],
                &items[1]["note"]
            ),
            (&json!("start"), &json!("complete"), &json!("做完了")),
            "{e}"
        );
        assert!(
            items[1].get("expected_version").is_none(),
            "版本只放在 start 上：{e}"
        );
        if n > 0 {
            assert_eq!(items[0]["expected_version"], json!(v), "{e}");
        }
        let done = call(
            &w,
            "core",
            fix["name"].as_str().unwrap(),
            fix["arguments"].clone(),
        );
        assert_eq!(
            done["structuredContent"]["entities"][0]["status"],
            json!("DONE"),
            "{done}"
        );
    }
    // 过期的起始版本不能被悄悄放行：fix 照样带着它，执行时 VERSION_CONFLICT。
    let k = mk("过期", json!({}));
    call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": s, "task_key": k, "operation": "block", "blocked_reason": "卡住"}),
    );
    let stale = version(&k) - 1;
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": s, "task_key": k, "operation": "complete", "expected_version": stale}),
    )["structuredContent"]
        .clone();
    if e["code"] == json!("COMPLETION_GATE_FAILED") {
        let fix = &e["fix"]["call"];
        let r = call(
            &w,
            "core",
            fix["name"].as_str().unwrap(),
            fix["arguments"].clone(),
        );
        assert_eq!(
            r["structuredContent"]["code"],
            json!("VERSION_CONFLICT"),
            "{r}"
        );
    } else {
        assert_eq!(e["code"], json!("VERSION_CONFLICT"), "{e}");
    }
    let d = mk("前置", json!({}));
    let c = mk("后置", json!({"depends_on": [d]}));
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": s, "task_key": c, "operation": "complete"}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["code"], json!("DEPENDENCY_NOT_READY"), "{e}");
    assert_eq!(
        (&e["fix"]["kind"], &e["fix"]["call"]["arguments"]["query"]),
        (&json!("reread"), &json!(d)),
        "{e}"
    );
    let listed = call(
        &w,
        "core",
        "atm_task_list",
        e["fix"]["call"]["arguments"].clone(),
    );
    let item = &listed["structuredContent"]["items"][0];
    assert_eq!(item["key"], json!(d), "{listed}");
    assert!(item["version"].is_number(), "{listed}");
    let epic = mk("史诗", json!({"type": "EPIC"}));
    let child = mk("子", json!({"parent": epic}));
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": s, "task_key": epic, "operation": "complete"}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["fix"]["call"]["arguments"]["query"], json!(child), "{e}");
}

/// peer r2 P2-05：别的会话领着、租约已过期的阻塞中任务，带 takeover_stale 直接 complete：fix 把接管意图与
/// 起始版本一起放在 start 上，照抄执行一次就 DONE；不带接管意图的 complete 过不了领取保护。
/// 等待中的同类任务 complete 自己补 start，先过领取保护：不带接管意图就被拒，fix 显式写上 takeover_stale。
#[test]
fn the_atomic_complete_fix_carries_takeover_to_start() {
    let w = world("fix-takeover");
    let s = w.session.clone();
    let old = call_as(
        &w,
        Some("919:1@local-agent-mode-x"),
        "core",
        "atm_begin",
        json!({"project": w.project, "resume": false, "brief": "none", "agent_id": "claude-code"}),
    )["structuredContent"]["session"]
        .as_str()
        .unwrap()
        .to_owned();
    let k = call(
        &w,
        "core",
        "atm_task_create",
        json!({"session": s, "items": [{"title": "被搁下的"}]}),
    )["structuredContent"]["entities"][0]["key"]
        .as_str()
        .unwrap()
        .to_owned();
    for args in [
        json!({"session": old, "task_key": k, "operation": "start"}),
        json!({"session": old, "task_key": k, "operation": "block", "blocked_reason": "卡住"}),
    ] {
        let r = call(&w, "core", "atm_task_patch", args);
        assert_ne!(r["isError"], json!(true), "{r}");
    }
    let no: i64 = k.rsplit('-').next().unwrap().parse().unwrap();
    w.svc
        .store()
        .write(move |tx| {
            tx.execute(
                "UPDATE work_items SET claim_lease_until = '2000-01-01T00:00:00.000Z' WHERE local_no = ?1",
                [no],
            )
        })
        .unwrap();
    let v = call(
        &w,
        "core",
        "atm_task_get",
        json!({"session": s, "task_key": k}),
    )["structuredContent"]["version"]
        .as_i64()
        .unwrap();
    // 不带接管意图：fix 里的 start 也不带，照抄执行被领取保护挡下，不会悄悄接管。
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": s, "task_key": k, "operation": "complete", "expected_version": v}),
    )["structuredContent"]
        .clone();
    let fix = &e["fix"]["call"];
    assert!(
        fix["arguments"]["items"][0].get("takeover_stale").is_none(),
        "{e}"
    );
    let r = call(
        &w,
        "core",
        fix["name"].as_str().unwrap(),
        fix["arguments"].clone(),
    );
    assert_eq!(r["isError"], json!(true), "{r}");
    assert_eq!(
        call(
            &w,
            "core",
            "atm_task_get",
            json!({"session": s, "task_key": k})
        )["structuredContent"]["status"],
        json!("BLOCKED")
    );
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": s, "task_key": k, "operation": "complete", "expected_version": v,
               "takeover_stale": true, "note": "已处理"}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["code"], json!("COMPLETION_GATE_FAILED"), "{e}");
    let fix = &e["fix"]["call"];
    let items = fix["arguments"]["items"].as_array().unwrap();
    assert_eq!(
        (&items[0]["takeover_stale"], &items[0]["expected_version"]),
        (&json!(true), &json!(v)),
        "{e}"
    );
    assert!(items[1].get("takeover_stale").is_none(), "{e}");
    let done = call(
        &w,
        "core",
        fix["name"].as_str().unwrap(),
        fix["arguments"].clone(),
    );
    assert_eq!(
        done["structuredContent"]["entities"][0]["status"],
        json!("DONE"),
        "{done}"
    );
    // 等待中：没有门要过，领取保护直接挡下不带接管意图的 complete，任务原样不动。
    let k = call(
        &w,
        "core",
        "atm_task_create",
        json!({"session": s, "items": [{"title": "被搁下的等待"}]}),
    )["structuredContent"]["entities"][0]["key"]
        .as_str()
        .unwrap()
        .to_owned();
    for args in [
        json!({"session": old, "task_key": k, "operation": "start"}),
        json!({"session": old, "task_key": k, "operation": "wait_user", "waiting_for": "等确认"}),
    ] {
        let r = call(&w, "core", "atm_task_patch", args);
        assert_ne!(r["isError"], json!(true), "{r}");
    }
    let no: i64 = k.rsplit('-').next().unwrap().parse().unwrap();
    w.svc
        .store()
        .write(move |tx| {
            tx.execute(
                "UPDATE work_items SET claim_lease_until = '2000-01-01T00:00:00.000Z' WHERE local_no = ?1",
                [no],
            )
        })
        .unwrap();
    let v = call(
        &w,
        "core",
        "atm_task_get",
        json!({"session": s, "task_key": k}),
    )["structuredContent"]["version"]
        .as_i64()
        .unwrap();
    let e = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": s, "task_key": k, "operation": "complete", "expected_version": v}),
    )["structuredContent"]
        .clone();
    assert_eq!(
        (&e["code"], &e["committed"], &e["state"]["status"]),
        (
            &json!("TASK_ALREADY_CLAIMED"),
            &json!(false),
            &json!("WAITING_USER")
        ),
        "{e}"
    );
    let fix = &e["fix"]["call"];
    assert_eq!(fix["arguments"]["takeover_stale"], json!(true), "{e}");
    let done = call(
        &w,
        "core",
        fix["name"].as_str().unwrap(),
        fix["arguments"].clone(),
    );
    assert_eq!(
        done["structuredContent"]["entities"][0]["status"],
        json!("DONE"),
        "{done}"
    );
}

/// AGENT-7：收尾之后又补一句。SESSION_CLOSED 的 fix 原样执行一次就开出后继，再写就成功；
/// 以前照 fix 走会先撞上 SESSION_NOT_RETIRED，多绕一圈。
#[test]
fn writing_after_a_normal_end_takes_one_fix() {
    let w = world("fix-after-end");
    let ended = call(
        &w,
        "core",
        "atm_end",
        json!({"session": w.session, "outcome": "completed", "summary": "做完了"}),
    );
    assert_ne!(ended["isError"], json!(true), "{ended}");
    let record = |session: &Value| {
        call(
            &w,
            "core",
            "atm_record",
            json!({"session": session, "kind": "FACT", "title": "补一句", "summary": "收尾后想起来的"}),
        )
    };
    let e = record(&json!(w.session))["structuredContent"].clone();
    assert_eq!(e["code"], json!("SESSION_CLOSED"), "{e}");
    let fix = &e["fix"]["call"];
    assert_eq!(fix["name"], json!("atm_begin"), "{e}");
    let begun = call(&w, "core", "atm_begin", fix["arguments"].clone());
    assert_ne!(begun["isError"], json!(true), "{begun}");
    let begun = &begun["structuredContent"];
    assert_eq!(begun["outcome"], json!("SUCCESSOR"), "{begun}");
    assert_eq!(begun["predecessor_session_id"], json!(w.session), "{begun}");
    let done = record(&begun["session"]);
    assert_ne!(done["isError"], json!(true), "{done}");
}

/// 评审 1317 r1 R1-3：复核会话收尾后补写，fix 要带着 REVIEWER 开后继；要接续的会话根本不存在时，fix 不再带着它。
#[test]
fn begin_fixes_keep_the_role_and_drop_a_missing_predecessor() {
    let w = world("fix-begin-role");
    let begun = call(
        &w,
        "core",
        "atm_begin",
        json!({"agent_id": "codex", "project": w.project, "role": "REVIEWER", "resume": false, "brief": "none"}),
    );
    let session = begun["structuredContent"]["session"].clone();
    call(
        &w,
        "core",
        "atm_end",
        json!({"session": session, "outcome": "completed", "summary": "审完了"}),
    );
    let e = call(
        &w,
        "core",
        "atm_record",
        json!({"session": session, "kind": "FACT", "title": "补一句", "summary": "收尾后想起来的"}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["code"], json!("SESSION_CLOSED"), "{e}");
    let again = call(
        &w,
        "core",
        "atm_begin",
        e["fix"]["call"]["arguments"].clone(),
    );
    assert_eq!(
        again["structuredContent"]["outcome"],
        json!("SUCCESSOR"),
        "{e} -> {again}"
    );

    let e = call(
        &w,
        "core",
        "atm_begin",
        json!({"agent_id": "codex", "project": w.project, "brief": "none",
               "predecessor_session_id": "01AAAAAAAAAAAAAAAAAAAAAAAA"}),
    )["structuredContent"]
        .clone();
    assert_eq!(e["code"], json!("SESSION_NOT_FOUND"), "{e}");
    let again = call(
        &w,
        "core",
        "atm_begin",
        e["fix"]["call"]["arguments"].clone(),
    );
    assert_ne!(again["isError"], json!(true), "{e} -> {again}");
}

/// AGENT-9：note 每种操作都收（以前 edit、verify、wait_user、review_submit 等报「参数不合法」，照 fix 重发就把
/// 那句说明丢了）。这里走 MCP 参数映射，逐项行为在服务层的用例里。
#[test]
fn notes_are_accepted_by_every_patch_operation() {
    let w = world("fix-note");
    let patch = |mut args: Value| {
        args["session"] = json!(w.session);
        args["task_key"] = json!(w.task);
        let r = call(&w, "core", "atm_task_patch", args.clone());
        assert_ne!(r["isError"], json!(true), "{args}: {r}");
        r["structuredContent"].clone()
    };
    let version = |ack: &Value| ack["entities"][0]["version"].clone();
    let ack = patch(json!({"operation": "verify", "note": "请人验"}));
    let ack = patch(
        json!({"operation": "edit", "expected_version": version(&ack),
                           "title": "改过的标题", "note": "改了标题"}),
    );
    let ack = patch(
        json!({"operation": "reopen", "expected_version": version(&ack), "note": "还差一点"}),
    );
    patch(json!({"operation": "wait_user", "waiting_for": "拍板", "note": "两个方案"}));
    patch(json!({"operation": "start"}));
    patch(json!({"operation": "verify_and_complete", "note": "验过了"}));
    assert!(version(&ack).is_i64());
    let trail = call(
        &w,
        "core",
        "atm_delta",
        json!({"project": w.project, "since_seq": 0, "types": ["work.progressed"], "limit": 50}),
    )["structuredContent"]
        .to_string();
    for note in ["请人验", "改了标题", "还差一点", "两个方案", "验过了"] {
        assert!(trail.contains(note), "{note}: {trail}");
    }
}

/// ATM-T-1280：会报 SESSION_REQUIRED 的读工具（不带 project 也不带 session），照 fix 补一次就成功。
/// fix 只指向工具发布了的参数（`fix::check` 的守卫）；atm_task_get 以前把 session 藏起来不发布，现在按编号里的
/// 项目读，不再走到这里。
#[test]
fn following_the_session_required_fix_once_succeeds() {
    let w = world("fix-session-required");
    let cases = [
        ("core", "atm_brief", json!({})),
        ("core", "atm_task_list", json!({})),
        ("core", "atm_delta", json!({})),
    ];
    for (profile, tool, args) in cases {
        let r = call(&w, profile, tool, args.clone());
        let e = &r["structuredContent"];
        assert_eq!(e["code"], json!("SESSION_REQUIRED"), "{tool}: {r}");
        assert_eq!(e["fix"]["kind"], json!("add_param"), "{tool}: {e}");
        let param = e["fix"]["param"].as_str().unwrap();
        let value = match param {
            "session" => &w.session,
            "project" => &w.project,
            other => panic!("{tool}: unexpected param {other}"),
        };
        let mut fixed = args.clone();
        fixed[param] = json!(value);
        let again = call(&w, profile, tool, fixed);
        assert_ne!(
            again["isError"],
            json!(true),
            "{tool} after adding {param}: {again}"
        );
    }
}
