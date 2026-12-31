//! 读一个可能有别人在用的库：启动判定、安装探测、离线诊断。
//!
//! 普通的只读连接加一个读事务：看到的是 SQLite 正常打开时会看到的已提交状态，别人这时在写也一样，谁也不等谁。库与
//! `-wal` 的内容不变，坏库也原样留着；WAL 库旁边可能多出 `-shm` 与空的 `-wal`，和每次正常打开一样，下次启动照用。
//!
//! 只有一种情形会动库：上次写到一半被杀，留下还没回滚的日志。只读连接读不了它，就照 SQLite 平常的做法打开一次，让它
//! 回滚，和下次启动会做的一样。
//!
//! 主文件坏成空的除外：SQLite 见到空库会把旁边的 `-wal` 删掉，只读连接也一样。那里面可能有还没进备份的内容，所以不打开它。

use std::path::Path;
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::ffi::{self, SQLITE_NOTADB, SQLITE_READONLY_ROLLBACK};
use rusqlite::{Connection, ErrorCode, OpenFlags, Transaction};

/// 按只读连接打开。
pub(crate) fn open(db: &Path) -> rusqlite::Result<Connection> {
    connect(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

fn connect(db: &Path, mode: OpenFlags) -> rusqlite::Result<Connection> {
    // macOS 上 SQLite 把 1 字节的文件也当成空的。
    if std::fs::metadata(db).is_ok_and(|m| m.len() <= 1) {
        return Err(rusqlite::Error::SqliteFailure(
            ffi::Error::new(SQLITE_NOTADB),
            Some("the database file is empty".into()),
        ));
    }
    let c = Connection::open_with_flags(
        crate::pin::for_sqlite(db),
        mode | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI,
    )?;
    c.busy_timeout(Duration::from_secs(5))?;
    crate::harden(&c)?;
    Ok(c)
}

/// 开一个读事务。读事务从第一次读开始，打不开的库也在这时报出来。
fn snapshot(c: &Connection) -> rusqlite::Result<Transaction<'_>> {
    let tx = c.unchecked_transaction()?;
    tx.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
    Ok(tx)
}

/// 在同一个读事务里跑 `f`。外层的错误是库打不开；`f` 自己的结果原样返回。
pub fn read<T>(db: &Path, f: impl FnOnce(&Connection) -> T) -> rusqlite::Result<T> {
    let conn = open(db)?;
    let tx = match snapshot(&conn) {
        Err(e) if e.sqlite_error().map(|e| e.extended_code) == Some(SQLITE_READONLY_ROLLBACK) => {
            let once = connect(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            // 只要它回滚：关闭时不把 `-wal` 并回主文件。
            once.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
            snapshot(&once)?;
            drop(once);
            snapshot(&conn)?
        }
        other => other?,
    };
    Ok(f(&tx))
}

/// 别的程序独占着它，等了 5 秒还读不到：库没有坏，稍后再试。
pub fn is_busy(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
}
