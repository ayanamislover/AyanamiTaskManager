//! 界面写记录时带的主题、主体键与替代：经界面路由存进去、读得回；回执里的关联记录跟着变。

mod support;

use serde_json::{Value, json};
use support::*;

#[test]
fn topics_and_subject_keys_survive_the_interface_route() {
    let w = world("record-fields");
    w.project("甲", "AA");
    let create = |op: &str, subject: &str, supersedes: Option<&str>| -> Value {
        let mut body = json!({ "opId": op, "kind": "FACT", "title": op, "summary": "s",
                               "topic": "release/duplicate-topic", "subjectKey": subject });
        if let Some(key) = supersedes {
            body["supersedes"] = json!(key);
        }
        w.ok("POST", "/api/v1/projects/AA/ui/records", Some(body), 201)
    };
    let read = |key: &Value| {
        let page = w.get("/api/v1/projects/AA/records?limit=20");
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["key"] == *key)
            .unwrap_or_else(|| panic!("{key} missing: {page}"))
            .clone()
    };
    let first = create("first", "artifact:first", None);
    let second = create("second", "artifact:second", None);
    assert_eq!(second["relatedRecords"], json!([first["key"]]));
    let stored = read(&second["key"]);
    assert_eq!(stored["topic"], "release/duplicate-topic", "{stored}");
    assert_eq!(stored["subjectKey"], "artifact:second", "{stored}");

    let third = create("third", "artifact:third", first["key"].as_str());
    assert_eq!(third["relatedRecords"], json!([second["key"]]));
}
