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

/// 评审第 2 轮 P1-05：列表与搜索的 `query` 里有歧义编号时，真实错误信封的 fix 按第一个候选重试原工具，
/// 只换 query 里的那个编号段落，其他段落原样。
#[test]
fn an_ambiguous_key_in_a_query_is_retried_with_the_first_candidate() {
    let w = world("sync-keys-query");
    let code = w.project.clone();
    let project_id = w.project_id.clone();
    w.svc
        .store()
        .write(move |tx| {
            tx.execute(
                "UPDATE projects SET home_site = 1 WHERE id = ?1",
                [&project_id],
            )?;
            tx.execute(
                "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
                 VALUES (1, 'SP', 'DEV', 2, 'INC', 1, '0000000000000000', 'ACTIVE', '2026-10-07T00:00:00.000Z')",
                [],
            )
        })
        .unwrap();
    let r = create(&w, json!({"title": "甲"}));
    let key = r["structuredContent"]["refs"]["1"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(key, format!("{code}-S2-T-0001"));
    let r = create(&w, json!({"title": "乙"}));
    let other = r["structuredContent"]["refs"]["1"]
        .as_str()
        .unwrap()
        .to_owned();
    // 让两条的 ID 末尾 6 位相同，再把第二条登记成这个编号的旧持有者：`<key>~<末 6 位>` 匹配两条。
    let (pid, k2) = (w.project_id.clone(), key.clone());
    let tail: String = w
        .svc
        .store()
        .write(move |tx| {
            let ids: Vec<String> = tx
                .prepare("SELECT id FROM work_items WHERE project_id = ?1 AND title IN ('甲', '乙') ORDER BY title")?
                .query_map([&pid], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let (a, b) = (&ids[1], &ids[0]); // 甲、乙（按 Unicode 排序乙在前）
            let tail = a[a.len() - 6..].to_owned();
            let b2 = format!("{}{tail}", &b[..b.len() - 6]);
            tx.execute(
                "UPDATE work_items SET id = ?3 WHERE project_id = ?1 AND id = ?2",
                rusqlite::params![pid, b, b2],
            )?;
            tx.execute(
                "INSERT INTO sync_aliases (project_id, old_key, entity_type, entity_id, origin_site, merged_at, src)
                 VALUES (?1, ?2, 'WORK_ITEM', ?3, 1, 't', 'RENUMBER')",
                rusqlite::params![pid, k2, b2],
            )?;
            Ok::<_, rusqlite::Error>(tail)
        })
        .unwrap();
    let ambiguous = format!("{key}~{tail}");
    for (profile, tool, query) in [
        ("core", "atm_task_list", ambiguous.clone()),
        ("core", "atm_task_list", format!("{ambiguous}, {other}")),
        ("memory", "atm_search", ambiguous.clone()),
    ] {
        let r = call(&w, profile, tool, json!({"project": code, "query": query}));
        assert_eq!(r["isError"], json!(true), "{tool} {query}: {r}");
        let e = envelope(&r);
        assert_eq!(
            (e["code"].as_str(), e["details"]["reason"].as_str()),
            (Some("KEY_AMBIGUOUS"), Some("SUFFIX")),
            "{e}"
        );
        let first = e["details"]["candidates"][0]["key"].as_str().unwrap();
        assert_eq!(e["fix"]["kind"], "call", "{e}");
        assert_eq!(e["fix"]["call"]["name"], tool);
        assert_eq!(
            e["fix"]["call"]["arguments"]["query"],
            json!(query.replace(&ambiguous, first)),
            "{e}"
        );
        // 照 fix 重试：不再歧义。
        let again = call(&w, profile, tool, e["fix"]["call"]["arguments"].clone());
        assert_ne!(again["isError"], json!(true), "{again}");
    }
}

/// 评审第 2 轮 P1-03：项目代码含 `-T-`（`A-T-B`）时，完整 ID 写法作为 `parent` 照样是已有任务的引用。
#[test]
fn a_full_id_parent_works_for_a_project_code_containing_a_class_marker() {
    let w = world("sync-keys-a-t-b");
    let project_id = w.project_id.clone();
    let id: String = w
        .svc
        .store()
        .write(move |tx| {
            tx.execute(
                "UPDATE projects SET code = 'A-T-B', home_site = 1 WHERE id = ?1",
                [&project_id],
            )?;
            tx.query_row(
                "SELECT id FROM work_items WHERE project_id = ?1 ORDER BY local_no LIMIT 1",
                [&project_id],
                |r| r.get(0),
            )
        })
        .unwrap();
    let r = call(
        &w,
        "core",
        "atm_task_create",
        json!({"session": w.session, "project": "A-T-B",
               "items": [{"title": "子任务", "parent": format!("A-T-B~{id}")}]}),
    );
    assert_ne!(r["isError"], json!(true), "{r}");
    let child = r["structuredContent"]["refs"]["1"]
        .as_str()
        .unwrap()
        .to_owned();
    let got = call(
        &w,
        "core",
        "atm_task_get",
        json!({"project": "A-T-B", "task_key": child, "view": "full"}),
    );
    assert!(
        got.to_string().contains("A-T-B-T-0001"),
        "the parent is the existing task: {got}"
    );
}
