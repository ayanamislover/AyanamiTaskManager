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

// ---------- 评审第 1 轮（output/peer-sync-code-wi0102-r1.md）补的通道 ----------

/// P1-02：同步过的项目接受规格 §10.5 的短记录编号（`ATM-D-1` → `ATM-D-001`）；从未同步的项目仍要求 3 位。
#[test]
fn synced_projects_accept_short_record_numbers() {
    let w = world("numbering-short-record");
    let rec = |w: &World| {
        w.svc
            .create_record(
                &agent(),
                &w.target(Some("S1")),
                RecordRequest::new("DECISION", "决定", "摘要"),
            )
            .unwrap()
            .result["record"]["key"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let exact = |w: &World, q: &str| {
        w.svc.search(
            &agent(),
            &SearchRequest {
                project: Some("ATM".into()),
                query: Some(q.into()),
                ..SearchRequest::default()
            },
        )
    };
    assert_eq!(rec(&w), "ATM-D-001");
    // 从未同步：与原来一样，记录编号至少 3 位，`ATM-D-1` 找不到。
    assert_eq!(
        exact(&w, "ATM-D-1").unwrap_err().code,
        ErrorCode::RECORD_NOT_FOUND
    );
    synced(&w, 1, 1);
    let got = exact(&w, "ATM-D-1").unwrap();
    assert_eq!(
        (got["exact"].clone(), got["entity_type"].clone()),
        (true.into(), "RECORD".into()),
        "{got}"
    );
}

/// 同步过的项目 ATM 与项目 ATM-S2 同时存在时，`ATM-S2-T-0001` 有两种解释（P1-03）。
fn two_interpretations(w: &World) {
    w.exec(&format!(
        "INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at)
           VALUES (3, 'PROJECT', 'PS', 'CREATED', 'ES', '{T0}');
         UPDATE app_meta SET scope_gen_counter = 3;
         INSERT INTO projects (id, code, name, lifecycle, health, meta_version, scope_gen, epoch, created_at, updated_at)
           VALUES ('PS', 'ATM-S2', '名字像机器段', 'ACTIVE', 'ON_TRACK', 0, 3, 'ES', '{T0}', '{T0}');
         INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at)
           VALUES ('PS', 'OS', 1, '目标', 'ACTIVE', '{T0}', '{T0}');
         INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('PS', 'WS1', 1, 'OS', 'TASK', 'ATM-S2 的第一个', 'READY', 'NORMAL', '{T0}', '{T0}');"
    ));
}

#[test]
fn a_key_that_fits_two_project_codes_is_ambiguous_until_a_project_is_named() {
    let w = world("numbering-project-code");
    synced(&w, 1, 2);
    let (key, _) = create(&w, "ATM 的 S2 段第一个");
    assert_eq!(key, "ATM-S2-T-0001");
    two_interpretations(&w);

    // 跨项目列表：PROJECT_CODE 歧义，候选给出两个项目。
    let e = w
        .svc
        .task_list_all(
            &agent(),
            &TaskListRequest {
                query: Some(key.clone()),
                sort: TaskSort::UpdatedDesc,
                ..TaskListRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(
        (e.code, e.reason),
        (ErrorCode::KEY_AMBIGUOUS, Some("PROJECT_CODE"))
    );
    let mut projects: Vec<&str> = e.details["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["project"].as_str().unwrap())
        .collect();
    projects.sort();
    assert_eq!(projects, ["ATM", "ATM-S2"]);
    // 精确搜索：没指定 project 时歧义；指定了就按那个项目。
    let search = |project: Option<&str>| {
        w.svc.search(
            &agent(),
            &SearchRequest {
                project: project.map(str::to_owned),
                query: Some(key.clone()),
                ..SearchRequest::default()
            },
        )
    };
    let e = search(None).unwrap_err();
    assert_eq!(e.reason, Some("PROJECT_CODE"), "{e:?}");
    let atm = search(Some("ATM")).unwrap();
    assert!(atm.to_string().contains("ATM 的 S2 段第一个"), "{atm}");
    let other = search(Some("ATM-S2")).unwrap();
    assert!(other.to_string().contains("ATM-S2 的第一个"), "{other}");
}

/// 只有从未同步的项目时，同样的写法照原来的规则：只有 ATM-S2 这一种解释。
#[test]
fn without_a_synced_project_the_old_split_rule_stands() {
    let w = world("numbering-project-code-never");
    two_interpretations(&w);
    let all = w
        .svc
        .task_list_all(
            &agent(),
            &TaskListRequest {
                query: Some("ATM-S2-T-0001".into()),
                sort: TaskSort::UpdatedDesc,
                ..TaskListRequest::default()
            },
        )
        .unwrap();
    assert_eq!(all["items"][0]["project"], "ATM-S2", "{all}");
}

/// P1-04：任务列表里 `~` 后缀匹配到多条时报 `KEY_AMBIGUOUS(SUFFIX)`，不退回文字查询。
#[test]
fn a_suffix_matching_several_candidates_is_reported_by_task_lists() {
    let w = world("numbering-list-suffix");
    synced(&w, 1, 2);
    let (key, a) = create(&w, "甲");
    let (_, b) = create(&w, "乙");
    // 让两个 ID 的末尾 6 位相同：后缀 `~<末 6 位>` 同时匹配两条。
    let tail = &a[a.len() - 6..];
    let b2 = format!("{}{tail}", &b[..b.len() - 6]);
    w.exec(&format!(
        "UPDATE work_items SET id = '{b2}' WHERE project_id = 'PA' AND id = '{b}'"
    ));
    alias(&w, &key, &b2);
    let query = format!("{key}~{tail}");
    let e = w
        .svc
        .task_list(
            &agent(),
            "ATM",
            &TaskListRequest {
                query: Some(query.clone()),
                ..TaskListRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(
        (e.code, e.reason),
        (ErrorCode::KEY_AMBIGUOUS, Some("SUFFIX"))
    );
    let e = w
        .svc
        .task_list_all(
            &agent(),
            &TaskListRequest {
                query: Some(query),
                sort: TaskSort::UpdatedDesc,
                ..TaskListRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(e.reason, Some("SUFFIX"));
    // 后缀对不上任何候选：认得出是编号，列表为空（不按文字查）。
    let none = w
        .svc
        .task_list(
            &agent(),
            "ATM",
            &TaskListRequest {
                query: Some(format!("{key}~ZZZZZZ")),
                ..TaskListRequest::default()
            },
        )
        .unwrap();
    assert_eq!(none["items"].as_array().unwrap().len(), 0, "{none}");
}

/// P1-05：完整 ID 写法按 ID 认实体类型：记录的 `ATM~<ULID>` 精确读到记录，不当成任务。
#[test]
fn a_full_id_key_of_a_record_is_read_as_the_record() {
    let w = world("numbering-record-id");
    synced(&w, 1, 2);
    w.svc
        .create_record(
            &agent(),
            &w.target(Some("S1")),
            RecordRequest::new("DECISION", "按完整 ID 找", "摘要"),
        )
        .unwrap();
    let id = w
        .scalar("SELECT id FROM records WHERE project_id = 'PA'")
        .as_str()
        .unwrap()
        .to_owned();
    for project in [None, Some("ATM".to_owned())] {
        let got = w
            .svc
            .search(
                &agent(),
                &SearchRequest {
                    project: project.clone(),
                    query: Some(format!("ATM~{id}")),
                    ..SearchRequest::default()
                },
            )
            .unwrap();
        assert_eq!(got["entity_type"], "RECORD", "{project:?}: {got}");
        assert!(got.to_string().contains("按完整 ID 找"));
    }
}

/// P1-06：目标、里程碑的当前列表与新建回执一致：机器内序号，非原机器条目另给 `site`。
#[test]
fn objective_and_milestone_lists_show_the_same_numbers_as_their_receipts() {
    use atm_service::work::{MilestoneRequest, ObjectiveRequest};
    let w = world("numbering-planning");
    synced(&w, 1, 2);
    let o = w
        .svc
        .create_objective(
            &user(),
            &w.target(None),
            ObjectiveRequest {
                title: "第二台的目标".into(),
                ..ObjectiveRequest::default()
            },
        )
        .unwrap();
    let oid = o.result["id"].as_str().unwrap().to_owned();
    assert_eq!(
        (o.result["localNo"].clone(), o.result["site"].clone()),
        (1.into(), 2.into()),
        "{}",
        o.result
    );
    let listed = w.svc.ui_objectives(&user(), "ATM").unwrap();
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == oid.as_str())
        .unwrap();
    assert_eq!(
        (row["local_no"].clone(), row["site"].clone()),
        (1.into(), 2.into())
    );
    // 原机器的目标：存的就是机器内序号，没有 site。
    let home = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "O1")
        .unwrap();
    assert_eq!(home["local_no"], 1);
    assert!(home.get("site").is_none());

    let m = w
        .svc
        .create_milestone(
            &user(),
            &w.target(None),
            MilestoneRequest {
                objective_id: oid.clone(),
                title: "里程碑".into(),
                ..MilestoneRequest::default()
            },
        )
        .unwrap();
    let mid = m.result["id"].as_str().unwrap().to_owned();
    let rows = w.svc.ui_milestones(&user(), "ATM", Some(&oid)).unwrap();
    let row = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == mid.as_str())
        .unwrap();
    assert_eq!(
        (row["local_no"].clone(), row["site"].clone()),
        (m.result["localNo"].clone(), m.result["site"].clone())
    );
    assert_eq!(row["site"], 2);
}
