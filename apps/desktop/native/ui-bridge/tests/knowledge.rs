//! 界面的知识搜索（`GET /api/v1/knowledge`）保持每个词都要命中：严格搜索 0 条时不放宽、不带 relaxed
//! （peer ATM-T-1218 r2 R2-2；放宽只给 Agent）。

mod support;

use atm_service::knowledge::{Content, UserSave};
use serde_json::json;
use support::*;

#[test]
fn the_ui_knowledge_search_does_not_relax() {
    let w = world("ui-knowledge-strict");
    w.svc
        .knowledge_save(
            &user(),
            UserSave {
                content: Content {
                    slug: "txgz".into(),
                    title: "腾讯云服务器登录".into(),
                    summary: "怎么连那台服务器".into(),
                    body_markdown: "正文".into(),
                    ..Content::default()
                },
                ..UserSave::default()
            },
            "kb-1",
        )
        .unwrap();
    // 严格命中：照常返回。
    let hit = w.get("/api/v1/knowledge?query=%E8%85%BE%E8%AE%AF%E4%BA%91");
    assert_eq!(hit["hits"].as_array().unwrap().len(), 1, "{hit}");
    // 「怎么连腾讯云服务器」整句：原文里没有这串字，界面不放宽。
    let q = "%E6%80%8E%E4%B9%88%E8%BF%9E%E8%85%BE%E8%AE%AF%E4%BA%91%E6%9C%8D%E5%8A%A1%E5%99%A8";
    let none = w.get(&format!("/api/v1/knowledge?query={q}"));
    assert_eq!(none["hits"], json!([]), "{none}");
    assert!(none.get("relaxed").is_none(), "{none}");
}
