//! 项目页每天看的两处数字：进度条的四段计数（06 #61）与已结束任务的列表（06 #62）。口径照搬 2.x 的用例
//! （tag v3.8.1 的 `ui-progress-strip.test.ts`、`progress-strip.test.ts`、`recent-closed-work-items.test.ts`）；
//! ui-bridge 的 compat 只比应答形状，不比数值。

use atm_domain::error::ErrorCode;
use atm_domain::work::{Operation, Status};
use atm_service::ui::WorkItemFilter;
use atm_service::work::{CreateItem, EditFields, PatchItem, ShelveRequest, Target};
use serde_json::{Value, json};

mod support;

use support::*;

/// 空项目 EMP 里也建几条：单库之后每条读都得按项目过滤，别的项目的任务不许混进来。
fn other_project(w: &World, titles: &[&str]) -> Vec<String> {
    let target = Target::new("PE", Some("EX"), w.next_op());
    let items = titles
        .iter()
        .map(|title| CreateItem {
            title: (*title).into(),
            ..CreateItem::default()
        })
        .collect();
    let r = w
        .svc
        .create_work_items(&agent(), &target, items)
        .unwrap()
        .result;
    let items = r["items"].as_array().unwrap();
    items
        .iter()
        .map(|i| i["key"].as_str().unwrap().to_owned())
        .collect()
}

/// 取消一条刚建的任务（版本还是 1）。
fn cancel(key: &str) -> PatchItem {
    PatchItem {
        cancel_reason: Some("不再需要".into()),
        ..p(key, Operation::Cancel).version(1)
    }
}

fn rename(w: &World, key: &str, title: &str) {
    let to = EditFields {
        title: Some(title.into()),
        ..EditFields::default()
    };
    w.s1(edit(key, w.version(key), to)).unwrap();
}

fn number(key: &str) -> i64 {
    key.rsplit('-').next().unwrap().parse().unwrap()
}

/// 进度条只有四段：已完成 / 进行中 / 等你 / 可开始。待整理、验收中、等待 Agent 算进行中，受阻与等待用户算等你，
/// 已完成只算 `since`（本次启动）之后完成的：历史完成不计，否则已完成段越堆越长。
#[test]
fn the_progress_strip_counts_four_segments_and_only_this_run() {
    let w = world("ui-strip");
    let strip = |since: &str| w.svc.ui_progress_strip(&user(), "ATM", since).unwrap();
    let ready = w.task("可开始");
    let backlog = w
        .create_as(
            &agent(),
            Some("S1"),
            vec![CreateItem {
                status: Some(Status::Backlog),
                ..item("待整理")
            }],
        )
        .unwrap()
        .result["items"][0]["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let driven = |title: &str, ops: &[PatchItem]| {
        let key = w.task(title);
        for op in ops {
            let step = PatchItem {
                task_key: key.clone(),
                ..op.clone()
            };
            w.s1(step).unwrap();
        }
        key
    };
    let start = || p("", Operation::Start);
    let claimed = driven("已领取", &[p("", Operation::Claim)]);
    let started = driven("进行中", &[start()]);
    let verifying = driven("验收中", &[start(), p("", Operation::Verify)]);
    let on_agent = driven(
        "等 Agent",
        &[start(), wait("", Operation::WaitAgent, "Agent 回话")],
    );
    let on_user = driven(
        "等用户",
        &[start(), wait("", Operation::WaitUser, "用户确认")],
    );
    let blocked = driven("受阻", &[start(), block("", "缺真机")]);
    let cancelled = driven("不做了", &[cancel("")]);
    let before = driven("上次启动完成", &[start(), p("", Operation::Complete)]);
    let untimed = driven("历史补登", &[start(), p("", Operation::Complete)]);
    let after = w.task("本次启动完成");
    // 搁置的先放一边，哪一段都不算它（ATM-T-1336）。
    let aside = ShelveRequest {
        task_key: w.task("先放一边的"),
        shelve: true,
        until: None,
        note: None,
    };
    w.svc
        .shelve_work_item(&user(), &w.target(None), aside)
        .unwrap();
    other_project(&w, &["别的项目的任务"]);
    // 每个状态各有一条，状态表本身先站得住。
    for (key, expected) in [
        (&ready, "READY"),
        (&backlog, "BACKLOG"),
        (&claimed, "CLAIMED"),
        (&started, "IN_PROGRESS"),
        (&verifying, "VERIFYING"),
        (&on_agent, "WAITING_AGENT"),
        (&on_user, "WAITING_USER"),
        (&blocked, "BLOCKED"),
        (&cancelled, "CANCELLED"),
        (&before, "DONE"),
        (&untimed, "DONE"),
        (&after, "READY"),
    ] {
        assert_eq!(status(&w, key), expected, "{key}");
    }
    // 上次启动时完成的一条，和早年直接登记为已完成、没有完成时间的一条（2.x 导进来的历史行）。
    w.exec(&format!(
        "UPDATE work_items SET completed_at = '2026-09-10T00:00:00.000Z', updated_at = '2026-09-10T00:00:00.000Z'
           WHERE project_id = 'PA' AND local_no = {};
         UPDATE work_items SET completed_at = NULL, updated_at = '2001-01-01T00:00:00.000Z'
           WHERE project_id = 'PA' AND local_no = {};",
        number(&before),
        number(&untimed)
    ));
    assert_eq!(
        strip(PAST),
        json!({ "since": PAST, "done": 1, "active": 5, "waiting": 2, "ready": 2 })
    );
    // 恰好在启动那一刻完成的算本次。
    assert_eq!(strip("2026-09-10T00:00:00.000Z")["done"], 1);

    // 「重启」：启动时间晚于上一条完成记录，上次完成的不再计入。
    let since = "2026-09-10T00:00:00.001Z";
    assert_eq!(strip(since)["done"], 0);
    // 本次只改标题：更新时间是新的，但没有新的完成。
    rename(&w, &before, "上次启动完成（改名）");
    rename(&w, &untimed, "历史补登（改名）");
    assert_eq!(strip(since)["done"], 0);
    w.s1(p(&after, Operation::Start)).unwrap();
    w.s1(p(&after, Operation::Complete)).unwrap();
    assert_eq!(strip(since)["done"], 1);
    // 旧任务重新打开再完成：按新的完成时间算，计入本次。
    w.s1(p(&before, Operation::Reopen).version(w.version(&before)))
        .unwrap();
    let reopened = strip(since);
    assert_eq!(
        (&reopened["done"], &reopened["active"]),
        (&json!(1), &json!(6))
    );
    w.s1(p(&before, Operation::Complete).version(w.version(&before)))
        .unwrap();
    assert_eq!(
        strip(since),
        json!({ "since": since, "done": 2, "active": 5, "waiting": 2, "ready": 1 })
    );
    assert_eq!(
        w.svc.ui_progress_strip(&user(), "EMP", PAST).unwrap(),
        json!({ "since": PAST, "done": 0, "active": 0, "waiting": 0, "ready": 1 })
    );
}

fn keys(page: &Value) -> Vec<String> {
    let items = page["items"].as_array().unwrap();
    items
        .iter()
        .map(|i| i["key"].as_str().unwrap().to_owned())
        .collect()
}

/// 已结束的任务按结束时间倒序分页，同一时刻按编号倒序，附带总数，不重不漏；游标只认本项目、本列表发出的那一串。
#[test]
fn closed_tasks_page_by_finish_time_and_refuse_foreign_cursors() {
    let w = world("ui-closed");
    let tasks: Vec<String> = ["t1", "t2", "t3", "t4", "t5", "t6"]
        .iter()
        .map(|title| w.task(title))
        .collect();
    let finish = |key: &str| {
        w.s1(p(key, Operation::Start)).unwrap();
        w.s1(p(key, Operation::Complete)).unwrap();
    };
    for n in [0, 1, 3, 4] {
        finish(&tasks[n]);
    }
    w.s1(cancel(&tasks[2])).unwrap();
    // 第六个保持未结束，不能出现在结果里。取消的没有完成时间，按更新时间排。
    for (n, at) in [
        (0, "2026-09-10T00:00:00.000Z"),
        (1, "2026-09-12T00:00:00.000Z"),
        (2, "2026-09-14T00:00:00.000Z"),
        (3, "2026-09-12T00:00:00.000Z"), // 与第二个同一时刻
        (4, "2026-09-11T00:00:00.000Z"),
    ] {
        w.exec(&format!(
            "UPDATE work_items SET completed_at = CASE WHEN status = 'DONE' THEN '{at}' ELSE NULL END, updated_at = '{at}'
               WHERE project_id = 'PA' AND local_no = {}",
            number(&tasks[n])
        ));
    }
    // 别的项目也有刚结束的任务：既不进这个列表，也不进总数。
    for key in other_project(&w, &["甲", "乙"]) {
        let target = Target::new("PE", Some("EX"), w.next_op());
        let done = vec![cancel(&key)];
        w.svc.patch_work_items(&agent(), &target, done).unwrap();
    }

    let closed = |project: &str, limit: usize, cursor: Option<&str>| {
        w.svc
            .ui_closed_work_items(&user(), project, Some(limit), cursor)
    };
    let expected: Vec<String> = [2, 3, 1, 4, 0].iter().map(|n| tasks[*n].clone()).collect();
    let first = closed("ATM", 2, None).unwrap();
    assert_eq!(keys(&first), expected[..2]);
    assert_eq!(first["hasMore"], true, "{first}");
    let mut seen = Vec::new();
    let mut page = first.clone();
    loop {
        assert_eq!(page["total"], 5, "{page}");
        seen.extend(keys(&page));
        let Some(cursor) = page["nextCursor"].as_str().map(str::to_owned) else {
            break;
        };
        page = closed("ATM", 2, Some(&cursor)).unwrap();
    }
    assert_eq!(seen, expected);
    assert_eq!(page["hasMore"], false, "{page}");

    // 改过一位的、别的项目的、任务列表那一种的游标都拒收。
    let refused = |project: &str, cursor: &str| {
        let e = closed(project, 2, Some(cursor)).unwrap_err();
        assert_eq!(e.code, ErrorCode::INVALID_CURSOR, "{e:?}");
    };
    let cursor = first["nextCursor"].as_str().unwrap();
    let mut forged = cursor.to_owned();
    let last = forged.pop().unwrap();
    forged.push(if last == 'A' { 'B' } else { 'A' });
    refused("ATM", &forged);
    refused("EMP", cursor);
    let foreign = closed("EMP", 1, None).unwrap();
    assert_eq!(foreign["total"], 2, "{foreign}");
    refused("ATM", foreign["nextCursor"].as_str().unwrap());

    // 任务列表按 `closed` 分成两组，省略时两组都在；它的游标换到这里、换一组都不认。
    let list = |closed: Option<bool>, limit: usize, cursor: Option<String>| {
        let filter = WorkItemFilter {
            closed,
            limit: Some(limit),
            cursor,
            ..WorkItemFilter::default()
        };
        w.svc.ui_work_items(&user(), "ATM", &filter)
    };
    let sorted = |closed: Option<bool>| {
        let mut keys = keys(&list(closed, 100, None).unwrap());
        keys.sort();
        keys
    };
    assert_eq!(sorted(Some(false)), [tasks[5].clone()]);
    assert_eq!(sorted(Some(true)), tasks[..5]);
    assert_eq!(sorted(None), tasks);
    let grouped = list(Some(true), 2, None).unwrap();
    let grouped = grouped["nextCursor"].as_str().unwrap();
    refused("ATM", grouped);
    let e = list(Some(false), 2, Some(grouped.to_owned())).unwrap_err();
    assert_eq!(e.code, ErrorCode::INVALID_CURSOR, "{e:?}");
}
