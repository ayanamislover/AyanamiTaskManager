//! 搜索框里输入完整编号（ATM-T-1328）：服务对编号走精确读取，回的是那一条的全文、没有命中列表；
//! 界面这边要变成一条命中，找不到则是空结果，不是出错。

mod support;

use serde_json::{Value, json};
use support::*;

#[test]
fn a_full_key_finds_its_task_or_record() {
    let w = world("search-exact");
    w.project("甲", "AA");
    w.project("乙", "BB");
    let objective = w.objective("AA", "目标");
    let task = w.task("AA", &objective, "找得到的任务");
    let record = w.ok(
        "POST",
        "/api/v1/projects/AA/ui/records",
        Some(
            json!({ "opId": "rec-1", "kind": "DECISION", "title": "找得到的记录", "summary": "x" }),
        ),
        201,
    );
    let record = record["key"].as_str().unwrap();
    for (typed, kind, key, title) in [
        (task.clone(), "WORK_ITEM", task.as_str(), "找得到的任务"),
        (
            task.to_lowercase(),
            "WORK_ITEM",
            task.as_str(),
            "找得到的任务",
        ),
        (record.to_owned(), "RECORD", record, "找得到的记录"),
    ] {
        let page = w.get(&format!("/api/v1/search?query={typed}&limit=20"));
        let hits = page["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 1, "{typed}: {page}");
        assert_eq!(hits[0]["entityType"], kind);
        assert_eq!(hits[0]["entityKey"], key);
        assert_eq!(hits[0]["title"], title);
        assert_eq!(hits[0]["project"], "AA");
        assert!(hits[0]["updatedAt"].is_string(), "{page}");
        // 项目内搜索同一条，只是不带 project（形状与原来的命中一致）。
        let inside = w.get(&format!(
            "/api/v1/projects/AA/search?query={typed}&limit=20"
        ));
        assert_eq!(inside["hits"][0]["entityKey"], key);
        assert!(inside["hits"][0].get("project").is_none());
    }
}

#[test]
fn a_key_nobody_has_is_an_empty_result() {
    let w = world("search-missing");
    w.project("甲", "AA");
    let empty = json!({ "hits": [], "nextCursor": null, "hasMore": false });
    for typed in ["AA-T-9999", "AA-R-9999", "ZZ-T-1"] {
        let page: Value = w.get(&format!("/api/v1/search?query={typed}&limit=20"));
        assert_eq!(page, empty, "{typed}");
    }
    assert_eq!(w.get("/api/v1/projects/AA/search?query=AA-T-9999"), empty);
    // 在一个不存在的项目里搜索仍然是错误。
    error(
        &w.call("GET", "/api/v1/projects/NOPE/search?query=NOPE-T-1", None),
        404,
        "PROJECT_NOT_FOUND",
    );
}
