//! 编号（WI-01；规格 §2.10、§2.11、§6.7；ADR-019 §5.3、§6）：同步过的项目里带机器段的取号、输出与解析，
//! 歧义编号写入被拒、读取给当前持有者，`~` 后缀与 `CODE~<ULID>`，编号段用尽，项目代码保留。
//!
//! 从未开启同步的项目（`home_site` 为 NULL）不在这里：其余全部服务层用例都跑在那种项目上，输出逐字节不变。

mod support;

use atm_domain::error::ErrorCode;
use atm_domain::work::Operation;
use atm_service::memory::RecordRequest;
use atm_service::project::CreateProjectRequest;
use atm_service::read::{SearchRequest, TaskGetRequest, TaskListRequest, TaskSort};
use serde_json::Value;
use support::*;

/// 让 ATM 成为同步过的项目：原机器 `home`，本机是机器空间里的 `site`。
fn synced(w: &World, home: i64, site: i64) {
    w.exec(&format!(
        "UPDATE projects SET home_site = {home} WHERE id = 'PA';
         INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
           VALUES (1, 'SP', 'DEV', {site}, 'INC', 1, '0000000000000000', 'ACTIVE', '{T0}');"
    ));
}

fn local_no(w: &World, id: &str) -> i64 {
    w.scalar(&format!(
        "SELECT local_no FROM work_items WHERE project_id = 'PA' AND id = '{id}'"
    ))
    .as_i64()
    .unwrap()
}

/// S1 建任务，返回 (key, id)。
fn create(w: &World, title: &str) -> (String, String) {
    let r = w
        .create_as(&agent(), Some("S1"), vec![item(title)])
        .unwrap();
    let it = &r.result["items"][0];
    (
        it["key"].as_str().unwrap().to_owned(),
        it["id"].as_str().unwrap().to_owned(),
    )
}

fn get(w: &World, key: &str) -> Result<Value, atm_domain::error::DomainError> {
    w.svc.task_get(&agent(), "ATM", &TaskGetRequest::new(key))
}

fn alias(w: &World, old_key: &str, entity: &str) {
    w.exec(&format!(
        "INSERT INTO sync_aliases (project_id, old_key, entity_type, entity_id, origin_site, merged_at, src)
           VALUES ('PA', '{old_key}', 'WORK_ITEM', '{entity}', 1, '{T0}', 'RENUMBER')"
    ));
}

fn key_of(v: &Value) -> String {
    v.pointer("/item/key")
        .or_else(|| v.get("key"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("no key in {v}"))
        .to_owned()
}

#[test]
fn a_machine_other_than_home_numbers_in_its_own_segment() {
    let w = world("numbering-segment");
    synced(&w, 1, 2);
    let (key, id) = create(&w, "第二台电脑建的");
    assert_eq!(key, "ATM-S2-T-0001");
    assert_eq!(local_no(&w, &id), 3_000_001);
    // 计数器是本机的 `<名>@s<site>`，原计数器不动。
    assert_eq!(
        w.count(
            "SELECT next_value FROM counters WHERE project_id = 'PA' AND name = 'work_item@s2'"
        ),
        2
    );
    assert_eq!(
        w.count("SELECT next_value FROM counters WHERE project_id = 'PA' AND name = 'work_item'"),
        1
    );
    // 用输出的编号读、写、列。
    assert_eq!(key_of(&get(&w, &key).unwrap()), key);
    assert_eq!(key_of(&get(&w, "atm-s02-t-1").unwrap()), key, "canon 解析");
    w.s1(p(&key, Operation::Start)).unwrap();
    let listed = w
        .svc
        .task_list(
            &agent(),
            "ATM",
            &TaskListRequest {
                query: Some(key.clone()),
                ..TaskListRequest::default()
            },
        )
        .unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{listed}");
    assert_eq!(items[0]["key"], key);
    // 界面形状：localNo 是机器内序号，另给机器号。
    let ui = w.svc.ui_work_item(&user(), "ATM", &key).unwrap();
    assert_eq!(
        (ui["localNo"].clone(), ui["site"].clone()),
        (1.into(), 2.into())
    );
    // 跨项目列表按 key 查。
    let all = w
        .svc
        .task_list_all(
            &agent(),
            &TaskListRequest {
                query: Some(key.clone()),
                sort: TaskSort::UpdatedDesc,
                ..TaskListRequest::default()
            },
        )
        .unwrap();
    assert_eq!(all["items"][0]["key"], key, "{all}");
    // 精确搜索与全文搜索结果里的编号。
    let exact = w
        .svc
        .search(
            &agent(),
            &SearchRequest {
                query: Some(key.clone()),
                ..SearchRequest::default()
            },
        )
        .unwrap();
    assert_eq!(exact["exact"], true, "{exact}");
    let found = w
        .svc
        .search(
            &agent(),
            &SearchRequest {
                project: Some("ATM".into()),
                query: Some("第二台电脑建的".into()),
                ..SearchRequest::default()
            },
        )
        .unwrap();
    assert!(found.to_string().contains("ATM-S2-T-0001"), "{found}");
}

#[test]
fn the_home_machine_keeps_the_original_counter_and_keys() {
    let w = world("numbering-home");
    synced(&w, 1, 1);
    let (key, id) = create(&w, "原机器建的");
    assert_eq!(key, "ATM-T-0001");
    assert_eq!(local_no(&w, &id), 1);
    let ui = w.svc.ui_work_item(&user(), "ATM", &key).unwrap();
    assert_eq!(ui["localNo"], 1);
    assert!(ui.get("site").is_none(), "原机器条目不带 site：{ui}");
    // 记录按 3 位；本机不是原机器时带机器段。
    let r = w
        .svc
        .create_record(
            &agent(),
            &w.target(Some("S1")),
            RecordRequest::new("DECISION", "决定", "摘要"),
        )
        .unwrap();
    assert_eq!(r.result["record"]["key"], "ATM-D-001");
}

#[test]
fn records_from_another_machine_carry_its_segment() {
    let w = world("numbering-record");
    synced(&w, 1, 2);
    let r = w
        .svc
        .create_record(
            &agent(),
            &w.target(Some("S1")),
            RecordRequest::new("DECISION", "决定", "摘要"),
        )
        .unwrap();
    assert_eq!(r.result["record"]["key"], "ATM-S2-D-001");
    // 按这个编号精确读到它。
    let exact = w
        .svc
        .search(
            &agent(),
            &SearchRequest {
                query: Some("ATM-S2-D-001".into()),
                ..SearchRequest::default()
            },
        )
        .unwrap();
    assert_eq!(exact["entity_type"], "RECORD", "{exact}");
}

/// §2.11：对照表里的旧编号写入被拒（RENUMBERED），读取给当前持有者；持有者另有可直接写的编号（N10 = B）。
#[test]
fn an_old_key_from_the_alias_table_is_refused_for_writes_and_read_as_the_holder() {
    let w = world("numbering-renumbered");
    synced(&w, 1, 1);
    let (key, holder) = create(&w, "当前持有者");
    let (_, moved) = create(&w, "被改号的那条");
    alias(&w, &key, &moved);

    // 读取：当前持有者。输出改成带原机器号的写法。
    let got = get(&w, &key).unwrap();
    assert_eq!(key_of(&got), "ATM-S1-T-0001");
    // 写入：KEY_AMBIGUOUS，候选两条，都能直接写；整库不变。
    let e = w.refused(ErrorCode::KEY_AMBIGUOUS, || w.s1(p(&key, Operation::Start)));
    assert_eq!(e.reason, Some("RENUMBERED"));
    assert_eq!(e.details["input"], key);
    let candidates = e.details["candidates"].as_array().unwrap();
    let mut keys: Vec<&str> = candidates
        .iter()
        .map(|c| c["key"].as_str().unwrap())
        .collect();
    keys.sort();
    assert_eq!(keys, ["ATM-S1-T-0001", "ATM-T-0002"]);
    for c in candidates {
        assert!(c["version"].is_i64() && c["title"].is_string(), "{c}");
        assert!(c.get("siteName").is_some());
    }
    // 用候选的编号写：落到对的那条。
    w.s1(p("ATM-S1-T-0001", Operation::Start)).unwrap();
    assert_eq!(
        w.scalar(&format!(
            "SELECT status FROM work_items WHERE id = '{holder}'"
        )),
        "IN_PROGRESS"
    );
    assert_eq!(
        w.scalar(&format!(
            "SELECT status FROM work_items WHERE id = '{moved}'"
        )),
        "READY"
    );
}

/// 相撞改号之后同一个带机器段的编号有两个候选：输出加 `~` 后缀；`~` 后缀与 `CODE~<ULID>` 都能直接写。
#[test]
fn a_suffix_or_the_full_id_picks_one_of_the_candidates() {
    let w = world("numbering-suffix");
    synced(&w, 1, 2);
    let (key, holder) = create(&w, "当前持有者");
    let (_, other) = create(&w, "另一条");
    assert_eq!(key, "ATM-S2-T-0001");
    alias(&w, &key, &other);

    let shown = key_of(&get(&w, "ATM-S2-T-0001").unwrap());
    let (canon, suffix) = shown.split_once('~').expect("带后缀");
    assert_eq!(canon, "ATM-S2-T-0001");
    assert!(
        (6..=11).contains(&suffix.len()) && holder.ends_with(suffix),
        "{shown}"
    );
    w.s1(p(&shown, Operation::Start)).unwrap();
    assert_eq!(
        w.scalar(&format!(
            "SELECT status FROM work_items WHERE id = '{holder}'"
        )),
        "IN_PROGRESS"
    );
    // 完整 ID 写法：任何候选都能直接点名。
    w.s1(p(&format!("ATM~{other}"), Operation::Start)).unwrap();
    assert_eq!(
        w.scalar(&format!(
            "SELECT status FROM work_items WHERE id = '{other}'"
        )),
        "IN_PROGRESS"
    );
    // 对不上任何候选的后缀：找不到。
    let e = get(&w, "ATM-S2-T-0001~ZZZZZZ").unwrap_err();
    assert_eq!(e.code, ErrorCode::WORK_ITEM_NOT_FOUND, "{e:?}");
}

#[test]
fn an_exhausted_segment_is_a_validation_error_and_writes_nothing() {
    let w = world("numbering-exhausted");
    synced(&w, 1, 2);
    w.exec(
        "INSERT INTO counters (project_id, name, next_value) VALUES ('PA', 'work_item@s2', 1000000)",
    );
    let e = w.refused(ErrorCode::VALIDATION_ERROR, || {
        w.create_as(&agent(), Some("S1"), vec![item("满了")])
    });
    assert_eq!(e.reason, Some("NUMBER_RANGE_EXHAUSTED"));
}

/// ADR §4：本机有已同步的 ATM 时，`ATM-S<数字>` 留给机器段，不能新建；从未同步时照旧可以。
#[test]
fn a_site_shaped_code_of_a_synced_project_is_reserved() {
    let w = world("numbering-reserved");
    let fresh = w
        .svc
        .create_project(
            &user(),
            CreateProjectRequest {
                code: Some("ATM-S3".into()),
                ..CreateProjectRequest::new("从未同步时可以")
            },
        )
        .unwrap();
    assert_eq!(fresh.result["project"]["code"], "ATM-S3");
    synced(&w, 1, 2);
    let e = w
        .svc
        .create_project(
            &user(),
            CreateProjectRequest {
                code: Some("ATM-S4".into()),
                ..CreateProjectRequest::new("同步之后不行")
            },
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::INVALID_PROJECT_CODE);
    assert_eq!(e.reason, Some("RESERVED_FOR_SYNC"));
}

/// 从未同步的项目只认原来的写法：`~` 与机器段写法照旧找不到，输出不带机器段。
#[test]
fn a_project_that_never_synced_keeps_the_old_rules() {
    let w = world("numbering-never");
    let (key, id) = create(&w, "旧规则");
    assert_eq!(key, "ATM-T-0001");
    for input in ["ATM-S1-T-0001", "ATM-T-0001~ABCDEF", &format!("ATM~{id}")] {
        let e = get(&w, input).unwrap_err();
        assert_eq!(e.code, ErrorCode::WORK_ITEM_NOT_FOUND, "{input}: {e:?}");
    }
    let ui = w.svc.ui_work_item(&user(), "ATM", &key).unwrap();
    assert!(ui.get("site").is_none());
}
