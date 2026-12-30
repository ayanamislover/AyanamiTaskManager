//! 任务抽屉里的「交给 <电脑名>」（ADR-021 第 3 节）走的界面路由：读得到能选的电脑与现在归谁，交出时代码状态取自
//! 领着它的那个会话的目录，窗口里不写说明，带过去的是那个会话最后写的进度，回执带提醒。

mod support;

use atm_service::session::{BeginRequest, ProjectSelector};
use atm_service::work::{PatchItem, Target};
use serde_json::{Value, json};
use std::path::Path;
use support::*;

fn git(cwd: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=atm",
            "-c",
            "user.email=atm@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

#[test]
fn the_window_hands_a_task_over_with_the_holders_code_state() {
    let w = world("assign-window");
    let code = w.project("交接", "HAND");
    let objective = w.objective(&code, "目标");
    let key = w.task(&code, &objective, "做到一半");
    let item = format!("/api/v1/projects/{code}/ui/work-items/{key}");
    let patch = format!("/api/v1/projects/{code}/ui/work-items/patch");
    // 没开同步：界面不出「交给」。
    assert!(w.get(&item).get("computers").is_none());

    w.svc
        .store()
        .write(|tx| {
            tx.execute(
                "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
                 VALUES (1, 'SP', 'pc-000000000001', 1, '5a5a000000000001', 1, '0000000000000000', 'ACTIVE', ?1)",
                [T0],
            )?;
            let names = [(1, "书房".to_owned()), (2, "mac-mini".to_owned())];
            atm_service::sites::store_names(tx, &names.into()).map(|_| ())
        })
        .unwrap();
    let repo = w.dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "trunk"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    std::fs::write(repo.join("a.txt"), "改了\n").unwrap();
    let begun = w
        .svc
        .begin(
            &agent(),
            BeginRequest {
                selector: ProjectSelector {
                    code: Some(code.clone()),
                    ..ProjectSelector::default()
                },
                cwd: Some(repo.display().to_string()),
                ..BeginRequest::new("claude")
            },
        )
        .unwrap();
    let session = begun.result["session"]["id"].as_str().unwrap().to_owned();
    let id = w.svc.project_id(&agent(), &code).unwrap();
    w.svc
        .patch_work_items(
            &agent(),
            &Target::new(&id, Some(&session), "start-1"),
            vec![PatchItem {
                note: Some("接口写完了，剩联调".into()),
                ..PatchItem::new(&key, atm_domain::work::Operation::Start)
            }],
        )
        .unwrap();

    let before = w.get(&item);
    assert_eq!(
        before["computers"],
        json!([
            { "site": 1, "name": "书房", "here": true },
            { "site": 2, "name": "mac-mini", "here": false },
        ])
    );
    assert!(before.get("assignedTo").is_none(), "{before}");
    let r = w.ok(
        "POST",
        &patch,
        Some(json!({ "opId": "hand-1", "task_key": key, "operation": "assign", "assign_to": "mac-mini" })),
        200,
    );
    assert_eq!(r["assigned"]["to"], "mac-mini", "{r}");
    // 没推送的提交与没提交的改动随任务带过去，不用提醒。
    let code = r["assigned"]["code"].as_str().unwrap();
    assert!(code.contains("1 处改动没提交"), "{r}");
    assert!(r["assigned"].get("warning").is_none(), "{r}");
    let there = json!({ "site": 2, "name": "mac-mini", "here": false });
    assert_eq!(r["items"][0]["assignedTo"], there);
    let after = w.get(&item);
    assert_eq!(after["assignedTo"], there);
    assert_eq!(after["claimedBySessionId"], Value::Null);
    let summary: String = w
        .svc
        .store()
        .read(|tx| {
            tx.query_row(
                "SELECT summary FROM progress_updates ORDER BY created_at DESC, id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert!(
        summary.starts_with("接口写完了，剩联调\n代码：分支 trunk @ "),
        "{summary}"
    );

    // 拿回来、不指定都不用版本；错的名字说清有哪些。
    for (op, to) in [("hand-2", "here"), ("hand-3", "")] {
        w.ok(
            "POST",
            &patch,
            Some(json!({ "opId": op, "task_key": key, "operation": "assign", "assign_to": to })),
            200,
        );
    }
    assert!(w.get(&item).get("assignedTo").is_none());
    let bad = w.call(
        "POST",
        &patch,
        Some(json!({ "opId": "hand-4", "task_key": key, "operation": "assign", "assign_to": "没有这台" })),
    );
    assert_eq!(bad.status, 400, "{}", bad.body);
}
