//! 托盘与系统通知要读的东西（W5f；06 §2 桌面观察器，03 §2.4 `notify.observe`）。
//!
//! 2.0 的 `desktop-observer.ts` 按项目订阅事件流，再单独订一条全局流看 `backup.failed`。3.0 只有一个库，
//! 项目事件在同一个写事务里镜像进 `global_feed`（R6），所以观察器只追这一条流：按 `global_seq` 往后读，
//! 每条带上它所属项目的代码与生命周期。托盘计数与通知方式在同一个读事务里给出，三者是同一个快照。
//!
//! 只读。决定发不发、怎么去重的策略在 `atm-jobs` 的观察器里（System 主体只在那里构造）。

use crate::project::{db, dom_read_error};
use crate::read::present::present;
use crate::settings::NOTIFICATION_MODE;
use crate::write::Service;
use atm_domain::capability::{self, Capability};
use atm_domain::error::DomainError;
use atm_domain::principal::Principal;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Map, Value};

/// 一次最多读的事件条数（与 delta 同一上限）。
pub const OBSERVE_MAX: usize = 100;

const MODES: [&str; 3] = ["ALL", "CRITICAL", "OFF"];

/// 全局流里的一条事件，呈现方式与 delta / 全局活动相同。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedEvent {
    pub seq: i64,
    pub kind: String,
    pub key: Option<String>,
    pub summary: String,
    /// 说的是哪个任务（`KEY「标题」`）。`agent.recovered_stale` 是那个会话名下做到一半的任务，没有就是 `None`；
    /// `work.assigned` 只在另一台电脑交到这台来时有。
    pub task: Option<String>,
    /// 受阻的原因、等待的内容；其余事件没有。
    pub reason: Option<String>,
    /// 等待类事件等的是用户。
    pub asks_user: bool,
    /// 项目事件的项目；全局事件（备份等）是 `None`。
    pub project: Option<FeedProject>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedProject {
    pub code: String,
    /// 生命周期是 ACTIVE。2.0 只订阅 ACTIVE 项目的事件流，归档、回收站里的项目不发通知。
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    /// 未进回收站的项目里 BLOCKED 的任务数（与总览的 `blocked_count` 之和同一口径）。
    pub blocked: u64,
    /// 同上，WAITING_USER（总览的 `waiting_user_count`）。
    pub waiting: u64,
    /// `notification.mode`；没有或不合法时是 ALL。旧键 `notification.enabled` 已在转换时并入（N-04）。
    pub mode: &'static str,
    /// `since` 之后的事件，升序。
    pub events: Vec<FeedEvent>,
    /// 下一次的 `since`：读到的最后一条；没读到就是这次的 `since`。
    pub next_seq: i64,
    pub has_more: bool,
}

fn labelled(key: &str, title: &str) -> String {
    if title.is_empty() {
        key.to_owned()
    } else {
        format!("{key}「{title}」")
    }
}

/// 会话名下做到一半的任务里最近动过的一个。算哪些与结束会话时的检查相同（`session::unfinished_guard`）：
/// 受阻、等待的是交代过才走的，不算。
fn left_unfinished(
    tx: &Transaction<'_>,
    project: &str,
    session: &str,
) -> Result<Option<String>, DomainError> {
    let found: Option<(i64, String)> = tx
        .query_row(
            "SELECT local_no, title FROM work_items
             WHERE project_id = ?1 AND claimed_by_session_id = ?2 AND status IN ('IN_PROGRESS', 'VERIFYING')
             ORDER BY updated_at DESC LIMIT 1",
            [project, session],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db)?;
    let Some((local_no, title)) = found else {
        return Ok(None);
    };
    let keys = crate::keyring::load(tx, project)?;
    Ok(Some(labelled(&keys.task(local_no), &title)))
}

impl Service {
    /// 托盘计数、通知方式，以及 `since` 之后最多 `limit`（1～[`OBSERVE_MAX`]）条全局流事件。
    /// `since` 为 `None` 时从当前末尾开始：不读事件，`next_seq` 是现在的最大 `global_seq`
    /// （与 2.0 一样，观察器启动前发生的事不补发通知）。
    pub fn observe(
        &self,
        principal: &Principal,
        since: Option<i64>,
        limit: usize,
    ) -> Result<Observed, DomainError> {
        capability::require(principal, Capability::EventsRead)?;
        capability::require(principal, Capability::SettingsRead)?;
        let limit = limit.clamp(1, OBSERVE_MAX);
        self.store()
            .read(move |tx| -> Result<Observed, DomainError> {
                let (blocked, waiting): (i64, i64) = tx
                    .query_row(
                        "SELECT COALESCE(SUM(CASE WHEN w.status = 'BLOCKED' THEN 1 ELSE 0 END), 0),
                                COALESCE(SUM(CASE WHEN w.status = 'WAITING_USER' THEN 1 ELSE 0 END), 0)
                         FROM work_items w JOIN projects p ON p.id = w.project_id
                         WHERE p.lifecycle <> 'TRASHED' AND NOT EXISTS (SELECT 1 FROM work_item_shelf sh
                           WHERE sh.project_id = w.project_id AND sh.work_item_id = w.id AND sh.state = 'SHELVED')",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(db)?;
                let stored: Option<String> = tx
                    .query_row(
                        "SELECT value_json FROM settings WHERE key = ?1",
                        [NOTIFICATION_MODE],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db)?;
                let mode = stored
                    .and_then(|v| serde_json::from_str::<Value>(&v).ok())
                    .and_then(|v| {
                        MODES
                            .into_iter()
                            .find(|m| v.as_str() == Some(*m))
                    })
                    .unwrap_or("ALL");
                let Some(since) = since else {
                    let tail: i64 = tx
                        .query_row(
                            "SELECT COALESCE(MAX(global_seq), 0) FROM global_feed",
                            [],
                            |r| r.get(0),
                        )
                        .map_err(db)?;
                    return Ok(Observed {
                        blocked: blocked.max(0) as u64,
                        waiting: waiting.max(0) as u64,
                        mode,
                        events: Vec::new(),
                        next_seq: tail,
                        has_more: false,
                    });
                };
                let me = crate::sites::me(tx).map_err(db)?;
                let mut read = tx
                    .prepare(
                        "SELECT f.global_seq, f.type, f.aggregate_id, f.actor, f.payload_json, p.code, p.lifecycle, f.project_id
                         FROM global_feed f LEFT JOIN projects p ON p.id = f.project_id
                         WHERE f.global_seq > ?1 ORDER BY f.global_seq LIMIT ?2",
                    )
                    .map_err(db)?
                    .query_map(params![since, (limit + 1) as i64], |r| {
                        let kind: String = r.get(1)?;
                        let aggregate: String = r.get(2)?;
                        let actor: String = r.get(3)?;
                        let payload = match serde_json::from_str::<Value>(&r.get::<_, String>(4)?) {
                            Ok(Value::Object(m)) => m,
                            _ => Map::new(),
                        };
                        let shown = present(&kind, Some(&aggregate), Some(&actor), &payload);
                        let text = |name: &str| payload.get(name).and_then(Value::as_str);
                        let (task, reason) = match kind.as_str() {
                            "work.blocked" | "work.waiting" | "work.completed" => (
                                text("key").map(|key| labelled(key, text("title").unwrap_or_default())),
                                text("blockedReason").or(text("waitingFor")).map(str::to_owned),
                            ),
                            // 从另一台电脑交到这台来的（ADR-021）；在这台上指定的、交给那台的都不提醒。
                            "work.assigned"
                                if payload.contains_key("site")
                                    && me.is_some()
                                    && payload.get("toSite").and_then(Value::as_u64) == me.map(u64::from) =>
                            {
                                (text("key").map(|key| labelled(key, text("title").unwrap_or_default())), None)
                            }
                            // 别的电脑上到日子的：搁置是各机各的，这台不提醒。
                            "work.due" if payload.contains_key("site") => (None, None),
                            // 一起回来的说前几个（ATM-T-1348）。
                            "work.due" => {
                                let items = payload.get("items").and_then(Value::as_array);
                                let mut named: Vec<String> = items
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|i| Some(labelled(i["key"].as_str()?, i["title"].as_str()?)))
                                    .collect();
                                let count = payload.get("count").and_then(Value::as_u64);
                                if count.is_some_and(|n| n as usize > named.len()) {
                                    named.push("…".into());
                                }
                                (Some(named.join(" · ")), None)
                            }
                            _ => (None, None),
                        };
                        let several = kind == "work.due" && text("key").is_none();
                        let asks_user = kind == "work.waiting" && text("waitingOn") == Some("USER");
                        let project = match r.get::<_, Option<String>>(5)? {
                            Some(code) => Some(FeedProject {
                                code,
                                active: r.get::<_, Option<String>>(6)?.as_deref() == Some("ACTIVE"),
                            }),
                            None => None,
                        };
                        let source = (r.get::<_, Option<String>>(7)?, aggregate);
                        let event = FeedEvent {
                            seq: r.get(0)?,
                            kind,
                            // 几个一起回来的不指向某一个任务：没有编号可点开（ATM-T-1348）。
                            key: shown.key.filter(|_| !several),
                            summary: shown.detail,
                            task,
                            reason,
                            asks_user,
                            project,
                        };
                        Ok((event, source))
                    })
                    .map_err(db)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(db)?;
                let has_more = read.len() > limit;
                read.truncate(limit);
                let mut events = Vec::with_capacity(read.len());
                for (mut event, (project, aggregate)) in read {
                    if event.kind == "agent.recovered_stale"
                        && let Some(project) = project
                    {
                        event.task = left_unfinished(tx, &project, &aggregate)?;
                    }
                    events.push(event);
                }
                Ok(Observed {
                    blocked: blocked.max(0) as u64,
                    waiting: waiting.max(0) as u64,
                    mode,
                    next_seq: events.last().map_or(since, |e| e.seq),
                    events,
                    has_more,
                })
            })
            .map_err(dom_read_error)
    }
}
