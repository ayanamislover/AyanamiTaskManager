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
use serde_json::{Value, json};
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

// ---------- 评审第 2 轮（output/peer-sync-code-wi0102-r2.md） ----------

fn list_all(w: &World, query: &str) -> Result<Value, atm_domain::error::DomainError> {
    w.svc.task_list_all(
        &agent(),
        &TaskListRequest {
            query: Some(query.into()),
            sort: TaskSort::UpdatedDesc,
            ..TaskListRequest::default()
        },
    )
}

fn search(
    w: &World,
    project: Option<&str>,
    query: &str,
) -> Result<Value, atm_domain::error::DomainError> {
    w.svc.search(
        &agent(),
        &SearchRequest {
            project: project.map(str::to_owned),
            query: Some(query.into()),
            ..SearchRequest::default()
        },
    )
}

/// P1-02：合法编号没命中时，跨项目列表与精确搜索按「找不到」处理，不退回文字查询。干扰条目的标题恰好含这个编号，
/// 退回文字查询就会把它列出来。
#[test]
fn a_well_formed_key_that_matches_nothing_never_falls_back_to_text() {
    let w = world("numbering-miss");
    synced(&w, 1, 2);
    let (key, _) = create(&w, "真正的任务");
    let suffix_miss = format!("{key}~ZZZZZZ");
    let id_miss = "ATM~01JFZ8M2Q4G7R5T6Y8V9W0X1Y2";
    create(&w, &format!("标题里提到 {suffix_miss} 与 {id_miss}"));
    for q in [suffix_miss.as_str(), id_miss] {
        let all = list_all(&w, q).unwrap();
        assert_eq!(all["items"].as_array().unwrap().len(), 0, "{q}: {all}");
        let one = w
            .svc
            .task_list(
                &agent(),
                "ATM",
                &TaskListRequest {
                    query: Some(q.into()),
                    ..TaskListRequest::default()
                },
            )
            .unwrap();
        assert_eq!(one["items"].as_array().unwrap().len(), 0, "{q}: {one}");
    }
    // 精确搜索：后缀写法给出了类 → 该类的找不到；完整 ID 在任务、记录里都没有 → NOT_FOUND。
    for project in [None, Some("ATM")] {
        assert_eq!(
            search(&w, project, &suffix_miss).unwrap_err().code,
            ErrorCode::WORK_ITEM_NOT_FOUND
        );
        assert_eq!(
            search(&w, project, id_miss).unwrap_err().code,
            ErrorCode::NOT_FOUND
        );
    }
}

/// P1-03：项目代码可以含 `-T-`（`A-T-B`）；它的完整 ID 写法照样能读、能搜。
#[test]
fn a_full_id_key_works_for_a_project_code_containing_a_class_marker() {
    let w = world("numbering-a-t-b");
    w.exec("UPDATE projects SET code = 'A-T-B' WHERE id = 'PA'");
    synced(&w, 1, 2);
    let (key, id) = {
        let r = w
            .create_as(&agent(), Some("S1"), vec![item("A-T-B 的任务")])
            .unwrap();
        let it = &r.result["items"][0];
        (
            it["key"].as_str().unwrap().to_owned(),
            it["id"].as_str().unwrap().to_owned(),
        )
    };
    assert_eq!(key, "A-T-B-S2-T-0001");
    let full = format!("A-T-B~{id}");
    let got = w
        .svc
        .task_get(&agent(), "A-T-B", &TaskGetRequest::new(&full))
        .unwrap();
    assert_eq!(key_of(&got), key);
    for project in [None, Some("A-T-B")] {
        let found = search(&w, project, &full).unwrap();
        assert_eq!(found["entity_type"], "WORK_ITEM", "{project:?}: {found}");
    }
    let all = list_all(&w, &full).unwrap();
    assert_eq!(all["items"][0]["key"], key.as_str(), "{all}");
}

/// P1-04：显式 project 先限定范围再解析：别的项目里的歧义挡不住它。
#[test]
fn an_explicit_project_is_not_blocked_by_ambiguity_elsewhere() {
    let w = world("numbering-explicit");
    synced(&w, 1, 2);
    let (key, a) = create(&w, "甲");
    let (_, b) = create(&w, "乙");
    let tail = &a[a.len() - 6..];
    let b2 = format!("{}{tail}", &b[..b.len() - 6]);
    w.exec(&format!(
        "UPDATE work_items SET id = '{b2}' WHERE project_id = 'PA' AND id = '{b}'"
    ));
    alias(&w, &key, &b2);
    let ambiguous = format!("{key}~{tail}");
    // 不指定：ATM 里歧义。
    assert_eq!(
        search(&w, None, &ambiguous).unwrap_err().reason,
        Some("SUFFIX")
    );
    // 指定 EMP：只在 EMP 里解析，那里认不出这个编号，照原来全文搜索（不报 ATM 的歧义）。
    let other = search(&w, Some("EMP"), &ambiguous).unwrap();
    assert_ne!(other["exact"], true, "{other}");
    // 项目代码有两种解释时也一样：指定了其中一个就只看它。
    two_interpretations(&w);
    assert_eq!(
        search(&w, None, "ATM-S2-T-0001").unwrap_err().reason,
        Some("PROJECT_CODE")
    );
    let named = search(&w, Some("ATM-S2"), "ATM-S2-T-0001").unwrap();
    assert!(named.to_string().contains("ATM-S2 的第一个"), "{named}");
}

/// P2-01：后缀出口的确定性往返。规格 §10.5 的两个 ID 末尾 11 位相同（`6Y8V9W0X1Y2`），后缀区分不开，
/// 格式化出 `CODE~<完整 ID>`；把服务输出的编号原样交回各个入口，只影响选中的那一条。
const HOLDER: &str = "01JFZ8M2Q4G7R5T6Y8V9W0X1Y2";
const OTHER: &str = "01JFZ9AAAAG7R5T6Y8V9W0X1Y2";

#[test]
fn the_suffix_exit_round_trips_for_tasks() {
    let w = world("numbering-exit-task");
    synced(&w, 1, 2);
    w.exec(&format!(
        "INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at) VALUES
           ('PA', '{HOLDER}', 3000001, 'O1', 'TASK', '持有者', 'READY', 'NORMAL', '{T0}', '{T0}'),
           ('PA', '{OTHER}', 3000002, 'O1', 'TASK', '另一条', 'READY', 'NORMAL', '{T0}', '{T0}');"
    ));
    alias(&w, "ATM-S2-T-0001", OTHER);
    let shown = key_of(&get(&w, "ATM-S2-T-0001").unwrap());
    assert_eq!(shown, format!("ATM~{HOLDER}"));
    assert_eq!(key_of(&get(&w, &shown).unwrap()), shown);
    let all = list_all(&w, &shown).unwrap();
    assert_eq!(all["items"][0]["key"], shown.as_str(), "{all}");
    for project in [None, Some("ATM")] {
        let found = search(&w, project, &shown).unwrap();
        assert!(found.to_string().contains("持有者"), "{found}");
    }
    w.s1(p(&shown, Operation::Start)).unwrap();
    assert_eq!(
        w.scalar(&format!(
            "SELECT status FROM work_items WHERE id = '{HOLDER}'"
        )),
        "IN_PROGRESS"
    );
    assert_eq!(
        w.scalar(&format!(
            "SELECT status FROM work_items WHERE id = '{OTHER}'"
        )),
        "READY"
    );
}

#[test]
fn the_suffix_exit_round_trips_for_records() {
    let w = world("numbering-exit-record");
    synced(&w, 1, 2);
    w.exec(&format!(
        "INSERT INTO records (project_id, id, local_no, kind, title, summary, importance, status, actor, created_at, updated_at) VALUES
           ('PA', '{HOLDER}', 3000001, 'DECISION', '持有的决定', 's', 'NORMAL', 'ACTIVE', 'claude', '{T0}', '{T0}'),
           ('PA', '{OTHER}', 3000002, 'DECISION', '另一个决定', 's', 'NORMAL', 'ACTIVE', 'claude', '{T0}', '{T0}');
         INSERT INTO sync_aliases (project_id, old_key, entity_type, entity_id, origin_site, merged_at, src)
           VALUES ('PA', 'ATM-S2-D-001', 'RECORD', '{OTHER}', 1, '{T0}', 'RENUMBER');"
    ));
    let first = search(&w, Some("ATM"), "ATM-S2-D-001").unwrap();
    let shown = first["entity"]["key"]
        .as_str()
        .unwrap_or_else(|| panic!("{first}"))
        .to_owned();
    assert_eq!(shown, format!("ATM~{HOLDER}"));
    for project in [None, Some("ATM")] {
        let found = search(&w, project, &shown).unwrap();
        assert_eq!(found["entity_type"], "RECORD", "{project:?}: {found}");
        assert!(found.to_string().contains("持有的决定"), "{found}");
    }
}

// ---------- 评审第 3 轮（output/peer-sync-code-wi0102-r3.md） ----------

/// P1-03：同步过的项目拒绝按内部存储编号写的 `ATM-T-3000001`（S2 段第 1 号的 local_no）；跨项目列表不再用旧规则
/// 把它重新解释成 local_no，和 `task_get`、单项目列表一样认不出。
#[test]
fn the_cross_project_list_never_resolves_a_stored_number_the_synced_rules_reject() {
    let w = world("numbering-stored-number");
    synced(&w, 1, 2);
    let (key, id) = create(&w, "S2 的第一个");
    assert_eq!(
        (key.as_str(), local_no(&w, &id)),
        ("ATM-S2-T-0001", 3_000_001)
    );
    let raw = "ATM-T-3000001";
    assert_eq!(
        get(&w, raw).unwrap_err().code,
        ErrorCode::WORK_ITEM_NOT_FOUND
    );
    let all = list_all(&w, raw).unwrap();
    assert_eq!(all["items"].as_array().unwrap().len(), 0, "{all}");
    let one = w
        .svc
        .task_list(
            &agent(),
            "ATM",
            &TaskListRequest {
                query: Some(raw.into()),
                ..TaskListRequest::default()
            },
        )
        .unwrap();
    assert_eq!(one["items"].as_array().unwrap().len(), 0, "{one}");
}

/// 同一输入在从未同步的项目里保持原行为：大编号按原来的规则就是 local_no。
#[test]
fn a_large_number_in_a_never_synced_project_keeps_the_old_rule() {
    let w = world("numbering-large-legacy");
    w.exec(&format!(
        "INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('PA', 'WBIG', 3000001, 'O1', 'TASK', '大编号', 'READY', 'NORMAL', '{T0}', '{T0}');"
    ));
    let all = list_all(&w, "ATM-T-3000001").unwrap();
    assert_eq!(all["items"][0]["key"], "ATM-T-3000001", "{all}");
    assert_eq!(key_of(&get(&w, "ATM-T-3000001").unwrap()), "ATM-T-3000001");
    // 本机没有这个代码的项目：原来的写法照原来按编号查（查不到），不按文字查。
    create(&w, "标题里写着 NOPE-T-0001");
    let none = list_all(&w, "NOPE-T-0001").unwrap();
    assert_eq!(none["items"].as_array().unwrap().len(), 0, "{none}");
}

/// 评审第 4 轮 P1-01：原来的规则切出的代码是空串（`-T-0001`）或含 `~`（`AB~C-T-0001`）时，原来照样按编号查
/// （`p.code = ''` 之类，查不到），不按文字查；标题里写着这些字的任务不会因此被列出来。原来的规则认不出的
/// （`-T-` 后面没有数字）照原来按文字查。
#[test]
fn the_cross_project_list_keeps_the_old_rule_for_codes_no_project_can_have() {
    let w = world("numbering-empty-code");
    create(&w, "标题里写着 -T-0001");
    create(&w, "标题里写着 AB~C-T-0001");
    for query in ["-T-0001", "-t-0001", "AB~C-T-0001", "~-T-0001"] {
        let none = list_all(&w, query).unwrap();
        assert_eq!(
            none["items"].as_array().unwrap().len(),
            0,
            "{query}: {none}"
        );
    }
    // 阳性对照：原来的规则认不出的照样按文字查到。
    let text = list_all(&w, "-T-").unwrap();
    assert_eq!(text["items"].as_array().unwrap().len(), 2, "{text}");
}

/// 评审第 5 轮 P1-01：从未同步时，不指定项目的精确搜索照原来用 `public_key`（输入原样的 ASCII 大写）取项目代码，
/// 项目不存在的报错（错误码、文案、`details`）与原来逐字节相同。公共查询为查找规范化过的代码（Unicode 大写、
/// 原规则切出的含 `~` 的代码）不进入报错。
#[test]
fn a_never_synced_search_reports_a_missing_project_exactly_as_before() {
    let w = world("numbering-search-error");
    create(&w, "标题里写着 é~X-T-0001 与 ß-T-0001");
    for (query, project) in [
        ("é~X-T-0001", "é~X"),
        ("é~X-R-001", "é~X"),
        ("é~X-D-001", "é~X"),
        ("ß-T-0001", "ß"),
        ("ß-R-001", "ß"),
        ("nope-t-0001", "NOPE"),
        ("  Nope-R-001 ", "NOPE"),
    ] {
        let e = search(&w, None, query).unwrap_err();
        assert_eq!(e.code, ErrorCode::PROJECT_NOT_FOUND, "{query}: {e:?}");
        assert_eq!(e.message, format!("项目 {project} 不存在"), "{query}");
        assert_eq!(
            Value::Object(e.details.clone()),
            json!({ "project": project }),
            "{query}"
        );
        // 与显式指定同一个项目时（这条路径原样保留）的报错完全相同。
        let explicit = search(&w, Some(project), query).unwrap_err();
        assert_eq!(
            (explicit.code, explicit.message, explicit.details),
            (e.code, e.message, e.details),
            "{query}"
        );
    }
}
