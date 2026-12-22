//! W4c MCP 协议核心与读工具，经真实监听器与真实服务：initialize、通知、tools/list、tools/call、
//! 协议错误、参数校验信封、project 按 session 推出、对账视图、读时续租。

mod support;

use atm_domain::error::{Committed, DomainError, Envelope, ErrorCode, Fix};
use atm_domain::principal::Principal;
use atm_http::mcp::{DETAILS_TEXT_MAX, tool_result};
use atm_http::tools::PROFILES;
use atm_service::work::Target;
use serde_json::{Value, json};
use support::*;

/// initialize：协议版本协商、能力、serverInfo、各 profile 的 instructions；通知 202；ping。
#[test]
fn initialize_negotiates_and_notifications_are_accepted() {
    let w = world("mcp-initialize");
    let r = rpc(
        &w,
        "core",
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "claude-code", "version": "2"}}),
    );
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(r["result"]["capabilities"], json!({"tools": {}}));
    assert_eq!(r["result"]["serverInfo"]["name"], "ayanami-task-manager");
    assert!(
        r["result"]["instructions"]
            .as_str()
            .unwrap()
            .starts_with("MCP surface v6 · core")
    );
    let r = rpc(
        &w,
        "memory",
        "initialize",
        json!({"protocolVersion": "1999-01-01"}),
    );
    assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
    assert!(
        r["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("memory")
    );
    let (status, body) = http(
        w.port,
        "POST",
        "/mcp/core",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    );
    assert_eq!((status, body.as_str()), (202, ""));
    assert_eq!(rpc(&w, "core", "ping", json!({}))["result"], json!({}));
}

/// tools/list 与快照同源；GET / DELETE 405；协议错误走 JSON-RPC error。
#[test]
fn listing_and_protocol_errors() {
    let w = world("mcp-protocol");
    for p in &PROFILES {
        let listed = rpc(&w, p.name, "tools/list", json!({}))["result"]["tools"].clone();
        assert_eq!(listed, Value::Array(p.tools_json()), "{}", p.name);
    }
    for method in ["GET", "DELETE"] {
        let (status, body) = http(w.port, method, "/mcp/core", "");
        assert_eq!(status, 405, "{body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["code"],
            "METHOD_NOT_ALLOWED"
        );
    }
    let r = rpc(&w, "core", "resources/list", json!({}));
    assert_eq!(r["error"]["code"], -32601);
    let r = rpc(
        &w,
        "memory",
        "tools/call",
        json!({"name": "atm_task_patch", "arguments": {}}),
    );
    assert_eq!(
        r["error"]["code"], -32602,
        "task_patch is not on memory: {r}"
    );
    let (status, body) = http(
        w.port,
        "POST",
        "/mcp/core",
        r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
    );
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        -32600
    );
    let (_, body) = http(
        w.port,
        "POST",
        "/mcp/core",
        r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
    );
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        -32600
    );
    let (_, body) = http(w.port, "POST", "/mcp/core", r#"{"jsonrpc":"2.0","id":1,"#);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        -32700
    );
}

/// 读工具成功：别名改名，结果同时在 structuredContent 与 content 文本里。
#[test]
fn read_tools_answer_with_structured_content() {
    let w = world("mcp-read");
    let r = call(
        &w,
        "core",
        "atm_task_get",
        json!({"key": w.task, "project_code": w.project.to_lowercase()}),
    );
    assert_eq!(r["isError"], Value::Null, "{r}");
    assert_eq!(r["structuredContent"]["key"], w.task.as_str(), "{r}");
    let text: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, r["structuredContent"]);
    let r = call(
        &w,
        "core",
        "atm_task_list",
        json!({"project": w.project, "status": "open"}),
    );
    assert_eq!(
        r["structuredContent"]["items"][0]["key"],
        w.task.as_str(),
        "{r}"
    );
    let r = call(&w, "memory", "atm_search", json!({"query": w.task}));
    assert_eq!(r["isError"], Value::Null, "{r}");
    // 不发布的旧工具照常可调。
    let r = call(&w, "memory", "atm_delta", json!({"project": w.project}));
    assert_eq!(r["isError"], Value::Null, "{r}");
    // actions 上 core 工具照常可调（别名）。
    let r = call(
        &w,
        "actions",
        "atm_task_get",
        json!({"task_key": w.task, "project": w.project}),
    );
    assert_eq!(r["structuredContent"]["key"], w.task.as_str(), "{r}");
}

/// 参数错误是工具结果（isError）而不是协议错误：信封带 problems、committed:false，
/// 能自动更正时 fix.call 是更正后的完整调用，content 文本里也有 code 与 fix。
#[test]
fn invalid_arguments_come_back_as_an_envelope_with_a_fix() {
    let w = world("mcp-invalid");
    let r = call(
        &w,
        "core",
        "atm_task_get",
        json!({"taskkey": w.task, "project": w.project, "view": "ful"}),
    );
    assert_eq!(r["isError"], true, "{r}");
    let e = &r["structuredContent"];
    assert_eq!(
        (
            e["ok"].as_bool(),
            e["code"].as_str(),
            e["committed"].as_bool()
        ),
        (Some(false), Some("INVALID_ARGUMENT"), Some(false))
    );
    let problems: Vec<(&str, &str)> = e["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["path"].as_str().unwrap(),
                p["did_you_mean"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(problems, [("taskkey", "task_key"), ("view", "full")]);
    assert_eq!(e["fix"]["kind"], "call");
    assert_eq!(e["fix"]["call"]["name"], "atm_task_get");
    let fixed = e["fix"]["call"]["arguments"].clone();
    assert_eq!(
        fixed,
        json!({"task_key": w.task, "project": w.project, "view": "full"})
    );
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("INVALID_ARGUMENT: ") && text.contains("\"kind\":\"call\""),
        "{text}"
    );
    // fix.call 原样执行一次就成功（U-3 的形状）。
    let again = call(&w, "core", "atm_task_get", fixed);
    assert_eq!(again["isError"], Value::Null, "{again}");
}

/// 省略 project 时按 session 推出；两者都没有是 SESSION_REQUIRED。
#[test]
fn the_project_follows_the_session() {
    let w = world("mcp-scope");
    let r = call(&w, "core", "atm_brief", json!({"session": w.session}));
    assert_eq!(r["isError"], Value::Null, "{r}");
    assert_eq!(r["structuredContent"]["project"], w.project.as_str(), "{r}");
    let r = call(&w, "core", "atm_brief", json!({}));
    assert_eq!(r["structuredContent"]["code"], "SESSION_REQUIRED", "{r}");
    let r = call(
        &w,
        "core",
        "atm_task_list",
        json!({"session": w.session, "mine": true}),
    );
    assert_eq!(r["isError"], Value::Null, "{r}");
    let r = call(
        &w,
        "core",
        "atm_brief",
        json!({"session": "01NOSUCHSESSION0000000000"}),
    );
    assert_eq!(r["structuredContent"]["code"], "SESSION_NOT_FOUND", "{r}");
}

/// 承载多个对话的客户端没有默认会话。任务编号自己写着项目：读它不必先有 session，带着别的项目的 session
/// 也照编号读；本机没有编号里的项目时照旧报错。
#[test]
fn a_task_is_read_by_the_project_in_its_key() {
    const DESKTOP: &str = "4343:1700000000@claude-ai";
    let w = world("mcp-key-project");
    let get = |args: Value| call_as(&w, Some(DESKTOP), "core", "atm_task_get", args);
    // 另一个项目与它的会话、任务。
    let repo = w.dir.join("other");
    std::fs::create_dir_all(&repo).unwrap();
    let begun = call(
        &w,
        "core",
        "atm_begin",
        json!({"agent_id": "claude-code", "cwd": repo.to_str().unwrap(), "allow_project_create": true}),
    );
    let other = begun["structuredContent"]["project"].as_str().unwrap();
    let elsewhere = begun["structuredContent"]["session"].clone();
    assert_ne!(other, w.project);

    let r = get(json!({"task_key": w.task}));
    assert_eq!(r["structuredContent"]["key"], json!(w.task), "{r}");
    let r = get(json!({"task_key": w.task.to_lowercase(), "session": elsewhere}));
    assert_eq!(r["structuredContent"]["key"], json!(w.task), "{r}");
    // 编号里的项目在、任务不在：出路去那个项目里找，不是会话所在的项目。
    let r = get(json!({"task_key": format!("{}-T-9999", w.project), "session": elsewhere}));
    let e = &r["structuredContent"];
    assert_eq!(e["code"], "WORK_ITEM_NOT_FOUND", "{r}");
    assert_eq!(
        e["fix"]["call"]["arguments"]["project"],
        json!(w.project),
        "{r}"
    );
    // 本机没有这个项目：没有 session 就要 session，有就在它的项目里找，都报错。
    let r = get(json!({"task_key": "NOPE-T-0001"}));
    assert_eq!(r["structuredContent"]["code"], "SESSION_REQUIRED", "{r}");
    let r = get(json!({"task_key": "NOPE-T-0001", "session": w.session}));
    assert_eq!(r["structuredContent"]["code"], "WORK_ITEM_NOT_FOUND", "{r}");
}

/// begin 说「之后每次调用都带上 session」：搜索照做不能报错，结果与不带时一样。
#[test]
fn search_accepts_the_session_it_does_not_need() {
    let w = world("mcp-search-session");
    for args in [
        json!({"query": "第一个任务"}),
        json!({"query": "第一个任务", "project": w.project}),
        json!({"list": "sessions", "project": w.project}),
    ] {
        let plain = call(&w, "memory", "atm_search", args.clone());
        assert_ne!(plain["isError"], json!(true), "{args}: {plain}");
        let mut with_session = args.clone();
        with_session["session"] = json!(w.session);
        let r = call(&w, "memory", "atm_search", with_session);
        assert_ne!(r["isError"], json!(true), "{args}: {r}");
        assert_eq!(
            r["structuredContent"], plain["structuredContent"],
            "{args}: 结果应当相同"
        );
    }
}

/// 完成门没过时，文本里就有逐条原因：出路说「按 reasons 逐条处理」，只看得到文本的客户端也得有东西可照着做。
#[test]
fn the_error_text_lists_what_the_fix_refers_to() {
    let w = world("mcp-error-text");
    let created = call(
        &w,
        "core",
        "atm_task_create",
        json!({"session": w.session, "items": [{"title": "父"}, {"title": "子", "parent": "1"}]}),
    )["structuredContent"]["refs"]
        .clone();
    call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": w.session, "task_key": created["1"], "operation": "start"}),
    );
    let r = call(
        &w,
        "core",
        "atm_task_patch",
        json!({"session": w.session, "task_key": created["1"], "operation": "complete"}),
    );
    assert_eq!(r["structuredContent"]["code"], "COMPLETION_GATE_FAILED");
    let text = r["content"][0]["text"].as_str().unwrap();
    let child = created["2"].as_str().unwrap();
    assert!(
        text.contains("\nreasons:\n- {\"code\":\"CHILD_INCOMPLETE\"") && text.contains(child),
        "{text}"
    );
}

/// 文本只挑出路要靠它的几项 details，总长有上限，放不下时说还有多少。
#[test]
fn the_error_text_takes_a_bounded_part_of_the_details() {
    let text = |e: DomainError| {
        let r = tool_result(Err(Envelope::new(e, Committed::No, None, Fix::None)));
        r["content"][0]["text"].as_str().unwrap().to_owned()
    };
    let mismatch = text(
        DomainError::new(ErrorCode::CANDIDATE_HASH_MISMATCH, "m")
            .detail("missing", json!(["src"]))
            .detail("extra", json!(["lib"]))
            .detail("mismatch", json!([]))
            .detail("request", json!({"key": "ATM-RR-1"})),
    );
    assert!(
        mismatch.contains("missing（") && mismatch.contains("- \"src\""),
        "{mismatch}"
    );
    assert!(
        mismatch.contains("extra（") && mismatch.contains("- \"lib\""),
        "{mismatch}"
    );
    assert!(
        !mismatch.contains("mismatch（") && !mismatch.contains("ATM-RR-1"),
        "{mismatch}"
    );
    let reasons: Vec<Value> = (0..60)
        .map(|i| json!({"code": "CHECKLIST_INCOMPLETE", "checklist_id": format!("C{i}"), "status": "TODO"}))
        .collect();
    let e = DomainError::new(ErrorCode::COMPLETION_GATE_FAILED, "m").detail("reasons", reasons);
    let long = text(e);
    let details = long.split_once("\nreasons:").unwrap().1;
    assert!(details.chars().count() <= DETAILS_TEXT_MAX + 20, "{long}");
    let shown = details.matches("CHECKLIST_INCOMPLETE").count();
    assert!(shown > 5, "{long}");
    assert!(
        details.ends_with(&format!("（还有 {} 行没列出）", 60 - shown)),
        "{long}"
    );
}

/// view=reconcile 经 task_list 走对账视图。
#[test]
fn task_list_serves_the_reconcile_view() {
    let w = world("mcp-reconcile");
    let r = call(
        &w,
        "core",
        "atm_task_list",
        json!({"project": w.project, "view": "reconcile", "include_active": true}),
    );
    let v = &r["structuredContent"];
    assert_eq!(v["view"], "reconcile", "{r}");
    assert_eq!(v["items"][0]["task_key"], w.task.as_str());
    assert_eq!(v["counts"]["ACTIVE"], 1);
}

/// owner 的读也续租（R11 P3）：带自己 session 的读把过期前的租约推到 now+10 分钟；不带 session 的读不写。
#[test]
fn owner_reads_renew_the_lease() {
    let w = world("mcp-renew");
    let agent = Principal::authenticated_agent(None);
    w.svc
        .patch_work_items(
            &agent,
            &Target::new(&w.project_id, Some(&w.session), "start-1"),
            vec![atm_service::work::PatchItem::new(
                &w.task,
                atm_domain::work::Operation::Start,
            )],
        )
        .unwrap();
    let lease = |w: &World| -> String {
        let no: i64 = w.task.rsplit('-').next().unwrap().parse().unwrap();
        w.svc
            .store()
            .read(|tx| {
                tx.query_row(
                    "SELECT claim_lease_until FROM work_items WHERE local_no = ?1",
                    [no],
                    |r| r.get(0),
                )
            })
            .unwrap()
    };
    let old = "2000-01-01T00:00:00.000Z";
    w.svc
        .store()
        .write(move |tx| {
            tx.execute_batch(&format!(
                "UPDATE work_items SET claim_lease_until = '{old}'"
            ))
        })
        .unwrap();
    call(
        &w,
        "core",
        "atm_task_get",
        json!({"task_key": w.task, "project": w.project}),
    );
    assert_eq!(lease(&w), old, "a read without a session must not write");
    call(
        &w,
        "core",
        "atm_task_get",
        json!({"task_key": w.task, "project": w.project, "session": w.session}),
    );
    let renewed = lease(&w);
    assert!(renewed.as_str() > "2026-01-01", "{renewed}");
}

/// ATM-T-1207：project 写 * 跨全部项目，不用先 begin，默认按更新时间倒序；要别的排序明确拒绝。
#[test]
fn task_list_star_lists_every_project() {
    let w = world("mcp-star");
    let r = call(&w, "core", "atm_task_list", json!({"project": "*"}));
    let v = &r["structuredContent"];
    assert_eq!(
        (&v["project"], &v["sort"]),
        (&json!("*"), &json!("updated_desc")),
        "{r}"
    );
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["key"] == json!(w.task) && i["project"] == json!(w.project)),
        "{r}"
    );
    let r = call(
        &w,
        "core",
        "atm_task_list",
        json!({"project": "*", "sort": "priority"}),
    );
    assert_eq!(
        r["structuredContent"]["code"],
        json!("INVALID_ARGUMENT"),
        "{r}"
    );
}

/// outputSchema 的最小校验器：type（单个或数组）、properties（出现的字段才查）、items。
fn conforms(schema: &Value, v: &Value, path: &str) -> Result<(), String> {
    if let Some(ty) = schema.get("type") {
        let kinds: Vec<&str> = match ty {
            Value::String(s) => vec![s.as_str()],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => return Err(format!("{path}: type 写法不对")),
        };
        let ok = kinds.iter().any(|k| match *k {
            "string" => v.is_string(),
            "integer" => v.is_i64() || v.is_u64(),
            "number" => v.is_number(),
            "boolean" => v.is_boolean(),
            "object" => v.is_object(),
            "array" => v.is_array(),
            "null" => v.is_null(),
            _ => false,
        });
        if !ok {
            return Err(format!("{path}: 要 {kinds:?}，实际是 {v}"));
        }
    }
    if let (Some(Value::Object(props)), Value::Object(obj)) = (schema.get("properties"), v) {
        for (k, sub) in props {
            if let Some(x) = obj.get(k) {
                conforms(sub, x, &format!("{path}.{k}"))?;
            }
        }
    }
    if let (Some(items), Value::Array(list)) = (schema.get("items"), v) {
        for (n, x) in list.iter().enumerate() {
            conforms(items, x, &format!("{path}[{n}]"))?;
        }
    }
    Ok(())
}

/// ATM-T-1205：读工具发布 outputSchema；各种真实返回（不同视图、field_mask、截断、跨项目、按 key、
/// 对账视图、最近进度，以及出错时的信封）都符合它。没有 outputSchema 的工具不发布。
#[test]
fn read_tools_publish_output_schemas_their_results_conform_to() {
    let w = world("mcp-output");
    let s = w.session.clone();
    call(
        &w,
        "core",
        "atm_progress_add",
        json!({"session": s, "task_key": w.task, "summary": "进展"}),
    );
    let listed = rpc_as(&w, None, "core", "tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap().clone();
    let schema_of = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"] == json!(name))
            .and_then(|t| t.get("outputSchema"))
            .cloned()
    };
    for t in &tools {
        let name = t["name"].as_str().unwrap();
        assert_eq!(
            t.get("outputSchema").is_some(),
            matches!(name, "atm_task_list" | "atm_task_get" | "atm_brief"),
            "{name}"
        );
    }
    // 每个样本写明预期（peer r1 P2-01）：Ok 带一个对结果形状的检查，Err 带确切错误码。
    type Check = fn(&Value) -> bool;
    let cases: Vec<(&str, Value, Result<Check, &str>)> = vec![
        (
            "atm_task_list",
            json!({"project": w.project}),
            Ok(|v| v["items"][0]["title"].is_string()),
        ),
        (
            "atm_task_list",
            json!({"project": w.project, "view": "context"}),
            Ok(|v| v["items"][0]["acceptance"].is_array()),
        ),
        (
            "atm_task_list",
            json!({"project": w.project, "view": "full", "sort": "updated_desc"}),
            Ok(|v| v["items"][0]["relations"].is_array()),
        ),
        (
            "atm_task_list",
            json!({"project": w.project, "view": "reconcile", "include_active": true}),
            Ok(|v| v["items"][0]["classification"].is_string()),
        ),
        (
            "atm_task_list",
            json!({"project": w.project, "field_mask": ["key"]}),
            Ok(|v| {
                v["items"][0]
                    .as_object()
                    .is_some_and(|m| m.contains_key("key") && !m.contains_key("status"))
            }),
        ),
        (
            "atm_task_list",
            json!({"project": w.project, "view": "full", "max_chars": 500}),
            Ok(|v| v["truncated"] == json!(true) || v["returned_count"] == json!(0)),
        ),
        (
            "atm_task_list",
            json!({"project": w.project, "query": w.task}),
            Ok(|v| v["returned_count"] == json!(1)),
        ),
        (
            "atm_task_list",
            json!({"project": "*"}),
            Ok(|v| v["items"][0]["project"].is_string()),
        ),
        (
            "atm_task_list",
            json!({"project": w.project, "status": "weird"}),
            Err("INVALID_ARGUMENT"),
        ),
        (
            "atm_task_get",
            json!({"project": w.project, "task_key": w.task}),
            Ok(|v| v["version"].is_i64()),
        ),
        (
            "atm_task_get",
            json!({"project": w.project, "task_key": w.task, "view": "full", "last_progress": 3}),
            Ok(|v| {
                v["recent_progress"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
            }),
        ),
        (
            "atm_task_get",
            json!({"project": w.project, "task_key": w.task, "field_mask": ["status"]}),
            Ok(|v| v["status"].is_string() && v.get("title").is_none()),
        ),
        (
            "atm_task_get",
            json!({"project": w.project, "task_key": "NOPE-T-9"}),
            Err("WORK_ITEM_NOT_FOUND"),
        ),
        (
            "atm_brief",
            json!({"session": s}),
            Ok(|v| v["seq"].is_i64()),
        ),
        (
            "atm_brief",
            json!({"session": s, "since_seq": 1}),
            Ok(|v| v["seq"].is_i64()),
        ),
        (
            "atm_brief",
            json!({"session": s, "max_chars": 300}),
            Ok(|v| v["truncated"] == json!(true)),
        ),
        ("atm_brief", json!({}), Err("SESSION_REQUIRED")),
    ];
    for (tool, args, want) in cases {
        let r = call(&w, "core", tool, args.clone());
        let v = &r["structuredContent"];
        match want {
            Ok(check) => {
                assert_ne!(r["isError"], json!(true), "{tool} {args} 应当成功：{r}");
                assert!(check(v), "{tool} {args} 的结果形状不对：{v}");
            }
            Err(code) => assert_eq!(v["code"], json!(code), "{tool} {args}：{r}"),
        }
        let schema = schema_of(tool).unwrap();
        conforms(&schema, v, tool).unwrap_or_else(|e| {
            panic!(
                "{tool} {args}: {e}
{r}"
            )
        });
    }
    // 阳性对照：校验器真的会拒绝类型不对的结果。
    let schema = schema_of("atm_task_list").unwrap();
    assert!(conforms(&schema, &json!({"items": [{"version": "3"}]}), "x").is_err());
    assert!(conforms(&schema, &json!({"next_cursor": 1}), "x").is_err());
}
