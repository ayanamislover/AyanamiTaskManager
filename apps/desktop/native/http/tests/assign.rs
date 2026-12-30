//! 交给另一台电脑（ADR-021 第 3 节）经真实监听器：交出那一刻现查代码状态、回执里的提醒、每个报错照 `fix` 走一步
//! 就能继续，以及同步来的项目在新电脑上认目录。规则本身在 `atm-service` 的 `tests/assign.rs`。

mod support;

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use support::*;

fn ok(r: &Value) -> Value {
    assert_ne!(r["isError"], json!(true), "{r}");
    r["structuredContent"].clone()
}

fn err(r: &Value) -> Value {
    assert_eq!(r["isError"], json!(true), "{r}");
    r["structuredContent"].clone()
}

fn exec(w: &World, sql: &str) {
    let sql = sql.to_owned();
    w.svc
        .store()
        .write(move |tx| tx.execute_batch(&sql))
        .unwrap();
}

/// 这台是 `site` 号；1 号叫 mac-mini，2 号叫「办公室」。
fn join(w: &World, site: u16) {
    exec(
        w,
        &format!(
            "INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
               VALUES (1, 'SP', 'pc-00000000000{site}', {site}, '5a5a00000000000{site}', 1, '0000000000000000', 'ACTIVE',
                       '2026-10-07T00:00:00.000Z')"
        ),
    );
    w.svc
        .store()
        .write(|tx| {
            let names = [(1, "mac-mini".to_owned()), (2, "办公室".to_owned())];
            atm_service::sites::store_names(tx, &names.into()).map(|_| ())
        })
        .unwrap();
}

fn git(cwd: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=atm",
            "-c",
            "user.email=atm@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

fn repo(w: &World, name: &str) -> PathBuf {
    let dir = w.dir.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("a.txt"), "一\n").unwrap();
    git(&dir, &["add", "a.txt"]);
    git(&dir, &["commit", "-q", "-m", "first"]);
    dir
}

fn patch(w: &World, session: &str, args: Value) -> Value {
    let mut a = json!({"session": session});
    a.as_object_mut()
        .unwrap()
        .extend(args.as_object().unwrap().clone());
    call(w, "core", "atm_task_patch", a)
}

/// 照 `fix.call` 原样执行。
fn follow(w: &World, e: &Value) -> Value {
    let c = &e["fix"]["call"];
    call(
        w,
        "core",
        c["name"].as_str().unwrap(),
        c["arguments"].clone(),
    )
}

/// 任务最近一条进度。
fn last_progress(w: &World) -> String {
    w.svc
        .store()
        .read(|tx| {
            tx.query_row(
                "SELECT summary FROM progress_updates ORDER BY created_at DESC, id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
        })
        .unwrap()
}

/// 代码状态是交出那一刻的，不是开工时记下的；没提交、没推送的随任务带过去，密钥留下并在回执里点名，推送以后再交就
/// 没有要带的了。
#[test]
fn the_code_is_looked_at_when_the_task_is_handed_over() {
    let w = world("assign-git");
    join(&w, 1);
    let dir = repo(&w, "repo");
    let s = ok(&call(
        &w,
        "core",
        "atm_begin",
        json!({"agent_id": "claude-code", "cwd": dir.display().to_string(), "project": w.project}),
    ))["session"]
        .as_str()
        .unwrap()
        .to_owned();
    ok(&patch(
        &w,
        &s,
        json!({"task_key": w.task, "operation": "start"}),
    ));
    // 开工之后换了分支、改了两处。
    git(&dir, &["checkout", "-q", "-b", "feat/x"]);
    std::fs::write(dir.join("a.txt"), "二\n").unwrap();
    std::fs::write(dir.join("b.txt"), "新的\n").unwrap();
    std::fs::write(dir.join(".env"), "KEY=1\n").unwrap();
    let r = ok(&patch(
        &w,
        &s,
        json!({"task_key": w.task, "operation": "assign", "assign_to": "办公室", "note": "剩测试"}),
    ));
    assert_eq!(r["assigned"]["to"], "办公室", "{r}");
    assert!(r["assigned"].get("next").is_none(), "{r}");
    let code = r["assigned"]["code"].as_str().unwrap();
    assert!(
        code.contains("3 处改动没提交") && code.contains("有提交没推送") && code.contains("别关机"),
        "{code}"
    );
    let warning = r["assigned"]["warning"].as_str().unwrap();
    assert!(warning.starts_with("没带过去：.env"), "{warning}");
    assert_eq!(r["entities"][0]["key"], json!(w.task), "{r}");
    let note = last_progress(&w);
    assert!(
        note.starts_with("剩测试\n代码：分支 feat/x @ ") && note.contains("3 处改动没提交"),
        "{note}"
    );

    // 提交、推送之后再交一次，没再带说明：代码那行跟着更新，原来的话还在，没有要带的，也不再提醒。
    std::fs::remove_file(dir.join(".env")).unwrap();
    let remote = w.dir.join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare"]);
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "second"]);
    git(
        &dir,
        &["remote", "add", "origin", &remote.display().to_string()],
    );
    git(&dir, &["push", "-q", "origin", "feat/x"]);
    // 推送真的发生过，地址换成网上的：只在这台盘上的远端，那台够不到。
    let url = "https://example.invalid/a.git";
    git(&dir, &["remote", "set-url", "origin", url]);
    let r = ok(&patch(
        &w,
        &s,
        json!({"task_key": w.task, "operation": "assign", "assign_to": "办公室"}),
    ));
    assert!(r["assigned"].get("warning").is_none(), "{r}");
    let said = r["assigned"]["code"].as_str().unwrap();
    assert!(
        said.starts_with("没有要带的：") && said.ends_with("repo 里都已提交并推送"),
        "{r}"
    );
    let note = last_progress(&w);
    assert!(
        note.starts_with("剩测试\n代码：分支 feat/x @ ") && note.ends_with("，都已提交并推送"),
        "{note}"
    );
    assert_eq!(note.matches("代码：").count(), 1, "{note}");
}

/// 带着代码交过来的任务：begin 回执里就有取代码的那条命令，说明写满了也不挤掉它；直接开工的，开工回执里有。
#[test]
fn the_receipts_say_how_to_take_the_code() {
    let w = world("assign-take");
    join(&w, 1);
    let dir = repo(&w, "repo");
    std::fs::write(dir.join("a.txt"), "二\n").unwrap();
    let begin = |cwd: &Path| {
        ok(&call(
            &w,
            "core",
            "atm_begin",
            json!({"agent_id": "claude-code", "cwd": cwd.display().to_string(), "project": w.project}),
        ))
    };
    let s = begin(&dir)["session"].as_str().unwrap().to_owned();
    let start = json!({"task_key": w.task, "operation": "start"});
    let r = ok(&patch(&w, &s, start.clone()));
    assert!(r.get("code").is_none(), "{r}");
    let note = "做到哪、下一步是什么。".repeat(45);
    ok(&patch(
        &w,
        &s,
        json!({"task_key": w.task, "operation": "assign", "assign_to": "办公室", "note": note}),
    ));
    // 从这里起当作自己是 2 号机：记录与代码都已经到了。
    let carry = w.svc.carry();
    let sent = carry.outgoing().unwrap();
    assert_eq!(sent.len(), 1);
    assert!(carry.receive(&carry.blob(&sent[0]).unwrap()).unwrap());
    std::fs::rename(&dir, w.dir.join("那台的")).unwrap();
    exec(
        &w,
        "UPDATE sync_space SET site = 2;
         UPDATE projects SET home_site = 1;
         UPDATE agent_sessions SET origin_site = 1;
         UPDATE events SET payload_json = json_set(payload_json, '$.site', 1) WHERE type = 'work.assigned'",
    );
    let r = begin(&w.dir);
    let command = r["assigned"][0]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"));
    // 这台还没有它的仓库：说怎么准备。没照做就先开了工，回执里还是这句；项目登记过一个还不是仓库的目录，也一样。
    let s = r["session"].as_str().unwrap();
    let args = format!(
        "project:\"{}\", session:\"{s}\", allow_project_create:true",
        w.project
    );
    assert!(
        command.contains("git init") && command.contains(&args),
        "{command}"
    );
    exec(
        &w,
        "INSERT INTO project_paths (id, project_id, path_key, canonical_path, is_primary, last_seen_at)
         VALUES ('PP', (SELECT id FROM projects), 'empty', 'empty', 1, '2026-10-01T00:00:00.000Z')",
    );
    let r = ok(&patch(&w, s, start.clone()));
    assert_eq!(r["code"], json!(command), "{r}");
    // 照着做：仍是原来的会话，任务还在它名下，命令有了。
    let api = w.dir.join("api");
    std::fs::create_dir_all(&api).unwrap();
    git(&api, &["init", "-q"]);
    let there = json!({"agent_id": "claude-code", "cwd": api.display().to_string()});
    let mut again = there.clone();
    again["project"] = json!(w.project);
    again["session"] = json!(s);
    again["allow_project_create"] = json!(true);
    let r = ok(&call(&w, "core", "atm_begin", again));
    assert_eq!(r["session"], json!(s), "{r}");
    assert_eq!(r["currentTask"]["key"], json!(w.task), "{r}");
    let command = r["currentTask"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"));
    assert!(
        command.starts_with("git -C \"")
            && command.contains("/assign-take/api\" fetch --no-auto-gc \"")
            && command.contains("/sync/handoff/in/"),
        "{command}"
    );
    // 还没取，再开一次工、一次开几个，都还给。
    let r = ok(&patch(&w, s, start));
    assert_eq!(r["code"], json!(command), "{r}");
    let new = json!({"session": s, "items": [{"title": "另一个", "status": "READY"}]});
    let new = ok(&call(&w, "core", "atm_task_create", new));
    let both = [&new["refs"]["1"], &json!(w.task)]
        .map(|k| json!({"task_key": k, "operation": "start", "note": "先看一遍"}));
    let r = ok(&patch(&w, s, json!({ "items": both })));
    assert_eq!(r["code"], json!(command), "{r}");
    ok(&patch(
        &w,
        s,
        json!({"task_key": w.task, "operation": "complete", "evidence": ["做完了"]}),
    ));
    // 目录登记下来了：以后在那里照常开工，不带 project 也是它。
    let r = ok(&call(&w, "core", "atm_begin", there));
    assert_eq!(r["project"], json!(w.project), "{r}");
}

/// 交来的任务还没有代码：在同名的空目录里开工，之后才 `git init`、写代码、记进度，仓库就在那里或在它下一层。交回去时代码
/// 跟着走，直接收工也说得出来。
#[test]
fn a_repository_made_after_beginning_is_handed_back() {
    for (name, below) in [("init-later", None), ("init-later-below", Some("api"))] {
        let w = world(name);
        join(&w, 2);
        exec(&w, "UPDATE projects SET home_site = 1");
        let top = w.dir.join(&w.project);
        let dir = below.map_or(top.clone(), |b| top.join(b));
        std::fs::create_dir_all(&dir).unwrap();
        let begin = |dir: &Path| {
            let args = json!({"agent_id": "claude-code", "cwd": dir.display().to_string(), "project": w.project});
            let r = ok(&call(&w, "core", "atm_begin", args));
            r["session"].as_str().unwrap().to_owned()
        };
        begin(&top);
        // 用例的目录在 ATM 自己的仓库里，真实的空目录不在任何仓库里。
        exec(
            &w,
            "UPDATE project_paths SET git_common_dir = NULL;
             UPDATE agent_sessions SET git_common_dir = NULL",
        );
        let s = begin(&dir);
        git(&dir, &["init", "-q"]);
        std::fs::write(dir.join("a.txt"), "一\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "first"]);
        std::fs::write(dir.join("a.txt"), "一半\n").unwrap();
        let progress = json!({"session": s, "task_key": w.task, "summary": "写了一半"});
        ok(&call(&w, "core", "atm_progress_add", progress));
        let seen: Option<String> = w
            .svc
            .store()
            .read({
                let s = s.clone();
                move |tx| {
                    let sql = "SELECT git_common_dir FROM agent_sessions WHERE id = ?1";
                    tx.query_row(sql, [s], |r| r.get(0))
                }
            })
            .unwrap();
        let real = |p: PathBuf| std::fs::canonicalize(p).unwrap();
        let made = real(dir.join(".git"));
        assert_eq!(
            seen.map(|g| real(g.into())),
            Some(made),
            "the session noticed it"
        );
        let assign = |to: &str| {
            let args = json!({"task_key": w.task, "operation": "assign", "assign_to": to});
            ok(&patch(&w, &s, args))
        };
        let r = assign("mac-mini");
        assert!(r["assigned"]["code"].is_string(), "{name}: {r}");
        assert!(r["assigned"].get("warning").is_none(), "{name}: {r}");
        assign("here");
        let start = json!({"task_key": w.task, "operation": "start"});
        ok(&patch(&w, &s, start));
        let end = json!({"session": s, "summary": "先到这"});
        let r = ok(&call(&w, "core", "atm_end", end));
        assert!(r["code_left"].is_string(), "{name}: {r}");
    }
}

/// 直接收工、没有交：还有没提交、没推送的代码时，回执和写给那台看的进度都说代码留在这台。干净的、没开同步的不提。
#[test]
fn ending_with_unfinished_code_says_where_it_stays() {
    for (name, synced, edited, pushed, left) in [
        ("end-dirty", true, true, true, "，1 处改动没提交"),
        ("end-committed", true, false, false, "，有提交没推送"),
        ("end-clean", true, false, true, ""),
        ("end-alone", false, true, false, ""),
    ] {
        let w = world(name);
        if synced {
            join(&w, 1);
        }
        let dir = repo(&w, "repo");
        if pushed {
            git(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        }
        let begun = ok(&call(
            &w,
            "core",
            "atm_begin",
            json!({"agent_id": "claude-code", "cwd": dir.display().to_string(), "project": w.project}),
        ));
        let s = begun["session"].as_str().unwrap();
        ok(&patch(
            &w,
            s,
            json!({"task_key": w.task, "operation": "start"}),
        ));
        if edited {
            std::fs::write(dir.join("a.txt"), "一半\n").unwrap();
        }
        let r = ok(&call(
            &w,
            "core",
            "atm_end",
            json!({"session": s, "summary": "接口写到一半", "next": ["写 delete"]}),
        ));
        assert_eq!(r["outcome"], "paused", "{r}");
        let said = r["code_left"].as_str().unwrap_or_default();
        assert_eq!(said.is_empty(), left.is_empty(), "{name}: {r}");
        assert!(said.contains(left), "{name}: {r}");
        if synced {
            let told = last_progress(&w);
            let words = "接口写到一半\n下一步：写 delete";
            let line = told.strip_prefix(words).unwrap();
            if left.is_empty() {
                assert_eq!(line, "", "{name}");
            } else {
                assert!(line.starts_with("\n代码：分支 main @ "), "{told}");
                assert!(
                    line.ends_with(&format!("{left}，只在 mac-mini 上")),
                    "{told}"
                );
            }
        }
    }
}

/// 没有目录、或目录不在仓库里：照样交，不提代码。
#[test]
fn no_repository_does_not_stand_in_the_way() {
    let w = world("assign-no-git");
    join(&w, 1);
    ok(&patch(
        &w,
        &w.session,
        json!({"task_key": w.task, "operation": "start"}),
    ));
    let r = ok(&patch(
        &w,
        &w.session,
        json!({"task_key": w.task, "operation": "assign", "assign_to": "s2", "note": "剩测试"}),
    ));
    assert!(r["assigned"].get("warning").is_none(), "{r}");
    assert_eq!(last_progress(&w), "剩测试");
}

/// 每个报错都照 `fix` 走一步就能继续，或说清该找谁。
#[test]
fn every_refusal_says_the_next_step() {
    let w = world("assign-fix");
    let assign = |to: Value| {
        patch(
            &w,
            &w.session,
            json!({"task_key": w.task, "operation": "assign", "assign_to": to}),
        )
    };
    // 没开同步：只有用户能开。
    let e = err(&assign(json!("办公室")));
    assert_eq!(e["fix"]["kind"], "ask_user", "{e}");
    assert!(
        e["fix"]["message"].as_str().unwrap().contains("多台电脑"),
        "{e}"
    );

    join(&w, 1);
    let e = err(&assign(json!("笔记本")));
    assert_eq!(e["code"], "INVALID_ARGUMENT");
    assert_eq!(
        e["problems"][0]["allowed"],
        json!(["mac-mini", "办公室", "here"]),
        "{e}"
    );
    assert_eq!(e["fix"]["param"], "assign_to", "{e}");
    // 没写给谁；别的操作带了它；和别的一起放进 items。
    let e = err(&patch(
        &w,
        &w.session,
        json!({"task_key": w.task, "operation": "assign"}),
    ));
    assert_eq!(e["problems"][0]["path"], "assign_to", "{e}");
    let e = err(&patch(
        &w,
        &w.session,
        json!({"task_key": w.task, "operation": "start", "assign_to": "here"}),
    ));
    assert_eq!(e["problems"][0]["path"], "assign_to", "{e}");

    // 交出去的，这台开工被拦：照 fix 拿回来，回执里就是开工的下一步。
    ok(&assign(json!("办公室")));
    let e = err(&patch(
        &w,
        &w.session,
        json!({"task_key": w.task, "operation": "start"}),
    ));
    assert_eq!(e["code"], "TASK_ALREADY_CLAIMED");
    assert!(e["message"].as_str().unwrap().contains("办公室"), "{e}");
    let back = ok(&follow(&w, &e));
    assert_eq!(back["assigned"]["to"], "mac-mini", "{back}");
    let next = &back["assigned"]["next"];
    assert_eq!(next["operation"], "start");
    ok(&patch(&w, &w.session, next.clone()));
    // 空串是不指定，正做着的不受影响。
    let r = ok(&assign(json!("")));
    assert_eq!(r["assigned"], json!({"to": null}), "{r}");
    assert_eq!(r["entities"][0]["claimed_by_session_id"], json!(w.session));
}

/// 另一台还领着：直接开工也好、去拿也好，都说等多久，照 `fix` 等到那时就拿过来。
#[test]
fn a_live_claim_on_the_other_computer_says_how_long_to_wait() {
    let w = world("assign-wait");
    join(&w, 1);
    ok(&patch(
        &w,
        &w.session,
        json!({"task_key": w.task, "operation": "start"}),
    ));
    let mine = ok(&call(
        &w,
        "core",
        "atm_begin",
        json!({"agent_id": "codex", "project": w.project, "cwd": w.dir.display().to_string()}),
    ))["session"]
        .as_str()
        .unwrap()
        .to_owned();
    exec(
        &w,
        &format!(
            "UPDATE agent_sessions SET origin_site = 2 WHERE id = '{}'",
            w.session
        ),
    );
    let start = json!({"task_key": w.task, "operation": "start"});
    let take = json!({"task_key": w.task, "operation": "assign", "assign_to": "here", "note": "那台断电了"});
    let progress = json!({"session": mine, "task_key": w.task, "summary": "做了一点"});
    for r in [
        patch(&w, &mine, start.clone()),
        call(&w, "core", "atm_progress_add", progress),
        patch(&w, &mine, take),
    ] {
        let e = err(&r);
        assert_eq!(e["code"], "TASK_ALREADY_CLAIMED", "{e}");
        assert!(e["message"].as_str().unwrap().contains("办公室"), "{e}");
        assert_eq!(e["fix"]["kind"], "wait", "{e}");
        let ms = e["fix"]["retry_after_ms"].as_i64().unwrap();
        assert!(ms > 9 * 60_000 && ms <= 10 * 60_000, "{ms}");
        let call = &e["fix"]["call"];
        assert_eq!(call["name"], "atm_task_patch", "{e}");
        assert_eq!(call["arguments"]["assign_to"], "here", "{e}");
    }

    exec(
        &w,
        "UPDATE work_items SET claim_lease_until = '2000-01-01T00:00:00.000Z'",
    );
    // 过期以后还是直接开工：照 `fix` 拿过来，再照回执开工。
    let e = err(&patch(&w, &mine, start));
    assert_eq!(e["fix"]["kind"], "call", "{e}");
    let r = ok(&follow(&w, &e));
    ok(&patch(&w, &mine, r["assigned"]["next"].clone()));
}

/// 正常收工：另一台开工的回执里就有「做到哪、下一步」，项目里别的东西再多也不用另查。
#[test]
fn the_closing_words_are_in_the_other_computers_begin_receipt() {
    let w = world("assign-end");
    join(&w, 1);
    ok(&patch(
        &w,
        &w.session,
        json!({"task_key": w.task, "operation": "start"}),
    ));
    let more: Vec<Value> = (0..12)
        .map(|i| json!({"title": format!("还没做的第 {i} 个任务，标题有正常那么长")}))
        .collect();
    ok(&call(
        &w,
        "core",
        "atm_task_create",
        json!({"session": w.session, "items": more}),
    ));
    ok(&call(
        &w,
        "core",
        "atm_end",
        json!({
            "session": w.session, "outcome": "paused",
            "summary": "接口写完了，单测全绿；e2e 只跑了一半，剩设置页那几条。",
            "next": ["先把设置页的 e2e 跑完，再改更新说明"],
        }),
    ));
    // 当作是从 2 号机同步来的。
    exec(
        &w,
        &format!(
            "UPDATE agent_sessions SET origin_site = 2, cwd = '/Users/me/atm' WHERE id = '{}'",
            w.session
        ),
    );
    let r = ok(&call(
        &w,
        "core",
        "atm_begin",
        json!({"agent_id": "claude-code", "project": w.project, "cwd": w.dir.display().to_string()}),
    ));
    assert_eq!(r["next"][0], json!(w.task), "{r}");
    assert_eq!(
        r["recentProgress"],
        "接口写完了，单测全绿；e2e 只跑了一半，剩设置页那几条。\n下一步：先把设置页的 e2e 跑完，再改更新说明",
        "{r}"
    );
}

/// 交过来的任务在 begin 回执里就看得全：说明写满了也不挤掉 `next`，不用再调一次 brief。
#[test]
fn a_full_note_fits_the_begin_receipt() {
    let w = world("assign-begin");
    join(&w, 1);
    // 旧任务一堆，都比交来的新。
    let more: Vec<Value> = (0..12)
        .map(|i| json!({"title": format!("还没做的第 {i} 个任务，标题有正常那么长")}))
        .collect();
    let note = "做到哪、下一步是什么。".repeat(45);
    assert!(note.chars().count() > 490);
    ok(&patch(
        &w,
        &w.session,
        json!({"task_key": w.task, "operation": "assign", "assign_to": "here", "note": note}),
    ));
    ok(&call(
        &w,
        "core",
        "atm_task_create",
        json!({"session": w.session, "items": more}),
    ));
    // 当作是从 2 号机同步来的。
    exec(
        &w,
        "UPDATE events SET payload_json = json_set(payload_json, '$.site', 2) WHERE type = 'work.assigned'",
    );
    let r = ok(&call(
        &w,
        "core",
        "atm_begin",
        json!({"agent_id": "codex", "project": w.project, "cwd": w.dir.display().to_string()}),
    ));
    assert_eq!(r["next"][0], json!(w.task), "{r}");
    assert_eq!(
        r["assigned"],
        json!([{"key": w.task, "from": "办公室", "note": note}]),
        "{r}"
    );
}

/// 同步来的项目：在仓库里开工先被要求认领，照 `fix` 再来一次就写好标记，以后（含别的工作区）不用再说。
#[test]
fn a_synced_project_is_bound_on_the_second_begin() {
    let w = world("assign-bind");
    join(&w, 2);
    exec(
        &w,
        "UPDATE projects SET home_site = 1, name = 'AyanamiTaskManager'; DELETE FROM project_paths;",
    );
    let dir = repo(&w, "ayanami-task-manager");
    let other = repo(&w, "website");
    let begin = |cwd: &Path| {
        call(
            &w,
            "core",
            "atm_begin",
            json!({"agent_id": "claude-code", "cwd": cwd.display().to_string(), "allow_project_create": true}),
        )
    };
    // 名字对不上：让它从名单里挑，不替它新建。
    let e = err(&begin(&other));
    assert_eq!(e["code"], "PROJECT_REQUIRED");
    assert_eq!(e["fix"]["kind"], "add_param", "{e}");
    assert_eq!(e["fix"]["param"], "project", "{e}");
    assert!(e["message"].as_str().unwrap().contains(&w.project), "{e}");

    let e = err(&begin(&dir));
    assert_eq!(e["code"], "PROJECT_REQUIRED");
    assert_eq!(e["fix"]["kind"], "call", "{e}");
    assert_eq!(e["fix"]["call"]["arguments"]["project"], json!(w.project));
    let r = ok(&follow(&w, &e));
    assert_eq!(r["project"], json!(w.project), "{r}");
    let marker = dir.join(".ayanami-task").join("project.json");
    let marker: Value = serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap();
    assert_eq!(marker["project_id"], json!(w.project_id));

    assert_eq!(ok(&begin(&dir))["project"], json!(w.project));
    let tree = w.dir.join("tree");
    git(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt",
            &tree.display().to_string(),
        ],
    );
    assert_eq!(ok(&begin(&tree))["project"], json!(w.project));
}
