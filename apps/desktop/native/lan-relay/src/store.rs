//! 中继自己的库（`<数据目录>/sync/lan-relay.sqlite`）：与任务库分开，整库恢复不会把它一起退回去。
//!
//! 修订号就是写入的先后：全库一个只增的计数，删除也占一个。这样「这之后变了哪些」按它查一次索引就有，同一个键删掉
//! 再建也不会拿到用过的号。删掉的键留一行空壳，好告诉连接器它没了。

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS docs (
  key TEXT PRIMARY KEY,
  revision INTEGER NOT NULL UNIQUE,
  data TEXT,                          -- NULL = 删掉了
  size INTEGER NOT NULL,
  at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS meta (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
";

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";
const COLUMNS: &str = "key, revision, data, size, at";

pub(crate) struct Doc {
    pub key: String,
    pub revision: i64,
    pub data: String,
    pub size: i64,
    pub at: String,
}

pub(crate) struct Change {
    pub key: String,
    pub revision: i64,
    pub deleted: bool,
}

pub(crate) struct Store(Connection);

fn doc(r: &Row<'_>) -> rusqlite::Result<Doc> {
    Ok(Doc {
        key: r.get(0)?,
        revision: r.get(1)?,
        data: r.get(2)?,
        size: r.get(3)?,
        at: r.get(4)?,
    })
}

impl Store {
    pub fn open(path: &Path, space: &str) -> rusqlite::Result<Store> {
        let c = Connection::open(path)?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        // 答应对方「写好了」之后它就可能关机：每次提交都落盘。macOS 的 fsync 只交给磁盘、不等它写完，要另开后两项；
        // 别的系统上它们不起作用。
        c.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;
             PRAGMA fullfsync = ON; PRAGMA checkpoint_fullfsync = ON;",
        )?;
        c.execute_batch(SCHEMA)?;
        let s = Store(c);
        match s.meta("space")? {
            Some(old) if old == space => {}
            old => {
                if old.is_some() {
                    s.0.execute_batch("DELETE FROM docs; DELETE FROM meta;")?;
                }
                s.set_meta("space", space)?;
            }
        }
        Ok(s)
    }

    fn meta(&self, name: &str) -> rusqlite::Result<Option<String>> {
        self.0
            .query_row("SELECT value FROM meta WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .optional()
    }

    fn set_meta(&self, name: &str, value: &str) -> rusqlite::Result<()> {
        self.0.execute(
            "INSERT INTO meta (name, value) VALUES (?1, ?2)
             ON CONFLICT (name) DO UPDATE SET value = excluded.value",
            [name, value],
        )?;
        Ok(())
    }

    pub fn port(&self) -> rusqlite::Result<Option<u16>> {
        Ok(self.meta("port")?.and_then(|p| p.parse().ok()))
    }

    pub fn set_port(&self, port: u16) -> rusqlite::Result<()> {
        self.set_meta("port", &port.to_string())
    }

    pub fn usage(&self) -> rusqlite::Result<(i64, i64)> {
        self.0.query_row(
            "SELECT count(*), coalesce(sum(size), 0) FROM docs WHERE data IS NOT NULL",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }

    pub fn get(&self, key: &str) -> rusqlite::Result<Option<Doc>> {
        self.0
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM docs WHERE key = ?1 AND data IS NOT NULL"
            ))?
            .query_row([key], doc)
            .optional()
    }

    /// 前缀下、`after` 之后的文档，按键排序，不带内容。键只有 ASCII，最大的字符是 `z`。
    pub fn list(&self, prefix: &str, after: &str, limit: usize) -> rusqlite::Result<Vec<Doc>> {
        self.0
            .prepare_cached(
                "SELECT key, revision, '', size, at FROM docs
                  WHERE key >= ?1 AND key < ?1 || char(127) AND key > ?2 AND data IS NOT NULL
                  ORDER BY key LIMIT ?3",
            )?
            .query_map(params![prefix, after, limit as i64], doc)?
            .collect()
    }

    pub fn since(&self, since: i64, limit: usize) -> rusqlite::Result<Vec<Change>> {
        self.0
            .prepare_cached(
                "SELECT key, revision, data IS NULL FROM docs WHERE revision > ?1 ORDER BY revision LIMIT ?2",
            )?
            .query_map(params![since, limit as i64], |r| {
                Ok(Change {
                    key: r.get(0)?,
                    revision: r.get(1)?,
                    deleted: r.get(2)?,
                })
            })?
            .collect()
    }

    /// 写一个文档（新建、覆盖名册，或重建删掉过的）。核对由调用方在同一把锁里做完。
    pub fn write(&mut self, key: &str, data: String) -> rusqlite::Result<Doc> {
        // 自己开事务、自己提交：`RETURNING` 的那一行在提交之前就给出来了，磁盘写满时提交失败也看不见。
        let tx = self.0.transaction()?;
        let written = tx
            .prepare_cached(&format!(
                "INSERT INTO docs (key, revision, data, size, at)
                 VALUES (?1, (SELECT coalesce(max(revision), 0) + 1 FROM docs), ?2, ?3, {NOW})
                 ON CONFLICT (key) DO UPDATE SET revision = excluded.revision, data = excluded.data,
                     size = excluded.size, at = excluded.at
                 RETURNING {COLUMNS}"
            ))?
            .query_row(params![key, data, data.len() as i64], doc)?;
        tx.commit()?;
        Ok(written)
    }

    pub fn remove(&mut self, key: &str) -> rusqlite::Result<()> {
        self.0.execute(
            &format!(
                "UPDATE docs SET revision = (SELECT max(revision) + 1 FROM docs), data = NULL, size = 0, at = {NOW}
                  WHERE key = ?1"
            ),
            [key],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> Store {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/lan-relay-tests");
        std::fs::create_dir_all(&dir).unwrap();
        Store::open(&dir.join(name), "space").unwrap()
    }

    /// 提交不成就是没写成：不能先说收下了。
    #[test]
    fn a_failed_commit_is_a_failed_write() {
        let mut s = store("commit.sqlite");
        let key = format!("k{}", std::process::id());
        // 提交时才查的外键：语句本身成功，提交失败。
        s.0.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TEMP TABLE parent (id INTEGER PRIMARY KEY);
             CREATE TEMP TABLE child (id INTEGER REFERENCES parent DEFERRABLE INITIALLY DEFERRED);
             CREATE TEMP TRIGGER broken AFTER INSERT ON main.docs BEGIN INSERT INTO child VALUES (1); END;",
        )
        .unwrap();
        assert!(s.write(&key, "1".into()).is_err());
        assert!(s.get(&key).unwrap().is_none());
        s.0.execute_batch("DROP TRIGGER broken").unwrap();
        assert!(s.write(&key, "1".into()).is_ok());
        assert!(s.get(&key).unwrap().is_some());
    }

    /// 「待上传为 0 就可以关机」靠这几项：少一项，主机断电时最后几次写入就可能没了，而对方不会再传。
    #[test]
    fn every_commit_reaches_the_disk() {
        let s = store("durable.sqlite");
        for (pragma, on) in [
            ("synchronous", 2),
            ("fullfsync", 1),
            ("checkpoint_fullfsync", 1),
        ] {
            let value: i64 = s.0.pragma_query_value(None, pragma, |r| r.get(0)).unwrap();
            assert_eq!(value, on, "{pragma}");
        }
    }
}
