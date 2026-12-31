//! 搁置随项目同步（迁移 0013）：放到一边、拿回来都传得过去；遇到另一台的动静时按先后来。

mod apply_support;

use apply_support::{count, ctx, deliver, machine, sent, sync, write};
use atm_store::events::{NewEvent, append_event};
use atm_store::sync::lifecycle::{self, Membership};
use rusqlite::Connection;

const WORKED: &str = r#"{"worked":true}"#;

const SHELVED: &str = "SELECT count(*) FROM work_item_shelf WHERE project_id = 'P1' AND work_item_id = 'W1' AND state = 'SHELVED'";

fn shelve(c: &mut Connection, source: &str) {
    write(
        c,
        &format!(
            "INSERT INTO work_item_shelf (project_id, work_item_id, state, source, at, until)
             VALUES ('P1', 'W1', 'SHELVED', '{source}', '2026-12-10T00:00:00.000Z', '2027-01-02')"
        ),
    );
}

/// 单独给任务记一条进度，和服务写的一样：进展、任务行的修改时间、带 `worked` 的事件。
fn progress(c: &mut Connection, id: &str, task: &str, event: Option<&str>) {
    let tx = c.transaction().unwrap();
    tx.execute_batch(&format!(
        "INSERT INTO progress_updates (project_id, id, work_item_id, summary, summary_hash, actor, created_at)
           VALUES ('P1', '{id}', '{task}', 's', 'h', 'claude', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'));"
    ))
    .unwrap();
    if let Some(payload_json) = event {
        tx.execute(
            "UPDATE work_items SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
            [task],
        )
        .unwrap();
        let ev = NewEvent {
            project_id: "P1",
            kind: "work.progressed",
            actor_type: "agent",
            actor_id: "claude",
            session_id: None,
            aggregate_type: "WORK_ITEM",
            aggregate_id: task,
            correlation_id: None,
            op_id: None,
            payload_json,
            at: "2026-12-10T00:00:00.000Z",
        };
        append_event(&tx, &ev).unwrap();
    }
    atm_store::sync::flush(&tx).unwrap();
    tx.commit().unwrap();
}

/// 任务动了，触发器把它带回来。
fn work(c: &mut Connection, id: &str) {
    progress(c, id, "W1", Some(WORKED));
}

/// 有一个任务 W1 的电脑。
fn first(name: &str) -> Connection {
    let mut c = machine(name, 0);
    write(
        &mut c,
        "INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at)
           VALUES ('P1', 'O1', 1, 'o', 'ACTIVE', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');
         INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('P1', 'W1', 1, 'O1', 'TASK', 't', 'IN_PROGRESS', 'NORMAL', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');",
    );
    c
}

/// 两台连着的电脑，W1 都有。
fn pair(name: &str) -> (Connection, Connection) {
    let a = first(&format!("{name}-a"));
    let mut b = machine(&format!("{name}-b"), 1);
    sync(&a, &mut b);
    (a, b)
}

/// 两边把各自发出的全部交给对方，直到都没有新的。
fn settle(a: &mut Connection, b: &mut Connection) {
    for _ in 0..3 {
        sync(a, b);
        sync(b, a);
    }
}

fn shelved(a: &Connection, b: &Connection) -> (i64, i64) {
    (count(a, SHELVED), count(b, SHELVED))
}

#[test]
fn a_shelved_task_is_shelved_on_the_other_computer_and_comes_back_there_too() {
    let (mut a, mut b) = pair("shelf-over");
    shelve(&mut a, "USER");
    settle(&mut a, &mut b);
    assert_eq!(shelved(&a, &b), (1, 1));
    assert_eq!(
        count(
            &b,
            "SELECT count(*) FROM work_item_shelf WHERE until = '2027-01-02' AND source = 'USER'"
        ),
        1
    );
    // 在那一台接着做：两边都回来。
    work(&mut b, "PB");
    settle(&mut a, &mut b);
    assert_eq!(shelved(&a, &b), (0, 0));
    // 拿回来（KEPT）也传。
    shelve(&mut b, "AGENT");
    write(&mut b, "UPDATE work_item_shelf SET state = 'KEPT'");
    settle(&mut a, &mut b);
    assert_eq!(
        count(
            &a,
            "SELECT count(*) FROM work_item_shelf WHERE state = 'KEPT'"
        ),
        1
    );
}

/// 那一台先有的动静，搁置之后才传到：主动搁置的留着，自动搁置的让位——它判断「很久没动」时还不知道那边在做。
#[test]
fn news_from_before_the_shelving_only_undoes_an_automatic_one() {
    for (source, stays) in [("USER", 1), ("AGENT", 1), ("AUTO", 0)] {
        let (mut a, mut b) = pair(&format!("shelf-late-{source}"));
        work(&mut b, "PB");
        std::thread::sleep(std::time::Duration::from_millis(5));
        shelve(&mut a, source);
        settle(&mut a, &mut b);
        assert_eq!(shelved(&a, &b), (stays, stays), "{source}");
    }
}

/// 搁置之后那一台才动的，不管谁搁置的都回来，和一台电脑上一样。
#[test]
fn news_from_after_the_shelving_brings_the_task_back() {
    for source in ["USER", "AUTO"] {
        let (mut a, mut b) = pair(&format!("shelf-after-{source}"));
        shelve(&mut a, source);
        std::thread::sleep(std::time::Duration::from_millis(5));
        work(&mut b, "PB");
        settle(&mut a, &mut b);
        assert_eq!(shelved(&a, &b), (0, 0), "{source}");
    }
}

/// 两台断开的时候：这边搁置了，那边先做了一会儿、又主动搁置到别的日子。连上以后以那边后来的那次为准，不管这边是
/// 一次收到还是分两次收到（4.0 整栈评审 R1-2：收到前一笔时发的「回来」曾经压过后一笔）。
#[test]
fn shelving_again_after_some_work_wins_over_being_brought_back() {
    for at_once in [true, false] {
        let (mut a, mut b) = pair(&format!("shelf-again-{at_once}"));
        shelve(&mut a, "USER");
        std::thread::sleep(std::time::Duration::from_millis(5));
        work(&mut b, "PB");
        std::thread::sleep(std::time::Duration::from_millis(5));
        shelve(&mut b, "USER");
        write(&mut b, "UPDATE work_item_shelf SET until = '2027-03-01'");
        std::thread::sleep(std::time::Duration::from_millis(5));
        if !at_once {
            for one in sent(&b) {
                deliver(&mut a, &[one], &ctx());
            }
        }
        settle(&mut a, &mut b);
        for c in [&a, &b] {
            assert_eq!(
                count(
                    c,
                    "SELECT count(*) FROM work_item_shelf WHERE state = 'SHELVED' AND until = '2027-03-01'"
                ),
                1,
                "{at_once}"
            );
        }
    }
}

/// 上面那层在这边搁置着，那边不知道、只给子任务记了一条进展：整条线动了，两边都回来，和一台电脑上一样。做完的子任务
/// 上补一条进展不算（4.0 整栈评审第 2 轮 R2-2）；随别的操作带的一句说明也不算（第 3 轮 R3-1）。
#[test]
fn progress_on_a_subtask_brings_its_parent_back() {
    for (status, event, stays) in [
        ("IN_PROGRESS", Some(WORKED), 0),
        ("DONE", Some(WORKED), 1),
        ("IN_PROGRESS", None, 1),
    ] {
        let mut a = first("shelf-child-a");
        write(
            &mut a,
            &format!(
                "INSERT INTO work_items (project_id, id, local_no, objective_id, parent_id, type, title, status, priority, created_at, updated_at)
                   VALUES ('P1', 'W2', 2, 'O1', 'W1', 'TASK', 't', '{status}', 'NORMAL', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');"
            ),
        );
        let mut b = machine("shelf-child-b", 1);
        sync(&a, &mut b);
        shelve(&mut a, "USER");
        std::thread::sleep(std::time::Duration::from_millis(5));
        progress(&mut b, "PB", "W2", event);
        settle(&mut a, &mut b);
        assert_eq!(shelved(&a, &b), (stays, stays), "{status} {event:?}");
    }
}

/// 按项目恢复到建任务之前，搁置会留下而任务没了：带着它发布，不能让整个项目在另一台落不了库。
#[test]
fn a_shelved_row_without_its_task_does_not_hold_the_project_back() {
    let mut a = first("shelf-orphan-a");
    write(
        &mut a,
        "INSERT INTO work_item_shelf (project_id, work_item_id, state, source, at) VALUES ('P1', 'GONE', 'SHELVED', 'USER', 'x');
         UPDATE work_items SET title = 'after' WHERE id = 'W1';",
    );
    let mut b = machine("shelf-orphan-b", 1);
    let report = sync(&a, &mut b);
    assert_eq!(report.staged, 0, "{:?}", apply_support::inbox(&b));
    assert_eq!(
        count(&b, "SELECT count(*) FROM work_items WHERE title = 'after'"),
        1
    );
}

fn leave(c: &mut Connection) {
    let tx = c.transaction().unwrap();
    lifecycle::leave(&tx).unwrap();
    tx.commit().unwrap();
}

/// 退出之后回到原来的空间。
fn rejoin(c: &mut Connection, site: u16) {
    let me = Membership {
        space_id: "SP".into(),
        device_id: format!("pc-{site:012x}"),
        site,
        inc: format!("{:016x}", 0xabc0 + u64::from(site)),
    };
    let tx = c.transaction().unwrap();
    lifecycle::join_space(&tx, &me).unwrap();
    lifecycle::subscribe(&tx, "P1", "h", None).unwrap();
    tx.commit().unwrap();
}

/// 把项目整个发一遍：第一次连上，或退出之后再来。返回拆成了几条。
fn publish(a: &mut Connection) -> i64 {
    let tx = a.transaction().unwrap();
    atm_store::sync::lifecycle::publish_existing(&tx, "P1").unwrap();
    atm_store::sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    count(
        a,
        "SELECT json_extract(tx_json, '$.parts') FROM sync_outbox ORDER BY seq DESC LIMIT 1",
    )
}

/// 连上之前就搁置着的：发布时任务和检查项算刚发的、搁置算当初的时间，同一笔里过来，不能当成「搁置之后又动了」。
/// 大项目的一笔要拆成几条，检查项和搁置落在不同的两条里也一样；退出之后再来也一样，不管是把当初的记录重读一遍，还是
/// 原样重发一遍。
#[test]
fn tasks_shelved_before_connecting_stay_shelved() {
    for (items, parts) in [(1, 1), (1200, 2)] {
        stays_shelved_when_published(items, parts);
    }
}

fn stays_shelved_when_published(items: usize, parts: i64) {
    let mut a = machine(&format!("shelf-early-a{parts}"), 0);
    write(
        &mut a,
        "DELETE FROM sync_scope;
         INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at)
           VALUES ('P1', 'O1', 1, 'o', 'ACTIVE', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');
         INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('P1', 'W1', 1, 'O1', 'TASK', 't', 'IN_PROGRESS', 'NORMAL', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');",
    );
    write(
        &mut a,
        &format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {items})
             INSERT INTO checklist_items (project_id, id, work_item_id, title, kind, status, created_at, updated_at)
               SELECT 'P1', 'C' || i, 'W1', printf('%.4000c', 'x'), 'ACCEPTANCE', 'TODO', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z' FROM n"
        ),
    );
    work(&mut a, "PA");
    shelve(&mut a, "USER");
    write(&mut a, "INSERT INTO sync_scope VALUES ('P1', 'base')");
    assert_eq!(publish(&mut a), parts);
    let mut b = machine(&format!("shelf-early-b{parts}"), 1);
    settle(&mut a, &mut b);
    assert_eq!(shelved(&a, &b), (1, 1), "{parts}");
    let shelf = |c: &Connection| apply_support::heads(c)["shf|\"W1\""].clone();
    let before = shelf(&b);
    leave(&mut b);
    rejoin(&mut b, 1);
    let report = sync(&a, &mut b);
    assert!(
        report.applied >= usize::try_from(parts).unwrap(),
        "{report:?}"
    );
    settle(&mut a, &mut b);
    assert_eq!(shelved(&a, &b), (1, 1), "{parts}, read again");
    assert_eq!((shelf(&a), shelf(&b)), (before.clone(), before.clone()));
    assert_eq!(publish(&mut a), parts);
    settle(&mut a, &mut b);
    assert_eq!(shelved(&a, &b), (1, 1), "{parts}, again");
    assert_eq!((shelf(&a), shelf(&b)), (before.clone(), before));
    // 同步过的这一台换接一台新电脑。
    leave(&mut a);
    rejoin(&mut a, 0);
    assert_eq!(publish(&mut a), parts);
    let mut new = machine(&format!("shelf-early-c{parts}"), 1);
    settle(&mut a, &mut new);
    assert_eq!(shelved(&a, &new), (1, 1), "{parts}, a new computer");
    // 退出期间勾了一项，然后改了搁置的日期。
    leave(&mut a);
    write(
        &mut a,
        &format!("UPDATE checklist_items SET status = 'DONE' WHERE id = 'C{items}'"),
    );
    write(
        &mut a,
        "UPDATE work_item_shelf SET until = '2027-02-02', at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
    );
    rejoin(&mut a, 0);
    assert_eq!(publish(&mut a), parts);
    settle(&mut a, &mut b);
    for c in [&a, &b] {
        let kept =
            "SELECT count(*) FROM work_item_shelf WHERE state = 'SHELVED' AND until = '2027-02-02'";
        assert_eq!(count(c, kept), 1, "{parts}, changed while away");
    }
}

/// 跟着上层一起搁置的子任务，这台有在线会话正在做的留着。看的是落库之后还在不在做：退出期间先放掉领取、再搁置的，重新
/// 发布时合成一笔过来，已经没人在做，照样搁置。
#[test]
fn a_claim_let_go_in_the_same_record_no_longer_keeps_a_subtask_off_the_shelf() {
    for (name, let_go, kept) in [
        ("held", "", 1),
        (
            "let-go",
            "UPDATE work_items SET claimed_by_session_id = NULL WHERE id = 'W2';",
            0,
        ),
    ] {
        let (mut a, mut b) = pair(&format!("shelf-{name}"));
        write(
            &mut a,
            "INSERT INTO agents (project_id, id, display_name, client_kind, created_at, updated_at)
               VALUES ('P1', 'claude', 'Claude', 'cli', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');
             INSERT INTO agent_sessions (project_id, id, agent_id, role, work_state, connection_state, started_at, updated_at)
               VALUES ('P1', 'SA', 'claude', 'PRIMARY', 'WORKING', 'ONLINE', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');
             INSERT INTO work_items (project_id, id, local_no, objective_id, parent_id, type, title, status, priority, claimed_by_session_id, created_at, updated_at)
               VALUES ('P1', 'W2', 2, 'O1', 'W1', 'TASK', 'u', 'IN_PROGRESS', 'NORMAL', 'SA', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');",
        );
        settle(&mut a, &mut b);
        write(
            &mut b,
            &format!(
                "{let_go}
                 INSERT INTO work_item_shelf (project_id, work_item_id, state, source, at)
                   SELECT 'P1', id, 'SHELVED', 'USER', '2026-12-10T00:00:00.000Z' FROM work_items"
            ),
        );
        settle(&mut a, &mut b);
        for c in [&a, &b] {
            let left = "SELECT count(*) FROM work_item_shelf WHERE state = 'SHELVED'";
            assert_eq!(count(c, left), 2 - kept, "{name}");
        }
    }
}

/// 第一次连上：任务、进展、搁置一起过来，先后怎么排都还是搁置着的，也不往回发东西。
#[test]
fn shelved_tasks_arrive_shelved_on_a_new_computer() {
    let mut a = first("shelf-first-a");
    work(&mut a, "PA");
    shelve(&mut a, "AUTO");
    let mut b = machine("shelf-first-b", 1);
    deliver(&mut b, &sent(&a), &ctx());
    assert_eq!(count(&b, SHELVED), 1);
    assert_eq!(count(&b, "SELECT count(*) FROM sync_dirty"), 0);
}

/// 升级补发的是以前搁置的，不是刚搁置的：恢复了升级前的备份会再补一次，也盖不掉那之后的「拿回来」，两台都一样
/// （4.0 整栈评审第 2 轮 R2-1）。
#[test]
fn shelving_sent_by_the_upgrade_does_not_undo_what_was_decided_since() {
    let (mut a, mut b) = pair("shelf-backfill");
    // 3.10.2 里搁置的：没有同步触发器，迁移 0013 只留下标脏。
    let old = Connection::open(a.path().unwrap()).unwrap();
    old.execute_batch(
        "INSERT INTO work_item_shelf VALUES ('P1', 'W1', 'SHELVED', 'USER', '2026-11-01T00:00:00.000Z', NULL);",
    )
    .unwrap();
    drop(old);
    // 这期间另一台知道的更晚的决定。
    write(
        &mut b,
        "INSERT INTO work_item_shelf VALUES ('P1', 'W1', 'KEPT', 'USER', '2026-12-01T00:00:00.000Z', NULL)",
    );
    let tx = a.transaction().unwrap();
    assert!(atm_store::sync::lifecycle::adopt(&tx).unwrap());
    atm_store::sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    let rev = apply_support::heads(&a)["shf|\"W1\""].0.clone();
    assert_eq!(
        u64::from_str_radix(&rev[..16], 16).unwrap() >> 16,
        1_793_491_200_000,
        "{rev}"
    );
    settle(&mut a, &mut b);
    for c in [&a, &b] {
        let kept =
            "SELECT count(*) FROM work_item_shelf WHERE state = 'KEPT' AND at LIKE '2026-12-01%'";
        assert_eq!(count(c, kept), 1);
    }
}

/// 两台随意地干活、搁置、拿回来、交接、程序自动搁置，时断时连；W2 是 W1 的子任务，动了它上面也跟着回来。都连上之后
/// 两边一样，而且是后来的那次；自动搁置只算在那台当时知道的最后一件事之后。
#[test]
fn whatever_the_order_both_computers_end_on_the_latest_of_shelving_and_working() {
    const TASKS: [&str; 2] = ["W1", "W2"];
    let runs = std::env::var("ATM_SHELF_RUNS").map_or(20, |n| n.parse().unwrap());
    let mut dice = 0x2026_1231u64;
    let mut roll = |n: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % n
    };
    for run in 0..runs {
        let mut a = first("shelf-any-a");
        write(
            &mut a,
            "INSERT INTO work_items (project_id, id, local_no, objective_id, parent_id, type, title, status, priority, created_at, updated_at)
               VALUES ('P1', 'W2', 2, 'O1', 'W1', 'TASK', 't', 'IN_PROGRESS', 'NORMAL', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');",
        );
        let mut b = machine("shelf-any-b", 1);
        sync(&a, &mut b);
        let mut pcs = [a, b];
        // 每台知道的、关于每个任务的事：(先后, 搁置到哪天；没搁置是空串)。
        let start = || vec![(0.0, String::new())];
        let mut known: [[Vec<(f64, String)>; 2]; 2] = [[start(), start()], [start(), start()]];
        let mut story = Vec::new();
        for step in 1..=14 {
            let me = usize::from(roll(2) == 1);
            let which = usize::from(roll(2) == 1);
            let when = f64::from(step);
            let day = format!("2027-01-{step:02}");
            let now = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";
            std::thread::sleep(std::time::Duration::from_millis(2));
            let c = &mut pcs[me];
            // 从 `which` 往下整条线写成同一个样子。
            let line = |state: &str, source: &str, until: &str| -> String {
                TASKS[which..]
                    .iter()
                    .map(|t| format!("INSERT OR REPLACE INTO work_item_shelf VALUES ('P1', '{t}', '{state}', '{source}', {now}, {until});"))
                    .collect()
            };
            let what = match roll(8) {
                0 | 1 => {
                    progress(c, &format!("P{step}"), TASKS[which], Some(WORKED));
                    for k in &mut known[me][..=which] {
                        k.push((when, String::new()));
                    }
                    "works"
                }
                2 => {
                    write(c, &line("SHELVED", "USER", &format!("'{day}'")));
                    for k in &mut known[me][which..] {
                        k.push((when, day.clone()));
                    }
                    "shelves"
                }
                3 => {
                    write(c, &line("KEPT", "USER", "NULL"));
                    for k in &mut known[me][which..] {
                        k.push((when, String::new()));
                    }
                    "brings back"
                }
                4 => {
                    let tx = c.transaction().unwrap();
                    for t in &TASKS[which..] {
                        tx.execute("DELETE FROM work_item_shelf WHERE work_item_id = ?1", [t])
                            .unwrap();
                        atm_store::sync::touch(&tx, "P1", "shf", &serde_json::json!(t)).unwrap();
                    }
                    atm_store::sync::flush(&tx).unwrap();
                    tx.commit().unwrap();
                    for k in &mut known[me][which..] {
                        k.push((when, String::new()));
                    }
                    "hands over"
                }
                5 if count(c, "SELECT count(*) FROM work_item_shelf") == 0 => {
                    write(c, &line("SHELVED", "AUTO", "'2027-12-31'"));
                    for k in &mut known[me][which..] {
                        let latest = k.iter().map(|e| e.0).fold(0.0, f64::max);
                        k.push((latest + 0.001, "2027-12-31".into()));
                    }
                    "auto-shelves"
                }
                _ => {
                    let [a, b] = &mut pcs;
                    let (from, to) = if me == 0 { (a, b) } else { (b, a) };
                    sync(from, to);
                    for (i, told) in known[me].clone().into_iter().enumerate() {
                        known[1 - me][i].extend(told);
                    }
                    "sends"
                }
            };
            story.push(format!("{step}: {me} {what} {}", TASKS[which]));
        }
        let [a, b] = &mut pcs;
        settle(a, b);
        for (i, task) in TASKS.iter().enumerate() {
            let end = [&known[0][i][..], &known[1][i][..]]
                .concat()
                .into_iter()
                .max_by(|x, y| x.0.total_cmp(&y.0))
                .unwrap()
                .1;
            for (name, c) in [("0", &*a), ("1", &*b)] {
                let got: String = c
                    .query_row(
                        "SELECT coalesce(max(until), '') FROM work_item_shelf WHERE state = 'SHELVED' AND work_item_id = ?1",
                        [task],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(got, end, "run {run}, computer {name}, {task}: {story:#?}");
            }
            let key = format!("shf|\"{task}\"");
            assert_eq!(
                apply_support::heads(a).get(&key),
                apply_support::heads(b).get(&key)
            );
        }
        for c in [&*a, &*b] {
            assert_eq!(count(c, "SELECT count(*) FROM sync_dirty"), 0);
        }
    }
}
