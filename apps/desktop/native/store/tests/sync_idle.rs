//! 从未开启同步的库：写入路径不碰同步记账（WI-03 评审 R2-P2-04）。单独一个测试二进制、只有一个用例，
//! 进程级的计数不受别的用例干扰。

mod sync_support;

use atm_store::sync;
use atm_store::sync_hooks;
use sync_support::*;

#[test]
fn an_unsynced_store_never_engages_sync_bookkeeping() {
    let db = dir("idle").join("atm.sqlite");
    let mut c = atm_store::open(&db).unwrap();
    seed(&c, "P1", "AAA", 1);
    knowledge(&c);
    for i in 0..3 {
        let tx = c.transaction().unwrap();
        tx.execute(
            "UPDATE work_items SET title = ?1 WHERE id = 'W1'",
            [format!("t{i}")],
        )
        .unwrap();
        assert!(!sync_hooks::of(&tx).unwrap().is_engaged());
        assert!(!sync_hooks::any_engaged());
        sync::settle(&tx).unwrap();
        sync::flush(&tx).unwrap();
        assert!(!sync_hooks::of(&tx).unwrap().is_engaged());
        assert!(!sync_hooks::of(&tx).unwrap().has_tx_state());
        tx.commit().unwrap();
    }
    drop(c);
    let store = atm_store::Store::open(&db, atm_store::Config::default()).unwrap();
    store
        .write(|tx| {
            tx.execute("UPDATE work_items SET title = 'run' WHERE id = 'W2'", [])?;
            assert!(!sync_hooks::any_engaged());
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
    assert!(!sync_hooks::any_engaged());
    assert_eq!(
        count(&store_conn(&db), "SELECT count(*) FROM sync_dirty"),
        0
    );
}

fn store_conn(db: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(db).unwrap()
}
