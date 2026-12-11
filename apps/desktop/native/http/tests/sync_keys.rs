//! WI-01（规格 §2.11）在工具层的入口：`atm_task_create` 的 parent / depends_on / discovered_from 只在项目同步过时
//! 才把机器段、`~` 写法当成已有任务的编号；从未同步的项目与原来一样当成本批引用，报错逐字节不变。

mod support;

use serde_json::{Value, json};
use support::*;

fn create(w: &World, item: Value) -> Value {
    call(
        w,
        "core",
        "atm_task_create",
        json!({"session": w.session, "items": [item]}),
    )
}

fn envelope(result: &Value) -> Value {
    result["structuredContent"].clone()
}

#[test]
fn synced_shapes_in_links_are_references_until_the_project_syncs() {
    let w = world("sync-keys-links");
    let code = w.project.clone();
    let shapes = [format!("{code}-S1-T-0001"), format!("{code}-T-0001~ABCDEF")];
    let mut never = Vec::new();
    for shape in &shapes {
        for (field, value) in [
            ("parent", json!(shape)),
            ("depends_on", json!([shape])),
            ("discovered_from", json!(shape)),
        ] {
            let mut item = json!({"title": "子任务"});
            item[field] = value;
            let r = create(&w, item);
            assert_eq!(r["isError"], json!(true), "{field} {shape}: {r}");
            let e = envelope(&r);
            assert!(
                e["code"].as_str().unwrap().ends_with("_REF_NOT_FOUND"),
                "从未同步：{field} {shape} 仍是本批引用：{e}"
            );
            never.push((field, shape.clone(), e["code"].clone()));
        }
    }

    // 项目同步过（原机器是 1）：同样的写法按已有任务的编号解析。
    w.svc
        .store()
        .write(move |tx| tx.execute("UPDATE projects SET home_site = 1 WHERE code = ?1", [&code]))
        .unwrap();
    let r = create(
        &w,
        json!({"title": "子任务", "parent": format!("{}-S1-T-0001", w.project)}),
    );
    assert_ne!(r["isError"], json!(true), "{r}");
    for (field, shape, before) in never {
        if shape.contains('~') {
            continue;
        }
        let mut item = json!({"title": "依赖"});
        item[field] = if field == "depends_on" {
            json!([shape])
        } else {
            json!(shape)
        };
        let r = create(&w, item);
        assert_ne!(
            envelope(&r)["code"],
            before,
            "同步之后 {field} {shape} 不再是本批引用"
        );
    }
}
