//! 同 `detached.rs`，macOS 的：字节锁按进程算，所以源库的写者是另一个进程（这个测试程序自己，只跑 [`writer`]）。

#![cfg(not(windows))]

use atm_store::detached::{self, Error};
use rusqlite::Connection;
use std::cell::RefCell;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

const DB: &str = "DETACHED_POSIX_DB";

fn dir(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"));
    let d = target.join("store-tests").join("detached-posix").join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("src")).unwrap();
    d
}

/// 建好一个 WAL 库，里面是 0，没有帧，也没有连接开着。
fn source(d: &Path) -> PathBuf {
    let db = d.join("src").join("source.sqlite");
    let c = Connection::open(&db).unwrap();
    c.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE t(x); INSERT INTO t VALUES (0);")
        .unwrap();
    drop(c);
    db
}

fn value(c: &Connection) -> rusqlite::Result<i64> {
    c.query_row("SELECT x FROM t", [], |r| r.get(0))
}

/// 另一个进程里的写者：开着一个连接，标准输入来一行 SQL 就执行，做完回一行 `done`。
#[test]
#[ignore = "other cases start this as their second process"]
fn writer() {
    let c = Connection::open(std::env::var_os(DB).unwrap()).unwrap();
    c.busy_timeout(Duration::from_secs(20)).unwrap();
    c.execute_batch("PRAGMA wal_autocheckpoint = 0").unwrap();
    value(&c).unwrap();
    println!("\ndone");
    for line in std::io::stdin().lock().lines() {
        c.execute_batch(&line.unwrap()).unwrap();
        println!("\ndone");
    }
}

struct Writer {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Writer {
    fn start(db: &Path) -> Writer {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "writer", "--ignored", "--nocapture"])
            .env(DB, db)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut w = Writer {
            stdin: child.stdin.take().unwrap(),
            stdout: BufReader::new(child.stdout.take().unwrap()),
            child,
        };
        w.done();
        w
    }

    fn send(&mut self, sql: &str) {
        writeln!(self.stdin, "{sql}").unwrap();
    }

    fn done(&mut self) {
        let mut line = String::new();
        while line.trim() != "done" {
            line.clear();
            assert_ne!(
                self.stdout.read_line(&mut line).unwrap(),
                0,
                "the writer is gone"
            );
        }
    }

    fn end(mut self) -> u32 {
        let pid = self.child.id();
        self.child.kill().unwrap();
        self.child.wait().unwrap();
        pid
    }
}

/// 写者握着写锁时冻结不了，报 Busy；提交之后读到的就是那次提交，源目录里一个文件也没多、没少。
#[test]
fn a_write_in_another_process_is_waited_for_and_then_read() {
    let d = dir("busy");
    let db = source(&d);
    let mut w = Writer::start(&db);
    w.send("BEGIN IMMEDIATE; UPDATE t SET x = 7;");
    w.done();
    let read =
        || detached::read_patiently(&db, &d.join("scratch"), Duration::from_millis(300), value);
    assert!(matches!(read(), Err(Error::Busy(_))), "{:?}", read());
    w.send("COMMIT;");
    w.done();
    assert!(detached::wal_has_frames(&db));
    let names = || {
        let mut all: Vec<_> = fs::read_dir(d.join("src"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        all.sort();
        all
    };
    let before = names();
    assert_eq!(read().unwrap(), 7);
    assert_eq!(names(), before);
    assert!(!d.join("scratch").exists(), "the copy is removed");
    w.end();
}

/// 反过来：读着的时候，别的进程的写要等读完。
#[test]
fn a_write_in_another_process_waits_until_the_read_is_done() {
    let d = dir("frozen");
    let db = source(&d);
    let w = RefCell::new(Writer::start(&db));
    assert!(!detached::wal_has_frames(&db));
    let got = detached::read(&db, &d.join("scratch"), |c| {
        w.borrow_mut().send("UPDATE t SET x = 1;");
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            !detached::wal_has_frames(&db),
            "written while it was being read"
        );
        value(c)
    });
    assert_eq!(got.unwrap(), 0);
    w.borrow_mut().done();
    assert_eq!(detached::read(&db, &d.join("scratch"), value).unwrap(), 1);
    w.into_inner().end();
}

/// 已经不在的进程留下的副本，下一次读时清掉；还活着的（这里是本进程）与名字对不上的不碰。
#[test]
fn copies_left_by_a_dead_process_are_swept() {
    let d = dir("swept");
    let db = source(&d);
    let gone = Writer::start(&db).end();
    let scratch = d.join("scratch");
    let left = |name: String| {
        let at = scratch.join(name);
        fs::create_dir_all(&at).unwrap();
        fs::write(at.join("db.sqlite"), b"x").unwrap();
        at
    };
    let dead = left(format!("read-{gone}-1"));
    let live = left(format!("read-{}-999999", std::process::id()));
    let other = left("read-me".into());
    detached::read(&db, &scratch, value).unwrap();
    assert!(!dead.exists());
    assert!(live.join("db.sqlite").is_file() && other.join("db.sqlite").is_file());
}
