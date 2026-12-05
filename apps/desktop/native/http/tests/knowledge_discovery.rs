//! 知识的可发现性经 MCP（ATM-T-1218）：`view:"catalog"` 的映射与默认预算（1220），放宽后仍为空时的
//! `next`（1219）。匹配与排序本身见 service 的 `knowledge_discovery`。

mod support;

use serde_json::{Value, json};
use support::*;

fn ok(r: &Value) -> &Value {
    assert_ne!(r["isError"], json!(true), "{r}");
    &r["structuredContent"]
}

fn save(w: &World, slug: &str, title: &str, use_when: &str) {
    ok(&call(
        w,
        "memory",
        "atm_knowledge_save",
        json!({"session": w.session, "slug": slug, "title": title, "summary": "摘要",
               "use_when": use_when, "tags": ["t"], "body": "正文"}),
    ));
}

/// 什么都没搜到：回执带 `next`，照它调用就是目录；目录不带 limit、max_chars 时一次放下全部。
#[test]
fn an_empty_search_points_at_the_catalog() {
    let w = world("http-kd-next");
    for i in 0..60 {
        save(
            &w,
            &format!("entry-{i}"),
            &format!("第 {i} 条知识的标题，写得稍微长一点"),
            "需要连接某台服务器、排查某类错误、或者部署某个服务的时候看这一条，写得和真实条目差不多长",
        );
    }
    let empty = ok(&call(
        &w,
        "memory",
        "atm_knowledge_search",
        json!({"query": "完全不相干 zzzzqq"}),
    ))
    .clone();
    assert_eq!(empty["hits"], json!([]), "{empty}");
    assert_eq!(empty["relaxed"], json!(true), "{empty}");
    let next = &empty["next"]["call"];
    assert_eq!(next["name"], json!("atm_knowledge_search"), "{empty}");
    assert_eq!(next["arguments"], json!({"view": "catalog"}), "{empty}");
    assert!(empty["next"]["why"].is_string(), "{empty}");
    let catalog = ok(&call(
        &w,
        "memory",
        "atm_knowledge_search",
        next["arguments"].clone(),
    ))
    .clone();
    assert_eq!(catalog["hits"].as_array().unwrap().len(), 60, "{catalog}");
    assert_eq!(catalog["hasMore"], json!(false));
    assert!(catalog.get("next").is_none(), "{catalog}");
    let line = catalog["hits"][0].as_object().unwrap();
    let mut keys: Vec<&str> = line.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["id", "tags", "title", "useWhen"]);
}

/// 有命中、或者本来就没给 query（列全部）时不带 `next`；普通搜索 limit 超过 50 报错并指向目录。
#[test]
fn next_only_follows_an_empty_query_result() {
    let w = world("http-kd-hit");
    save(&w, "txgz", "腾讯云服务器登录", "要连那台服务器时");
    let hit = ok(&call(
        &w,
        "memory",
        "atm_knowledge_search",
        json!({"query": "怎么连腾讯云服务器"}),
    ))
    .clone();
    assert_eq!(hit["hits"].as_array().unwrap().len(), 1, "{hit}");
    assert!(hit.get("next").is_none(), "{hit}");
    let empty_library = world("http-kd-empty");
    let all = ok(&call(
        &empty_library,
        "memory",
        "atm_knowledge_search",
        json!({}),
    ))
    .clone();
    assert!(all.get("next").is_none(), "{all}");
    let r = call(
        &w,
        "memory",
        "atm_knowledge_search",
        json!({"query": "腾讯云", "limit": 100}),
    );
    assert_eq!(r["isError"], json!(true), "{r}");
    let e = &r["structuredContent"];
    assert!(e["message"].as_str().unwrap().contains("catalog"), "{r}");
}

/// next 是提示：max_chars 放不下时省略，回执不超出预算（peer ATM-T-1218 r1 F2）。
#[test]
fn next_never_breaks_the_budget() {
    let w = world("http-kd-budget");
    let r = ok(&call(
        &w,
        "memory",
        "atm_knowledge_search",
        json!({"query": "zzzzqq", "max_chars": 100}),
    ))
    .clone();
    assert!(r.get("next").is_none(), "{r}");
    assert!(
        serde_json::to_string(&r).unwrap().encode_utf16().count() <= 100,
        "{r}"
    );
}
