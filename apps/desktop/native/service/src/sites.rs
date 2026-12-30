//! 同步空间里的几台电脑：本机是哪一台、别的叫什么（ADR-021）。
//!
//! 名字来自云端名册，由连接器读到后写进本机设置；任务归属（`work_items.assigned_site`）只记机器号，
//! 展示与 `assign_to` 都经这里换成名字。没开同步、已经退出时本机没有机器号，归属一律当作不存在。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use atm_domain::error::{DomainError, ErrorCode, Problem, ProblemKind};
use atm_domain::text::js_trim;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::write::Service;

/// 名册里的名字在本机的存放处：`{"<机器号>": "<名字>"}`。
const SITES_KEY: &str = "internal.desk-sites";
/// 没接上的项目代码：`["<代码>"]`。
const SKIPPED_KEY: &str = "internal.desk-skipped";

/// 本机的机器号；没开同步或已经退出是 `None`。
pub fn me(c: &Connection) -> rusqlite::Result<Option<u16>> {
    c.query_row(
        "SELECT site FROM sync_space WHERE singleton = 1 AND state = 'ACTIVE'",
        [],
        |r| r.get(0),
    )
    .optional()
}

fn stored<T: DeserializeOwned + Default>(c: &Connection, key: &str) -> rusqlite::Result<T> {
    let raw: Option<String> = c
        .query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            [key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

/// 没变就不写。返回有没有变。
fn store<T: DeserializeOwned + Default + PartialEq + Serialize>(
    c: &Connection,
    key: &str,
    value: &T,
) -> rusqlite::Result<bool> {
    if stored::<T>(c, key)? == *value {
        return Ok(false);
    }
    c.execute(
        "INSERT INTO settings(key, value_json, updated_at) VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ','now'))
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, version = version + 1,
                                        updated_at = excluded.updated_at",
        params![key, serde_json::to_string(value).unwrap_or_default()],
    )?;
    Ok(true)
}

/// 机器号 → 名字（含本机）。
pub fn names(c: &Connection) -> rusqlite::Result<BTreeMap<u16, String>> {
    stored(c, SITES_KEY)
}

/// 连接器读到名册后调用；没变就不写。返回有没有变。
pub fn store_names(c: &Connection, sites: &BTreeMap<u16, String>) -> rusqlite::Result<bool> {
    store(c, SITES_KEY, sites)
}

/// 另一台有、这台没接上的项目代码：这台已经有一个同代码的别的项目。
pub fn skipped(c: &Connection) -> rusqlite::Result<BTreeSet<String>> {
    stored(c, SKIPPED_KEY)
}

/// 每轮补齐之后调用。
pub fn store_skipped(c: &Connection, codes: &BTreeSet<String>) -> rusqlite::Result<bool> {
    store(c, SKIPPED_KEY, codes)
}

/// 任务 `w` 归别的电脑。没开同步或已经退出时恒为假。
pub(crate) const ELSEWHERE_SQL: &str =
    "EXISTS (SELECT 1 FROM sync_space sp WHERE sp.state = 'ACTIVE' AND w.assigned_site <> sp.site)";
/// 任务 `w` 归这台电脑。
pub(crate) const HERE_SQL: &str =
    "EXISTS (SELECT 1 FROM sync_space sp WHERE sp.state = 'ACTIVE' AND w.assigned_site = sp.site)";

/// 事件 `e` 是这台写的。库退回去过、从中继补回来的也算，它们带着这台的机器号。
pub(crate) const OURS_SQL: &str =
    "COALESCE(json_extract(e.payload_json, '$.site'), (SELECT site FROM sync_space))
                                     = (SELECT site FROM sync_space)";

/// `WITH RECURSIVE` 里的一项：这台上的每次开工，在它上面的各层父任务名下也各算一次。`id` 是算在谁名下，`seq` 是第几号
/// 事件，`who` 是真正开工的那个。`?1` 是项目；只看 `since` 那一项里最早的 `seq` 之后的，免得把全部事件再走一遍。
pub(crate) fn begun_sql(since: &str) -> String {
    format!(
        "begun(id, seq, who) AS (
           SELECT e.aggregate_id, e.seq, e.aggregate_id FROM events e
            WHERE e.project_id = ?1 AND e.seq > (SELECT MIN(seq) FROM {since}) AND e.type = 'work.started' AND {OURS_SQL}
           UNION
           SELECT c.parent_id, begun.seq, begun.who FROM begun JOIN work_items c ON c.project_id = ?1 AND c.id = begun.id
            WHERE c.parent_id IS NOT NULL
         )"
    )
}

/// 同步开着时的几台电脑。
pub(crate) struct Sites {
    pub me: u16,
    names: BTreeMap<u16, String>,
}

impl Sites {
    /// 没开同步或已经退出是 `None`。
    pub fn load(c: &Connection) -> rusqlite::Result<Option<Sites>> {
        Ok(match me(c)? {
            Some(me) => Some(Sites {
                me,
                names: names(c)?,
            }),
            None => None,
        })
    }

    /// 名册还没读到时退回机器号。
    pub fn name(&self, site: u16) -> String {
        self.names
            .get(&site)
            .cloned()
            .unwrap_or_else(|| format!("S{site}"))
    }

    /// 界面用的一台：`{site, name, here}`。
    pub fn view(&self, site: u16) -> Value {
        json!({ "site": site, "name": self.name(site), "here": site == self.me })
    }

    /// 名册里的全部电脑（含本机）。
    pub fn views(&self) -> Vec<Value> {
        self.names.keys().map(|s| self.view(*s)).collect()
    }

    /// `assign_to`：电脑名（不分大小写）、`S1`、`here`；空串是不指定。
    pub fn resolve(&self, to: &str) -> Result<Option<u16>, DomainError> {
        let to = js_trim(to);
        if to.is_empty() {
            return Ok(None);
        }
        if to.eq_ignore_ascii_case("here") {
            return Ok(Some(self.me));
        }
        let lower = to.to_lowercase();
        let named: Vec<u16> = self
            .names
            .iter()
            .filter(|(_, n)| n.to_lowercase() == lower)
            .map(|(s, _)| *s)
            .collect();
        if let [one] = named.as_slice() {
            return Ok(Some(*one));
        }
        let numbered = lower
            .strip_prefix('s')
            .and_then(|n| n.parse::<u16>().ok())
            .filter(|s| *s == self.me || self.names.contains_key(s));
        if named.is_empty() && numbered.is_some() {
            return Ok(numbered);
        }
        let known: Vec<String> = self
            .names
            .iter()
            .map(|(s, n)| format!("{n}（S{s}）"))
            .chain(["here（这台）".to_owned()])
            .collect();
        let message = if named.len() > 1 {
            format!(
                "有不止一台电脑叫 {to}：assign_to 写机器号，有 {}",
                known.join("、")
            )
        } else {
            format!(
                "没有叫 {to} 的电脑：assign_to 可以写 {}，或空串（不指定）",
                known.join("、")
            )
        };
        let allowed: Vec<String> = self
            .names
            .iter()
            .map(|(s, n)| match named.is_empty() {
                true => n.clone(),
                false => format!("S{s}"),
            })
            .chain(["here".to_owned()])
            .collect();
        let mut e = DomainError::invalid_argument(vec![
            Problem::new("assign_to", ProblemKind::Enum)
                .got(to)
                .allowed(allowed),
        ]);
        e.message = message;
        Err(e)
    }
}

/// 没开同步就没有别的电脑可以交。
pub(crate) fn sync_off() -> DomainError {
    DomainError::new(
        ErrorCode::INVALID_ARGUMENT,
        "多台电脑同步没有开启，没有别的电脑可以交：请用户在 ATM 窗口的「设置 → 多台电脑」里开启",
    )
    .detail("field", "assign_to")
    .reason("SYNC_OFF")
    .detail("reason", "SYNC_OFF")
}

/// 项目只留在这台：两台连上时它已经在这里，或与那台的项目撞了代码。交给别的电脑，那台也看不到。
pub(crate) fn local_only(c: &Connection, project: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM sync_projects WHERE project_id = ?1 AND state = 'DETACHED')",
        [project],
        |r| r.get(0),
    )
}

/// 这个任务归哪台：`(机器号, 是不是本机)`；没指定、没开同步是 `None`。
pub(crate) fn assigned(
    c: &Connection,
    project: &str,
    task: &str,
) -> rusqlite::Result<Option<(u16, bool)>> {
    c.prepare_cached(
        "SELECT w.assigned_site, w.assigned_site = sp.site FROM work_items w JOIN sync_space sp ON sp.state = 'ACTIVE'
         WHERE w.project_id = ?1 AND w.id = ?2 AND w.assigned_site IS NOT NULL",
    )?
    .query_row([project, task], |r| Ok((r.get(0)?, r.get(1)?)))
    .optional()
}

/// 任务归别的电脑时，那台的名字。
pub(crate) fn elsewhere(
    c: &Connection,
    project: &str,
    task: &str,
) -> rusqlite::Result<Option<String>> {
    let Some((site, false)) = assigned(c, project, task)? else {
        return Ok(None);
    };
    Ok(Sites::load(c)?.map(|s| s.name(site)))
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
