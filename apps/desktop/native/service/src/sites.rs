//! 同步空间里的几台电脑：本机是哪一台、别的叫什么（ADR-021）。
//!
//! 名字来自云端名册，由连接器读到后写进本机设置；任务归属（`work_items.assigned_site`）只记机器号，
//! 展示与 `assign_to` 都经这里换成名字。没开同步、已经退出时本机没有机器号，归属一律当作不存在。

use std::collections::BTreeMap;
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};

use crate::write::Service;

/// 名册里的名字在本机的存放处：`{"<机器号>": "<名字>"}`。
const SITES_KEY: &str = "internal.desk-sites";

/// 本机的机器号；没开同步或已经退出是 `None`。
pub fn me(c: &Connection) -> rusqlite::Result<Option<u16>> {
    c.query_row(
        "SELECT site FROM sync_space WHERE singleton = 1 AND state = 'ACTIVE'",
        [],
        |r| r.get(0),
    )
    .optional()
}

/// 机器号 → 名字（含本机）。
pub fn names(c: &Connection) -> rusqlite::Result<BTreeMap<u16, String>> {
    let raw: Option<String> = c
        .query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            [SITES_KEY],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

/// 连接器读到名册后调用；没变就不写。返回有没有变。
pub fn store_names(c: &Connection, sites: &BTreeMap<u16, String>) -> rusqlite::Result<bool> {
    if names(c)? == *sites {
        return Ok(false);
    }
    c.execute(
        "INSERT INTO settings(key, value_json, updated_at) VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ','now'))
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, version = version + 1,
                                        updated_at = excluded.updated_at",
        params![SITES_KEY, serde_json::to_string(sites).unwrap_or_default()],
    )?;
    Ok(true)
}

/// 有写入要马上让另一台电脑看到（交出任务、收工）：连接器登记，写入方提交之后调 [`Service::sync_soon`]。
pub type SyncSoon = Arc<dyn Fn() + Send + Sync>;

impl Service {
    pub fn on_sync_soon(&self, wake: Option<SyncSoon>) {
        *self.sync_soon.lock().unwrap_or_else(|e| e.into_inner()) = wake;
    }

    /// 只叫醒，不等同步做完；没开同步时什么都不做。
    pub fn sync_soon(&self) {
        let wake = self
            .sync_soon
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(wake) = wake {
            wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_an_unchanged_roster_writes_nothing() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL,
               version INTEGER NOT NULL DEFAULT 0, updated_at TEXT NOT NULL);
             CREATE TABLE sync_space (singleton INTEGER PRIMARY KEY, site INTEGER, state TEXT);",
        )
        .unwrap();
        assert!(names(&c).unwrap().is_empty());
        assert_eq!(me(&c).unwrap(), None);
        let two = BTreeMap::from([(0, "台式机".to_owned()), (1, "mac-mini".to_owned())]);
        assert!(store_names(&c, &two).unwrap());
        assert!(!store_names(&c, &two).unwrap());
        assert_eq!(names(&c).unwrap(), two);
        c.execute("INSERT INTO sync_space VALUES (1, 1, 'ACTIVE')", [])
            .unwrap();
        assert_eq!(me(&c).unwrap(), Some(1));
        c.execute("UPDATE sync_space SET state = 'PAUSED'", [])
            .unwrap();
        assert_eq!(me(&c).unwrap(), None);
    }
}
