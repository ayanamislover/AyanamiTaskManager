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
        // 答应对方「写好了」之后它就可能关机：每次提交都落盘。
        c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")?;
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
        self.0
            .prepare_cached(&format!(
                "INSERT INTO docs (key, revision, data, size, at)
                 VALUES (?1, (SELECT coalesce(max(revision), 0) + 1 FROM docs), ?2, ?3, {NOW})
                 ON CONFLICT (key) DO UPDATE SET revision = excluded.revision, data = excluded.data,
                     size = excluded.size, at = excluded.at
                 RETURNING {COLUMNS}"
            ))?
            .query_row(params![key, data, data.len() as i64], doc)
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
