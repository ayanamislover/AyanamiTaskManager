//! 搁置随项目同步（迁移 0013）：放到一边、拿回来都传得过去；遇到另一台的动静时按先后来。

mod apply_support;

use apply_support::{count, ctx, deliver, machine, sent, sync, write};
use rusqlite::Connection;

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

/// 记一条进展：任务动了，触发器把它带回来。
fn work(c: &mut Connection, id: &str) {
    write(
        c,
        &format!(
            "INSERT INTO progress_updates (project_id, id, work_item_id, summary, summary_hash, actor, created_at)
             VALUES ('P1', '{id}', 'W1', 's', 'h', 'claude', '2026-12-10T00:00:00.000Z')"
        ),
    );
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

/// 连上之前就搁置着的：发布时任务算刚发的、搁置算当初的时间，同一笔里过来，不能当成「搁置之后又动了」。
#[test]
fn tasks_shelved_before_connecting_stay_shelved() {
    let mut a = machine("shelf-early-a", 0);
    write(
        &mut a,
        "DELETE FROM sync_scope;
         INSERT INTO objectives (project_id, id, local_no, title, status, created_at, updated_at)
           VALUES ('P1', 'O1', 1, 'o', 'ACTIVE', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');
         INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, status, priority, created_at, updated_at)
           VALUES ('P1', 'W1', 1, 'O1', 'TASK', 't', 'IN_PROGRESS', 'NORMAL', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z');",
    );
    work(&mut a, "PA");
    shelve(&mut a, "USER");
    let tx = a.transaction().unwrap();
    tx.execute("INSERT INTO sync_scope VALUES ('P1', 'base')", [])
        .unwrap();
    atm_store::sync::lifecycle::publish_existing(&tx, "P1").unwrap();
    atm_store::sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    let mut b = machine("shelf-early-b", 1);
    settle(&mut a, &mut b);
    assert_eq!(shelved(&a, &b), (1, 1));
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
