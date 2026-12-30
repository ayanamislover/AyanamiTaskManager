//! brief：精选工作集（02 §4.1–4.2，D24、D25、D27；00 02 C-10、C-12、C-16、C-17；10 R2、R4′）。
//!
//! 快照全部是读，无副作用。与 2.x 的差异（都是裁决过的）：
//! - milestone 取活动 objective 下的活动 milestone（C-10）；
//! - 「自己的」任务与 currentTask 按 session 的 lineage 判断（R2：领取属于 lineage）；
//! - 交接除了「唯一同四元组的已关闭来源」，也展示 lineage 里祖先发出、仍待确认的交接（R4′）；
//! - 记录版本哈希不含 relatedRecords（C-12）；游标改为 `b4`，带范围世代并用库内密钥签名；
//! - 连身份都放不下时报 `RESULT_TOO_LARGE`，begin 例外（C-16）。

use super::codec::{b64, js_len, js_text, jsify, sha256};
use super::cursor::{self, BRIEF};
use super::delta;
use super::lists::READY_SQL;
use super::views::{self, TaskView};
use super::{Ctx, db, too_large};
use crate::sites::{ELSEWHERE_SQL, HERE_SQL, Sites, begun_sql};
use crate::work::shelf::{BACK_SQL, SHELVED_SQL};
use crate::write::{Service, Written};
use atm_domain::capability::Capability;
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::Principal;
use rusqlite::{OptionalExtension, params};
use serde_json::{Map, Value, json};

/// 分节名 → 载荷字段（2.x `briefSections`）。顺序也是 include 掩码的位序。
const SECTIONS: [(&str, &[&str]); 15] = [
    ("objective", &["objective", "milestone"]),
    (
        "counts",
        &[
            "active",
            "blocked",
            "waitingUser",
            "waitingAgent",
            "ready",
            "open",
            "shelved",
        ],
    ),
    ("own", &["own"]),
    ("next", &["next", "nextTitles"]),
    ("records", &["records"]),
    ("current", &["currentTask"]),
    ("handoff", &["handoff"]),
    ("progress", &["recentProgress"]),
    ("artifacts", &["artifacts"]),
    ("task", &["task"]),
    ("delta", &["delta"]),
    // 追加在末尾：include 掩码按位序编码进游标，插在中间会让旧游标指错分节。
    ("stale", &["stale"]),
    // ATM-T-1221：相关知识，只在有命中时出现。
    ("knowledge", &["knowledge"]),
    // ATM-T-1338：用户在 ATM 里写的、还没有 Agent 看到的回复，只在有时出现。
    ("replies", &["replies"]),
    // ADR-021：另一台电脑交过来、这台还没开工的，只在有时出现。
    ("assigned", &["assigned"]),
];

/// 装不下时的丢弃顺序（越靠前越先丢）。
const DROP_ORDER: [&str; 15] = [
    "artifacts",
    "records",
    "knowledge",
    "own",
    "stale",
    "counts",
    "objective",
    "next",
    "progress",
    "delta",
    "task",
    "current",
    "handoff",
    "replies",
    "assigned",
];

const ALWAYS: [&str; 3] = ["truncated", "project", "seq"];
const TTL_MS: i64 = 30 * 60 * 1000;
/// 超过这么多天没动过的 READY 任务在 `next` 里排到后面：没人打算做的老任务不该每次开工都占着三个名额。
const NEXT_FRESH_DAYS: i64 = 30;
const COMPACT_TASK: [&str; 15] = [
    "key",
    "title",
    "type",
    "status",
    "priority",
    "progress",
    "version",
    "description",
    "acceptance",
    "checklist",
    "dependencies",
    "blockedReason",
    "waitingFor",
    "discoveredFrom",
    "discovered",
];
const ESSENTIAL_TASK: [&str; 10] = [
    "key",
    "title",
    "type",
    "status",
    "priority",
    "progress",
    "version",
    "blockedReason",
    "waitingFor",
    "dependencies",
];

fn section_keys(name: &str) -> &'static [&'static str] {
    SECTIONS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(&[], |(_, keys)| keys)
}

/// atm_brief 的入参（02 §4.2）。
#[derive(Clone, Debug)]
pub struct BriefRequest {
    pub session: Option<String>,
    pub task_key: Option<String>,
    pub since_seq: Option<i64>,
    pub cursor: Option<String>,
    pub max_chars: usize,
    pub include: Vec<String>,
}

impl Default for BriefRequest {
    fn default() -> Self {
        BriefRequest {
            session: None,
            task_key: None,
            since_seq: None,
            cursor: None,
            max_chars: 1200,
            include: Vec::new(),
        }
    }
}

/// begin 附带的 brief 规模（02 S-060）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeginBrief {
    None,
    Minimal,
    Full,
}

impl BeginBrief {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "none" => Some(BeginBrief::None),
            "minimal" => Some(BeginBrief::Minimal),
            "full" => Some(BeginBrief::Full),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            BeginBrief::None => "none",
            BeginBrief::Minimal => "minimal",
            BeginBrief::Full => "full",
        }
    }
}

fn parse_include(include: &[String]) -> Result<Vec<&'static str>, DomainError> {
    let mut out = Vec::new();
    for name in include {
        let t = name.trim().to_ascii_lowercase();
        let Some((n, _)) = SECTIONS.iter().find(|(n, _)| *n == t) else {
            return Err(DomainError::new(
                ErrorCode::INVALID_ARGUMENT,
                format!(
                    "include 只能是 {}",
                    SECTIONS
                        .iter()
                        .map(|(n, _)| *n)
                        .collect::<Vec<_>>()
                        .join(" / ")
                ),
            )
            .detail("field", "include")
            .detail("got", name.as_str()));
        };
        if !out.contains(n) {
            out.push(*n);
        }
    }
    Ok(out)
}

/// 旧版不带 include 时的 mask：3.1 及以前 12 个分节全选（knowledge 之前），3.9 及以前 13 个（replies 之前），
/// 3.10 及以前 14 个（assigned 之前）。
const LEGACY_DEFAULT_MASKS: [i64; 3] = [(1 << 12) - 1, (1 << 13) - 1, (1 << 14) - 1];

fn mask(include: &[&str]) -> i64 {
    SECTIONS
        .iter()
        .enumerate()
        .filter(|(_, (n, _))| include.is_empty() || include.contains(n))
        .fold(0, |m, (i, _)| m | (1 << i))
}

// ---------- 快照 ----------

struct Who {
    id: String,
    agent: Option<String>,
    role: Option<String>,
    cwd: Option<String>,
    thread: Option<String>,
    state: Option<String>,
    lineage: Vec<String>,
}

/// agent、role、cwd、thread、connection_state。
type SessionRow = (String, String, Option<String>, Option<String>, String);

fn who(cx: &Ctx<'_>, session: &str) -> Result<Who, DomainError> {
    let row: Option<SessionRow> = cx
        .tx
        .query_row(
            "SELECT agent_id, role, cwd, thread_id, connection_state FROM agent_sessions WHERE project_id = ?1 AND id = ?2",
            params![cx.p.id, session],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(db)?;
    // session 给了但不存在：不报错，按「无 session 身份」退化（02 §4.1）。
    let Some((agent, role, cwd, thread, state)) = row else {
        return Ok(Who {
            id: session.to_owned(),
            agent: None,
            role: None,
            cwd: None,
            thread: None,
            state: None,
            lineage: vec![session.to_owned()],
        });
    };
    let lineage = crate::lineage::lineage(cx.tx, &cx.p.id, session).map_err(db)?;
    Ok(Who {
        id: session.to_owned(),
        agent: Some(agent),
        role: Some(role),
        cwd,
        thread,
        state: Some(state),
        lineage,
    })
}

fn in_list(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// 可以把待确认交接展示给这个 session 的来源：lineage 里的其他 session（R4′），加上唯一一个同四元组的已关闭来源（2.x）。
fn pending_sources(cx: &Ctx<'_>, w: &Who) -> Result<Vec<String>, DomainError> {
    let Some(agent) = &w.agent else {
        return Ok(Vec::new());
    };
    let quad: Vec<String> = cx
        .tx
        .prepare_cached(
            "SELECT DISTINCT s.id FROM handoffs h
             JOIN agent_sessions s ON s.project_id = h.project_id AND s.id = h.from_session_id
             JOIN work_items i ON i.project_id = h.project_id AND i.id = h.work_item_id
             WHERE h.project_id = ?1 AND h.to_session_id IS NULL AND h.acknowledged_at IS NULL
               AND h.to_agent_id = ?2 AND s.agent_id = ?2 AND s.connection_state = 'CLOSED'
               AND s.cwd IS ?3 AND s.thread_id IS ?4 AND s.role = ?5
               AND i.status NOT IN ('DONE', 'CANCELLED')
             LIMIT 2",
        )
        .map_err(db)?
        .query_map(params![cx.p.id, agent, w.cwd, w.thread, w.role], |r| {
            r.get(0)
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    let mut sources: Vec<String> = w.lineage.iter().filter(|s| **s != w.id).cloned().collect();
    if let [one] = quad.as_slice()
        && !sources.contains(one)
    {
        sources.push(one.clone());
    }
    Ok(sources)
}

/// 没人在做的进行中任务（ATM-T-1190）。
///
/// 会话心跳超时死掉，或 `atm_end` 释放了领取，任务都还停在 IN_PROGRESS 之类的状态，而 `next` 只列 READY、
/// `own` 只列本 lineage 领着的——新会话 lineage 接不上，这些任务就哪儿都不出现。实测 150 个里 107 个是同一个
/// agent_id 之后又开过会话、却因为看不见而没接回来。
struct Stale {
    key: String,
    title: String,
    status: String,
    days: i64,
    evidence: bool,
    /// 这个 Agent 建过、被指派过、领过或写过进度。
    mine: bool,
    version: i64,
    /// 还挂着别人已过期的领取：接手要 `start` 带 `expected_version` 与 `takeover_stale: true`。
    takeover: bool,
    /// 能照 `next` 的契约直接 `start`：状态在做、没有领取、不归别的电脑、依赖都已 DONE（R1-1、R1-2）。
    /// 等人、等别的 Agent、受阻、要接管、前置没好的只在 stale 里列着，不往 next 里塞。
    resumable: bool,
    /// 子任务都已结束、至少做完了一个：差的是核对验收后关掉它，不是接着做（ATM-T-1335）。
    children_done: bool,
    /// 搁置到日子刚回来，还没人动过（ATM-T-1348）。
    back: bool,
    /// 归这台电脑做（ADR-021）。
    here: bool,
    /// 归哪台别的电脑、或挂着哪台的领取：续租不同步，那台也许还在做，要看得出来。
    on: Option<String>,
}

impl Stale {
    fn view(&self) -> Value {
        let mut v = json!({
            "key": self.key,
            "title": self.title,
            "status": self.status,
            "staleDays": self.days,
            "hasEvidence": self.evidence,
            "mine": self.mine,
            "version": self.version,
            "takeover": self.takeover,
        });
        if self.children_done {
            v["childrenDone"] = json!(true);
        }
        if let Some(on) = &self.on {
            v["on"] = json!(on);
        }
        v
    }
}

/// 无主：没有领取，或领取它的 session 已关闭（或已不存在）且租约过期。租约过期但 session 仍在线的不算——
/// 那个 Agent 可能还在干（对账视图的 `LEASE_EXPIRED_ONLINE`）。别的电脑的会话在这台上一直记着在线，不作数：断了电、
/// 直接关了机的都这样，过期就算（与对账视图相同）。本 lineage 领着的已经在 `own` 里，不重复。
/// 还有没结束的子任务的父任务不列：真正要接的是那些子任务。子任务都做完了的，没开过工也列（ATM-T-1335）。
/// 归这台的排在最前（ADR-021）：同一个 agent_id 留下的旧账再多，也不把它挤出这三条。归别的电脑的，那台做过、现在没人在做
/// 才列，排在最后，带那台的名字：交过去、做了一半、第二天回到这台，得找得到。刚交过去、那台还没动手的不列。
fn stale_sql() -> String {
    format!(
        "
    SELECT w.local_no, w.title, w.status, w.last_evidence_at IS NOT NULL,
           CAST(julianday(:now) - julianday(w.updated_at) AS INTEGER),
           COALESCE(:agent IS NOT NULL AND (
             w.created_by_agent_id = :agent OR w.assignee_agent_id = :agent OR s.agent_id = :agent
             OR EXISTS (SELECT 1 FROM progress_updates u
                        JOIN agent_sessions us ON us.project_id = u.project_id AND us.id = u.session_id
                        WHERE u.project_id = w.project_id AND u.work_item_id = w.id AND us.agent_id = :agent)
           ), 0) AS mine,
           w.version, w.claimed_by_session_id IS NOT NULL,
           NOT EXISTS (SELECT 1 FROM work_item_relations r
                       JOIN work_items d ON d.project_id = r.project_id AND d.id = r.source_id
                       WHERE r.project_id = w.project_id AND r.target_id = w.id
                         AND r.relation_type = 'BLOCKS' AND d.status <> 'DONE') AS unblocked,
           EXISTS (SELECT 1 FROM work_items c WHERE c.project_id = w.project_id AND c.parent_id = w.id
                     AND c.status = 'DONE' AND c.type <> 'REVIEW'),
           EXISTS (SELECT 1 FROM work_item_shelf sh WHERE sh.project_id = w.project_id AND sh.work_item_id = w.id
                     AND sh.state = 'KEPT' AND sh.until IS NOT NULL) AS back,
           {HERE_SQL} AS here,
           CASE WHEN {ELSEWHERE_SQL} THEN w.assigned_site WHEN w.claimed_by_session_id IS NOT NULL THEN s.origin_site END AS place
    FROM work_items w
    LEFT JOIN agent_sessions s ON s.project_id = w.project_id AND s.id = w.claimed_by_session_id
    WHERE w.project_id = :pid
      AND (w.status IN ('CLAIMED', 'IN_PROGRESS', 'VERIFYING', 'BLOCKED', 'WAITING_AGENT', 'WAITING_USER')
           OR (w.status IN ('BACKLOG', 'READY') AND EXISTS (
                 SELECT 1 FROM work_items c WHERE c.project_id = w.project_id AND c.parent_id = w.id
                   AND c.status = 'DONE' AND c.type <> 'REVIEW')))
      AND (w.claimed_by_session_id IS NULL
           OR (w.claim_lease_until <= :now AND (s.id IS NULL OR s.connection_state = 'CLOSED' OR s.origin_site IS NOT NULL)
               AND w.claimed_by_session_id NOT IN (SELECT value FROM json_each(:lineage))))
      AND NOT EXISTS (SELECT 1 FROM work_items c WHERE c.project_id = w.project_id AND c.parent_id = w.id
                        AND c.status NOT IN ('DONE', 'CANCELLED'))
      AND NOT EXISTS (SELECT 1 FROM work_item_shelf sh WHERE sh.project_id = w.project_id AND sh.work_item_id = w.id
                        AND sh.state = 'SHELVED')
      AND (NOT {ELSEWHERE_SQL} OR w.claimed_by_session_id IS NOT NULL OR
           (SELECT us.origin_site FROM progress_updates u
              LEFT JOIN agent_sessions us ON us.project_id = u.project_id AND us.id = u.session_id
             WHERE u.project_id = w.project_id AND u.work_item_id = w.id
             ORDER BY u.created_at DESC, u.id DESC LIMIT 1) IS NOT NULL)
    ORDER BY here DESC, {ELSEWHERE_SQL}, back DESC,
             back AND unblocked AND w.claimed_by_session_id IS NULL
               AND w.status IN ('CLAIMED', 'IN_PROGRESS', 'VERIFYING') DESC, -- 到日子又能直接开工的，不被同一天的别的挤掉
             mine DESC,
             CASE WHEN w.status IN ('BLOCKED', 'WAITING_AGENT', 'WAITING_USER') THEN 1 ELSE 0 END,
             w.updated_at DESC, w.local_no DESC
    LIMIT 3"
    )
}

fn stale(cx: &Ctx<'_>, who: Option<&Who>) -> Result<Vec<Stale>, DomainError> {
    let sites = Sites::load(cx.tx).map_err(db)?;
    let lineage = json!(who.map_or(&[][..], |w| w.lineage.as_slice())).to_string();
    let agent = who.and_then(|w| w.agent.clone());
    cx.tx
        .prepare_cached(&stale_sql())
        .map_err(db)?
        .query_map(
            rusqlite::named_params! {
                ":pid": cx.p.id,
                ":now": cx.now.to_string(),
                ":agent": agent,
                ":lineage": lineage,
            },
            |r| {
                let status: String = r.get(2)?;
                let takeover: bool = r.get(7)?;
                let on = r
                    .get::<_, Option<u16>>(12)?
                    .and_then(|s| Some(sites.as_ref()?.name(s)));
                let deps_ready: bool = r.get(8)?;
                Ok(Stale {
                    key: views::task_key(cx, r.get(0)?),
                    title: r.get(1)?,
                    resumable: matches!(status.as_str(), "CLAIMED" | "IN_PROGRESS" | "VERIFYING")
                        && !takeover
                        && on.is_none()
                        && deps_ready,
                    status,
                    evidence: r.get(3)?,
                    days: r.get::<_, Option<i64>>(4)?.unwrap_or(0).max(0),
                    mine: r.get(5)?,
                    version: r.get(6)?,
                    takeover,
                    children_done: r.get(9)?,
                    back: r.get(10)?,
                    here: r.get(11)?,
                    on,
                })
            },
        )
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)
}

/// 在等人、等别的 Agent、受阻：交过来了也别急着开工，开了工，要用户答的那个问题就从眼前没了。
const WAITS: [&str; 3] = ["BLOCKED", "WAITING_AGENT", "WAITING_USER"];

/// 另一台电脑交过来、这台还没开工的任务：`{key, from, note, code}`，在等的（[`WAITS`]）另带 `title` 与 `status`。
/// 能直接开工的在前，在等的在后，同类里最近的在前。交接说明取自交过来的那条事件，
/// `code` 是取代码的命令（[`crate::carry`]）。它自己、或跟着它走的哪个子任务在这台开了工，就不再出现，说明在进度里。
fn handed_over(cx: &Ctx<'_>, session: Option<&str>) -> Result<Vec<Value>, DomainError> {
    let Some(sites) = Sites::load(cx.tx).map_err(db)? else {
        return Ok(Vec::new());
    };
    let mine = format!(
        "{HERE_SQL} AND w.claimed_by_session_id IS NULL AND w.status NOT IN ('DONE', 'CANCELLED') AND NOT {SHELVED_SQL}"
    );
    let any: bool = cx
        .tx
        .prepare_cached(&format!(
            "SELECT EXISTS (SELECT 1 FROM work_items w WHERE w.project_id = ?1 AND {mine})"
        ))
        .map_err(db)?
        .query_row([&cx.p.id], |r| r.get(0))
        .map_err(db)?;
    if !any {
        return Ok(Vec::new());
    }
    // 事件没有按任务的索引：从事件一侧走一遍，不逐个任务去找。取的是每个任务最后一次（MAX 所在的那一行）。
    let last: Vec<(i64, String, String, String, String)> = cx
        .tx
        .prepare_cached(&format!(
            "WITH RECURSIVE last AS (
               SELECT w.local_no, e.payload_json, w.id, w.title, w.status, MAX(e.seq) AS seq
               FROM events e CROSS JOIN work_items w ON w.project_id = e.project_id AND w.id = e.aggregate_id
               WHERE e.project_id = ?1 AND e.type = 'work.assigned' AND {mine}
               GROUP BY w.id
             ), {}
             SELECT local_no, payload_json, id, title, status FROM last
             WHERE NOT EXISTS (SELECT 1 FROM begun WHERE begun.id = last.id AND begun.seq > last.seq)
             ORDER BY status IN ('BLOCKED', 'WAITING_AGENT', 'WAITING_USER'), seq DESC",
            begun_sql("last")
        ))
        .map_err(db)?
        .query_map([&cx.p.id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    let mut out: Vec<Value> = Vec::new();
    for (no, payload, id, title, status) in last {
        let payload: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
        // 载荷里的 `site` 是同步时补的来源；没有它、或就是这台，是在这台上指定的。
        let from = payload["site"].as_u64().and_then(|s| u16::try_from(s).ok());
        let Some(from) = from.filter(|s| *s != sites.me) else {
            continue;
        };
        let mut v = json!({ "key": views::task_key(cx, no), "from": sites.name(from) });
        // 能开工的在 `next` 里有标题；在等的哪儿都没有，得看得出它在等。
        if WAITS.contains(&status.as_str()) {
            v["title"] = json!(crate::work::reply::clip(&title, 60));
            v["status"] = json!(status);
        }
        if let Some(note) = payload["note"].as_str() {
            // 第一条的说明给全；后面的够看出是什么就行。
            v["note"] = json!(if out.is_empty() {
                note.to_owned()
            } else {
                crate::work::reply::clip(note, 100)
            });
        }
        // 只给第一条；别的在开工的回执里。
        if out.is_empty()
            && let Some(code) =
                crate::carry::before_start(cx.tx, &cx.p.id, &id, session).map_err(db)?
        {
            v["code"] = json!(code);
        }
        out.push(v);
        if out.len() == 2 {
            break;
        }
    }
    Ok(out)
}

/// 快照载荷（camelCase，2.x `BriefSnapshot`）与记录 key 列表。`handoff_shown`：这次的回答里有 `handoff` 一节。
fn snapshot(
    cx: &Ctx<'_>,
    session: Option<&str>,
    handoff_shown: bool,
) -> Result<Map<String, Value>, DomainError> {
    let tx = cx.tx;
    let pid = &cx.p.id;
    let objective: Option<(String, String)> = tx
        .query_row(
            "SELECT id, title FROM objectives WHERE project_id = ?1 AND status = 'ACTIVE' ORDER BY updated_at DESC, local_no DESC LIMIT 1",
            [pid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db)?;
    let milestone: Option<String> = match &objective {
        Some((oid, _)) => tx
            .query_row(
                "SELECT title FROM milestones WHERE project_id = ?1 AND objective_id = ?2 AND status = 'ACTIVE'
                 ORDER BY sort_key, local_no LIMIT 1",
                params![pid, oid],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?,
        None => None,
    };
    // U-1：冷启动的 Agent 要回答「还有几个没做完」、按标题找到要做的任务，原来只能再调一次 task_list。
    // 计数加上 ready 与 open（未终态），next 里的任务另给标题（nextTitles，key → 标题）。
    // 搁置着的不算在里面，另给一个数（ATM-T-1336）。
    let counts: (i64, i64, i64, i64, i64, i64, i64) = tx
        .query_row(
            &format!(
                "SELECT COALESCE(SUM(status IN ('CLAIMED','IN_PROGRESS','VERIFYING')), 0),
                    COALESCE(SUM(status = 'BLOCKED'), 0), COALESCE(SUM(status = 'WAITING_USER'), 0),
                    COALESCE(SUM(status = 'WAITING_AGENT'), 0), COALESCE(SUM(status = 'READY' AND NOT {ELSEWHERE_SQL}), 0),
                    COALESCE(SUM(status NOT IN ('DONE','CANCELLED')), 0),
                    (SELECT COUNT(*) FROM work_items w WHERE w.project_id = ?1
                       AND w.status NOT IN ('DONE','CANCELLED') AND EXISTS (SELECT 1 FROM work_item_shelf sh
                         WHERE sh.project_id = ?1 AND sh.work_item_id = w.id AND sh.state = 'SHELVED'))
             FROM work_items w WHERE project_id = ?1 AND id NOT IN (
               SELECT work_item_id FROM work_item_shelf WHERE project_id = ?1 AND state = 'SHELVED')"
            ),
            [pid],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .map_err(db)?;
    // next：归这台电脑的最先（ADR-021），再是搁置到日子刚回来的（ATM-T-1348），其余近 30 天动过的在前，再按优先级，同级里最近动过的在前；同一批建的（时间相同）仍按计划次序。
    // sort_key 只是创建次序，不能排在时间前面，否则永远是最老的那几个。
    let fresh_since = cx.now.plus_minutes(-NEXT_FRESH_DAYS * 24 * 60).to_string();
    let ready_rows: Vec<(String, String, bool, bool)> = tx
        .prepare_cached(&format!(
            "SELECT w.local_no, w.title, {BACK_SQL} AS back, {HERE_SQL} AS here FROM work_items w WHERE w.project_id = ?1 AND {READY_SQL}
             ORDER BY here DESC, back DESC, w.updated_at < ?2,
                      CASE w.priority WHEN 'CRITICAL' THEN 0 WHEN 'HIGH' THEN 1 WHEN 'NORMAL' THEN 2 ELSE 3 END,
                      w.updated_at DESC, w.sort_key, w.local_no LIMIT 3"
        ))
        .map_err(db)?
        .query_map([pid, &fresh_since], |r| {
            Ok((views::task_key(cx, r.get::<_, i64>(0)?), r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;

    let who = match session {
        Some(s) => Some(who(cx, s)?),
        None => None,
    };
    let own_titled: Vec<(String, String)> = match &who {
        Some(w) => {
            let sql = format!(
                "SELECT local_no, title FROM work_items w WHERE project_id = ? AND claimed_by_session_id IN ({})
                 AND status NOT IN ('DONE','CANCELLED') AND NOT {SHELVED_SQL} ORDER BY updated_at DESC, local_no DESC LIMIT 5",
                in_list(w.lineage.len())
            );
            let mut args: Vec<&dyn rusqlite::ToSql> = vec![pid];
            args.extend(w.lineage.iter().map(|s| s as &dyn rusqlite::ToSql));
            tx.prepare(&sql)
                .map_err(db)?
                .query_map(args.as_slice(), |r| {
                    Ok((views::task_key(cx, r.get::<_, i64>(0)?), r.get(1)?))
                })
                .map_err(db)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db)?
        }
        None => Vec::new(),
    };
    let own: Vec<String> = own_titled.iter().map(|(k, _)| k.clone()).collect();

    // currentTask：本 lineage 领的 → 有发给本 session 的交接 → 有来自可展示来源的待确认交接 → 其他；再按更新时间。
    let (current, handoff) = match &who {
        Some(w) => {
            let sources = pending_sources(cx, w)?;
            let agent = w.agent.clone().unwrap_or_default();
            let sql = format!(
                "SELECT {} FROM work_items w WHERE w.project_id = ? AND w.status NOT IN ('DONE','CANCELLED') AND NOT {SHELVED_SQL}
                   AND (w.claimed_by_session_id IN ({lin}) OR (w.assignee_agent_id = ? AND NOT {ELSEWHERE_SQL}
                        -- ATM-T-1213、ATM-T-1346：同一个 agent 的别的会话领着的，不是「你的当前任务」，那个会话断了也一样
                        -- （要接手的在 stale 里）；它自己留了还没人接的交接才算。
                        AND (w.claimed_by_session_id IS NULL OR EXISTS (
                              SELECT 1 FROM handoffs h WHERE h.project_id = w.project_id AND h.work_item_id = w.id
                                AND h.from_session_id = w.claimed_by_session_id AND h.to_session_id IS NULL
                                AND h.acknowledged_at IS NULL))))
                 ORDER BY CASE
                   WHEN w.claimed_by_session_id IN ({lin}) THEN 0
                   WHEN EXISTS (SELECT 1 FROM handoffs h WHERE h.project_id = w.project_id AND h.work_item_id = w.id
                                AND h.to_session_id = ?) THEN 1
                   WHEN EXISTS (SELECT 1 FROM handoffs h WHERE h.project_id = w.project_id AND h.work_item_id = w.id
                                AND h.from_session_id IN ({src}) AND h.to_session_id IS NULL
                                AND h.acknowledged_at IS NULL AND h.to_agent_id = ?) THEN 2
                   ELSE 3 END, {HERE_SQL} DESC, w.updated_at DESC, w.local_no DESC LIMIT 1",
                views::TASK_COLS
                    .split(',')
                    .map(|c| format!("w.{}", c.trim()))
                    .collect::<Vec<_>>()
                    .join(", "),
                lin = in_list(w.lineage.len()),
                src = if sources.is_empty() {
                    "NULL".to_owned()
                } else {
                    in_list(sources.len())
                },
            );
            let mut args: Vec<&dyn rusqlite::ToSql> = vec![pid];
            args.extend(w.lineage.iter().map(|s| s as &dyn rusqlite::ToSql));
            args.push(&agent);
            args.extend(w.lineage.iter().map(|s| s as &dyn rusqlite::ToSql));
            args.push(&w.id);
            args.extend(sources.iter().map(|s| s as &dyn rusqlite::ToSql));
            args.push(&agent);
            let row = tx
                .query_row(&sql, args.as_slice(), views::TaskRow::from_row)
                .optional()
                .map_err(db)?;
            let handoff = match (&row, &w.agent) {
                (Some(t), Some(agent)) => {
                    // 之后别的电脑又在上面写过进度的不给：那边已经往前走了，照旧的下一步做就是倒回去（ADR-021）。
                    let sql = format!(
                        "SELECT h.summary, h.next_action, h.checkpoint_sequence FROM handoffs h
                         JOIN agent_sessions s ON s.project_id = h.project_id AND s.id = h.from_session_id
                         WHERE h.project_id = ? AND h.work_item_id = ?
                           AND (h.to_session_id = ? OR (h.to_session_id IS NULL AND h.acknowledged_at IS NULL
                                AND h.from_session_id IN ({src}) AND h.to_agent_id = ?))
                           AND s.agent_id = ? AND s.role = ?
                           AND NOT EXISTS (SELECT 1 FROM progress_updates u
                                 JOIN agent_sessions o ON o.project_id = u.project_id AND o.id = u.session_id
                                 WHERE u.project_id = h.project_id AND u.work_item_id = h.work_item_id
                                   AND u.created_at > h.created_at AND o.origin_site IS NOT NULL)
                         ORDER BY CASE WHEN h.to_session_id IS NOT NULL THEN 0 ELSE 1 END,
                                  h.checkpoint_sequence DESC, h.created_at DESC LIMIT 1",
                        src = if sources.is_empty() {
                            "NULL".to_owned()
                        } else {
                            in_list(sources.len())
                        },
                    );
                    let role = w.role.clone().unwrap_or_default();
                    let mut args: Vec<&dyn rusqlite::ToSql> = vec![pid, &t.id, &w.id];
                    args.extend(sources.iter().map(|s| s as &dyn rusqlite::ToSql));
                    args.push(agent);
                    args.push(agent);
                    args.push(&role);
                    tx.query_row(&sql, args.as_slice(), |r| {
                        Ok(json!({
                            "summary": r.get::<_, String>(0)?,
                            "nextAction": r.get::<_, String>(1)?,
                            "checkpointSequence": r.get::<_, i64>(2)?,
                        }))
                    })
                    .optional()
                    .map_err(db)?
                }
                _ => None,
            };
            (row, handoff)
        }
        None => (None, None),
    };

    let records: Vec<Value> = tx
        .prepare_cached(
            "SELECT local_no, kind, summary, importance, source_type, source_actor_id, source_session_id, source_ref FROM records
             WHERE project_id = ?1 AND status = 'ACTIVE' AND scope NOT IN ('ATM_FEEDBACK')
               AND ((kind = 'CONSTRAINT' AND source_type = 'USER')
                 OR (kind IN ('DECISION','CONSTRAINT','FACT','RISK') AND importance IN ('HIGH','CRITICAL')))
             ORDER BY CASE WHEN source_type = 'USER' AND kind = 'CONSTRAINT' THEN 0 ELSE 1 END,
                      CASE importance WHEN 'CRITICAL' THEN 0 ELSE 1 END, updated_at DESC, local_no DESC
             LIMIT 8",
        )
        .map_err(db)?
        .query_map([pid], |r| {
            let kind: String = r.get(1)?;
            Ok(json!({
                "key": cx.p.keys.record(views::record_letter(&kind), r.get(0)?),
                "kind": kind,
                "summary": r.get::<_, String>(2)?,
                "importance": r.get::<_, String>(3)?,
                "source_type": r.get::<_, String>(4)?,
                // Agent 的 brief 在预算时去掉这三项（record_view）；界面的 2.0 brief 原样带着。
                "source_actor_id": r.get::<_, Option<String>>(5)?,
                "source_session_id": r.get::<_, Option<String>>(6)?,
                "source_ref": r.get::<_, Option<String>>(7)?,
            }))
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;

    let (current_task, recent, artifacts) = match &current {
        Some(t) => {
            let claim = t.claimed_by.as_ref().map_or(
                Value::Null,
                |s| json!({ "session": s, "leaseUntil": t.lease }),
            );
            let mut task = json!({
                "key": views::task_key(cx, t.local_no),
                "title": t.title,
                "status": t.status,
                "version": t.version,
                "acceptance": serde_json::from_str::<Value>(&t.acceptance_json).unwrap_or(json!([])),
                "blockedReason": t.blocked_reason,
                "waitingFor": t.waiting_for,
                "dependencies": views::dependencies(cx, &t.id)?,
                "claim": claim,
            });
            // ATM-T-1278：复核的场景与轮次，只在有内容时出现。
            if let Some(review) =
                crate::review_rounds::brief_view(tx, pid, &cx.p.keys, &t.id).map_err(db)?
            {
                task["review"] = review;
            }
            // 开着同步时，收工的话也记成一条进度（给另一台看）；它已经在 `handoff` 里时，给它前面那条。
            let told = match &handoff {
                Some(h) if handoff_shown && crate::sites::me(tx).map_err(db)?.is_some() => {
                    let text = |k: &str| h[k].as_str().unwrap_or_default().to_owned();
                    crate::session::closing_note(&text("summary"), &text("nextAction"))
                }
                _ => String::new(),
            };
            let recent: Vec<String> = tx
                .prepare_cached(
                    "SELECT summary FROM progress_updates WHERE project_id = ?1 AND work_item_id = ?2
                     ORDER BY created_at DESC, id DESC LIMIT 2",
                )
                .map_err(db)?
                .query_map([pid, &t.id], |r| r.get(0))
                .map_err(db)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db)?;
            // 末行还说了代码留在哪台的不算同一段：交接里没有那一行。
            let repeated = recent.first() == Some(&told);
            let recent = recent.into_iter().nth(usize::from(repeated));
            // 开了工、还没写过进度：代码可能还没取，上下文压缩之后也找得到。
            // 还没开工的，`assigned` 里已经给了。
            if t.claimed_by.is_some()
                && let Some(code) =
                    crate::carry::after_start(tx, pid, &t.id, session).map_err(db)?
            {
                task["code"] = json!(code);
            }
            let artifacts: Vec<Value> = tx
                .prepare_cached(
                    "SELECT name, COALESCE(local_path, external_ref) FROM artifacts
                     WHERE project_id = ?1 AND work_item_id = ?2 ORDER BY created_at DESC, id DESC LIMIT 3",
                )
                .map_err(db)?
                .query_map(params![pid, t.id], |r| {
                    Ok(json!({ "name": r.get::<_, String>(0)?, "ref": r.get::<_, Option<String>>(1)? }))
                })
                .map_err(db)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db)?;
            (task, recent, artifacts)
        }
        None => (Value::Null, None, Vec::new()),
    };

    let stale = stale(cx, who.as_ref())?;
    let handed = handed_over(cx, session)?;
    // 同一段说明不写两遍：当前任务就是交过来的那个时，只在 `assigned` 里。
    let recent = recent.filter(|r| {
        !handed
            .iter()
            .any(|h| h["key"] == current_task["key"] && h["note"].as_str() == Some(r.as_str()))
    });

    // 归这台电脑的：用户点名要在这里做，先于其余的一切；只让着写明了下一步的交接。
    let mut next: Vec<String> = stale
        .iter()
        .filter(|s| s.here && s.resumable)
        .map(|s| &s.key)
        .chain(ready_rows.iter().filter(|r| r.3).map(|r| &r.0))
        .cloned()
        .collect();
    if let Some(action) = handoff.as_ref().and_then(|h| h["nextAction"].as_str())
        && !action.is_empty()
    {
        let at = if action == crate::session::DEFAULT_NEXT {
            next.len()
        } else {
            0
        };
        next.insert(at, action.to_owned());
    }
    // 定了日子的，到日子就是今天该做的：排在最前，不被回复、旧账挤掉（那两样另有 replies、stale 列着）。
    let back = stale
        .iter()
        .filter(|s| s.back && s.resumable)
        .map(|s| &s.key);
    for k in back.chain(ready_rows.iter().filter(|r| r.2).map(|r| &r.0)) {
        if !next.contains(k) {
            next.push(k.clone());
        }
    }
    // 接着是用户刚回了话、没人接着的。
    let lineage = who.as_ref().map_or(&[][..], |w| w.lineage.as_slice());
    let replies = crate::work::reply::heard(tx, pid, &cx.p.keys, lineage)?;
    for r in replies.iter().filter(|r| r.startable) {
        if !next.contains(&r.key) {
            next.push(r.key.clone());
        }
    }
    // 自己丢下的、能直接 start 接着做的无主任务排在新任务前面：先把干了一半的收掉，再开新的。
    for s in stale.iter().filter(|s| s.mine && s.resumable) {
        if !next.contains(&s.key) {
            next.push(s.key.clone());
        }
    }
    for (k, ..) in &ready_rows {
        if !next.contains(k) {
            next.push(k.clone());
        }
    }
    next.truncate(3);
    let next_titles: Map<String, Value> = stale
        .iter()
        .map(|s| (s.key.clone(), s.title.clone()))
        .chain(ready_rows.into_iter().map(|(k, title, ..)| (k, title)))
        .chain(replies.iter().map(|r| (r.key.clone(), r.title.clone())))
        .filter(|(k, _)| next.contains(k))
        .map(|(k, title)| (k, json!(title)))
        .collect();

    // ATM-T-1221：和正在做的事相关的知识。读知识出错不影响 brief，当作没有。
    let mut context: Vec<String> = Vec::new();
    context.extend(objective.iter().map(|(_, t)| t.clone()));
    context.extend(milestone.iter().cloned());
    context.extend(own_titled.iter().map(|(_, t)| t.clone()));
    context.extend(
        next_titles
            .values()
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    if let Some(t) = current_task.get("title").and_then(Value::as_str) {
        context.push(t.to_owned());
    }
    // 没有任务文字时也要算：仓库路径命中不依赖任务（peer ATM-T-1218 r1 F4，冷启动最需要仓库知识）。
    let knowledge = super::knowledge_related::related(tx, pid, &context).unwrap_or_default();

    let mut m = Map::new();
    m.insert("truncated".into(), json!(false));
    m.insert("project".into(), json!(cx.p.code));
    m.insert("seq".into(), json!(cx.p.seq));
    m.insert("objective".into(), json!(objective.map(|(_, t)| t)));
    m.insert("milestone".into(), json!(milestone));
    m.insert("active".into(), json!(counts.0));
    m.insert("blocked".into(), json!(counts.1));
    m.insert("waitingUser".into(), json!(counts.2));
    m.insert("waitingAgent".into(), json!(counts.3));
    m.insert("ready".into(), json!(counts.4));
    m.insert("open".into(), json!(counts.5));
    if counts.6 > 0 {
        m.insert("shelved".into(), json!(counts.6));
    }
    m.insert("own".into(), json!(own));
    m.insert("next".into(), json!(next));
    m.insert("nextTitles".into(), Value::Object(next_titles));
    m.insert(
        "stale".into(),
        Value::Array(stale.iter().map(Stale::view).collect()),
    );
    m.insert("records".into(), Value::Array(records));
    m.insert("currentTask".into(), current_task);
    m.insert("handoff".into(), handoff.unwrap_or(Value::Null));
    // 进展最多 500 字，交接说明再加一行代码状态；更长的只会是用户的回复，这台上的另列在 `replies` 里。
    let recent = recent.map(|r| {
        if r.chars().count() > crate::work::assign::HANDOFF_CHARS {
            crate::work::reply::clip(&r, 100)
        } else {
            r
        }
    });
    m.insert("recentProgress".into(), json!(recent));
    // 空的不写：它在丢弃顺序里排第一，留着只会让回执多一段 omitted_sections。
    if !artifacts.is_empty() {
        m.insert("artifacts".into(), Value::Array(artifacts));
    }
    if !replies.is_empty() {
        // 默认上限只有 1200 字：两条够说明情况，其余的任务已经排在 next 里。
        let views = replies
            .iter()
            .take(2)
            .map(crate::work::reply::Heard::view)
            .collect();
        m.insert("replies".into(), Value::Array(views));
    }
    if !handed.is_empty() {
        m.insert("assigned".into(), Value::Array(handed));
    }
    if !knowledge.is_empty() {
        m.insert("knowledge".into(), Value::Array(knowledge));
    }
    Ok(m)
}

/// 记录版本：紧凑记录去掉 related_records（C-12）后的 sha256 前 6 字节。
fn record_version(cx: &Ctx<'_>, key: &str) -> Result<Option<String>, DomainError> {
    let id = match views::record_id(cx, key) {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::RECORD_NOT_FOUND => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut v = jsify(views::record(cx, &id)?);
    if let Value::Object(m) = &mut v {
        m.remove("related_records");
    }
    Ok(Some(b64(&sha256(js_text(&v).as_bytes())[..6])))
}

fn record_keys(payload: &Map<String, Value>) -> Vec<String> {
    payload
        .get("records")
        .and_then(Value::as_array)
        .map(|rs| {
            rs.iter()
                .filter_map(|r| {
                    r["key"]
                        .as_str()
                        .filter(|k| !k.is_empty())
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default()
}

// ---------- 游标 ----------

struct Target<'a> {
    session: Option<&'a str>,
    mask: i64,
    task_key: Option<&'a str>,
    since_seq: Option<i64>,
}

fn target_hash(cx: &Ctx<'_>, t: &Target<'_>) -> String {
    let v = json!([
        cx.p.id,
        t.session.unwrap_or(""),
        t.mask,
        t.task_key,
        t.since_seq
    ]);
    b64(&sha256(js_text(&v).as_bytes())[..8])
}

fn short_key(code: &str, key: &str) -> String {
    key.strip_prefix(&format!("{code}-"))
        .unwrap_or(key)
        .to_owned()
}

fn full_key(code: &str, short: &str) -> String {
    // 同步过的项目另有机器段（`S2-T-0001`）与 `~` 后缀（`T-0001~K3`）：去掉它们之后是原来的短写法才补代码。
    // 原来的短写法里没有 `~`、也不以 `S<数字>-` 开头，所以从未同步的项目照旧。
    let (body, suffix) = match short.split_once('~') {
        Some((body, suffix)) => (body, Some(suffix)),
        None => (short, None),
    };
    let body = match body.split_once('-') {
        Some((site, rest))
            if site.len() > 1
                && site.starts_with('S')
                && site[1..].bytes().all(|c| c.is_ascii_digit()) =>
        {
            rest
        }
        _ => body,
    };
    let b = body.as_bytes();
    if b.len() >= 3
        && b[0].is_ascii_uppercase()
        && b[1] == b'-'
        && b[2..].iter().all(u8::is_ascii_digit)
        && suffix.is_none_or(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric()))
    {
        format!("{code}-{short}")
    } else {
        short.to_owned()
    }
}

struct Cursor {
    target: String,
    offset: usize,
    records: Vec<(String, String)>,
    seq: i64,
    expires: i64,
}

fn expiry(now_ms: i64) -> i64 {
    (now_ms.div_euclid(TTL_MS) + 2) * TTL_MS
}

/// `b4.<世代>.<目标>.<偏移>.<seq>.<过期>.<记录>.<签名>`。
fn encode(cx: &Ctx<'_>, c: &Cursor) -> String {
    let records = c
        .records
        .iter()
        .map(|(k, v)| format!("{}:{v}", short_key(&cx.p.code, k)))
        .collect::<Vec<_>>()
        .join(",");
    let body = format!(
        "{BRIEF}.{}.{}.{}.{}.{}.{records}",
        cx.p.generation, c.target, c.offset, c.seq, c.expires
    );
    let sig = cursor::sign(&cx.key, &body);
    format!("{body}.{sig}")
}

fn decimal(text: &str) -> Option<i64> {
    let ok = text == "0"
        || (!text.is_empty()
            && text.len() <= 16
            && !text.starts_with('0')
            && text.bytes().all(|b| b.is_ascii_digit()));
    ok.then(|| text.parse().ok()).flatten()
}

fn decode(cx: &Ctx<'_>, token: &str) -> Result<Cursor, DomainError> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.first() != Some(&BRIEF) {
        return Err(cursor::foreign(token));
    }
    if parts.len() != 8 {
        return Err(cursor::tampered());
    }
    if !cursor::verify(&cx.key, &parts[..7].join("."), parts[7]) {
        return Err(cursor::tampered());
    }
    let generation = decimal(parts[1]).ok_or_else(cursor::tampered)?;
    let target = parts[2];
    let offset = decimal(parts[3]).ok_or_else(cursor::tampered)?;
    let seq = decimal(parts[4]).ok_or_else(cursor::tampered)?;
    let expires = decimal(parts[5]).ok_or_else(cursor::tampered)?;
    let mut records = Vec::new();
    if !parts[6].is_empty() {
        for entry in parts[6].split(',') {
            let mut it = entry.split(':');
            let (Some(k), Some(v), None) = (it.next(), it.next(), it.next()) else {
                return Err(cursor::tampered());
            };
            let key_ok = !k.is_empty()
                && k.bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                && k.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-');
            let ver_ok = v.len() == 8
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if !key_ok || !ver_ok {
                return Err(cursor::tampered());
            }
            records.push((full_key(&cx.p.code, k), v.to_owned()));
        }
    }
    if target.len() != 11 || records.len() > 8 || offset as usize > records.len() || expires <= 0 {
        return Err(cursor::tampered());
    }
    if generation != cx.p.generation {
        return Err(cursor::invalid("SCOPE_RESTORED"));
    }
    if cx.now.millis() > expires {
        return Err(cursor::invalid("EXPIRED"));
    }
    Ok(Cursor {
        target: target.to_owned(),
        offset: offset as usize,
        records,
        seq,
        expires,
    })
}

// ---------- 预算 ----------

fn record_view(record: &Value) -> Value {
    let mut r = record.as_object().cloned().unwrap_or_default();
    for k in ["source_actor_id", "source_session_id", "source_ref"] {
        r.remove(k);
    }
    Value::Object(r)
}

fn pick(payload: &Map<String, Value>, include: &[&str]) -> Map<String, Value> {
    if include.is_empty() {
        return payload.clone();
    }
    let keep: Vec<&str> = ALWAYS
        .iter()
        .copied()
        .chain(include.iter().flat_map(|n| section_keys(n).iter().copied()))
        .collect();
    payload
        .iter()
        .filter(|(k, _)| keep.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

struct Fit<'a> {
    include: &'a [&'static str],
    max_chars: usize,
    identity: Map<String, Value>,
    target: Target<'a>,
    begin: Option<BeginBrief>,
    snapshot: Vec<(String, String)>,
}

#[allow(clippy::too_many_arguments)]
fn candidate(
    source: &Map<String, Value>,
    identity: &Map<String, Value>,
    dropped: &[&str],
    omitted_fields: &[(String, Vec<String>)],
    count: usize,
    total: usize,
    cursor: Option<&str>,
    begin: Option<BeginBrief>,
) -> Value {
    let dropped_keys: Vec<&str> = dropped
        .iter()
        .flat_map(|s| section_keys(s).iter().copied())
        .collect();
    let mut out = identity.clone();
    out.insert(
        "project".into(),
        source.get("project").cloned().unwrap_or(Value::Null),
    );
    out.insert(
        "seq".into(),
        source.get("seq").cloned().unwrap_or(Value::Null),
    );
    for (k, v) in source {
        if ALWAYS.contains(&k.as_str())
            || dropped_keys.contains(&k.as_str())
            || identity.contains_key(k)
        {
            continue;
        }
        let v = if k == "records" {
            Value::Array(
                v.as_array()
                    .map(|rs| rs.iter().take(count).map(record_view).collect())
                    .unwrap_or_default(),
            )
        } else {
            v.clone()
        };
        out.insert(k.clone(), v);
    }
    let omitted_records = count < total;
    let truncated = !dropped.is_empty()
        || !omitted_fields.is_empty()
        || omitted_records
        || source.get("truncated") == Some(&json!(true));
    out.insert("truncated".into(), json!(truncated));
    if let Some(mode) = begin {
        out.insert("brief_mode".into(), json!(mode.as_str()));
        out.insert("brief_truncated".into(), json!(truncated));
    }
    if !dropped.is_empty() {
        out.insert("omitted_sections".into(), json!(dropped));
        // ATM-T-1213：begin 的 brief 被预算裁掉分节时，给出取回它们的那一次调用，读的人不用猜漏了什么。
        if begin.is_some() {
            out.insert(
                "brief_retry".into(),
                json!({ "name": "atm_brief", "arguments": { "session": identity.get("session"), "max_chars": 5000 } }),
            );
        }
    }
    if !omitted_fields.is_empty() {
        out.insert(
            "omitted_fields".into(),
            Value::Array(
                omitted_fields
                    .iter()
                    .map(|(s, f)| json!({ "section": s, "fields": f }))
                    .collect(),
            ),
        );
    }
    if omitted_records {
        out.insert(
            "omitted_collections".into(),
            json!([{ "section": "records", "total_items": total, "returned_items": count, "omitted_items": total - count }]),
        );
        match cursor {
            Some(c) => {
                out.insert(
                    "continuation".into(),
                    json!({ "tool": "atm_brief", "cursor": c }),
                );
            }
            None => {
                out.insert("continuation_omitted".into(), json!(true));
            }
        }
    }
    Value::Object(out)
}

/// `code`（取另一台带来的代码的命令）所在的两处。
fn code_slots(brief: &mut Map<String, Value>) -> [Option<&mut Map<String, Value>>; 2] {
    let mut assigned = None;
    let mut current = None;
    for (k, v) in brief.iter_mut() {
        match k.as_str() {
            "assigned" => assigned = v.get_mut(0).and_then(Value::as_object_mut),
            "currentTask" => current = v.as_object_mut(),
            _ => {}
        }
    }
    [assigned, current]
}

/// 2.x `fitWholeBrief`：按分节丢弃、records 整条分页、不截断字符串。
fn fit_whole(cx: &Ctx<'_>, payload: &Map<String, Value>, f: Fit<'_>) -> Result<Value, DomainError> {
    let mut source = pick(payload, f.include);
    // 取代码的命令不算进上限：它有多长由路径决定，算进去就会把交接说明整条挤掉。
    let codes = code_slots(&mut source).map(|slot| slot.and_then(|m| m.remove("code")));
    let total = source
        .get("records")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if total > 0 && total != f.snapshot.len() {
        return Err(DomainError::new(
            ErrorCode::INVALID_RESPONSE,
            "brief 的记录快照与返回集合不一致",
        )
        .detail("records", total)
        .detail("versions", f.snapshot.len()));
    }
    let seq = source.get("seq").and_then(Value::as_i64).unwrap_or(0);
    let mut count = total;
    let mut dropped: Vec<&str> = Vec::new();
    let mut omitted_fields: Vec<(String, Vec<String>)> = Vec::new();
    let mut actions: Vec<&str> = DROP_ORDER
        .iter()
        .copied()
        .filter(|s| section_keys(s).iter().any(|k| source.contains_key(*k)))
        .collect();
    let target = target_hash(cx, &f.target);
    let expires = expiry(cx.now.millis());
    loop {
        let token = (count < total).then(|| {
            encode(
                cx,
                &Cursor {
                    target: target.clone(),
                    offset: count,
                    records: f.snapshot.clone(),
                    seq,
                    expires,
                },
            )
        });
        let c = candidate(
            &source,
            &f.identity,
            &dropped,
            &omitted_fields,
            count,
            total,
            token.as_deref(),
            f.begin,
        );
        if js_len(&c) <= f.max_chars {
            let mut c = c;
            if let Value::Object(m) = &mut c {
                for (slot, code) in code_slots(m).into_iter().zip(codes) {
                    if let (Some(slot), Some(code)) = (slot, code) {
                        slot.insert("code".into(), code);
                    }
                }
            }
            return Ok(c);
        }
        if !actions.is_empty() {
            let victim = actions.remove(0);
            if victim == "records" {
                if count > 0 {
                    count -= 1;
                    actions.insert(0, "records");
                }
                continue;
            }
            if victim == "task"
                && let Some(Value::Object(task)) = source.get("task")
            {
                let compact: Map<String, Value> = ESSENTIAL_TASK
                    .iter()
                    .filter_map(|k| task.get(*k).map(|v| ((*k).to_owned(), v.clone())))
                    .collect();
                let omitted: Vec<String> = task
                    .keys()
                    .filter(|k| !compact.contains_key(*k))
                    .cloned()
                    .collect();
                if !omitted.is_empty() {
                    source.insert("task".into(), Value::Object(compact));
                    omitted_fields.push(("task".into(), omitted));
                    actions.insert(0, "task");
                    continue;
                }
            }
            dropped.push(victim);
            continue;
        }
        if count > 0 {
            count -= 1;
            continue;
        }
        let minimal = candidate(
            &source,
            &f.identity,
            &dropped,
            &omitted_fields,
            0,
            total,
            None,
            f.begin,
        );
        // C-16：连身份都放不下时报错；begin 例外，始终返回身份。
        if f.begin.is_none() && js_len(&minimal) > f.max_chars {
            return Err(too_large(
                format!("max_chars={} 连 brief 的身份字段都放不下", f.max_chars),
                json!({ "max_chars": f.max_chars, "recovery": { "action": "increase_max_chars" } }),
            ));
        }
        return Ok(minimal);
    }
}

/// 2.x `continueWholeBrief`：续读页只含 records。
fn continue_whole(
    cx: &Ctx<'_>,
    c: &Cursor,
    session: Option<&str>,
    max_chars: usize,
    records: &[Value],
) -> Result<Value, DomainError> {
    let mut returned = records.len() - c.offset;
    loop {
        let next = c.offset + returned;
        let token = (next < records.len()).then(|| {
            encode(
                cx,
                &Cursor {
                    target: c.target.clone(),
                    offset: next,
                    records: c.records.clone(),
                    seq: c.seq,
                    expires: c.expires,
                },
            )
        });
        let mut m = Map::new();
        m.insert("project".into(), json!(cx.p.code));
        m.insert("seq".into(), json!(cx.p.seq));
        if let Some(s) = session {
            m.insert("session_id".into(), json!(s));
        }
        m.insert(
            "records".into(),
            Value::Array(records[c.offset..next].iter().map(record_view).collect()),
        );
        m.insert("offset".into(), json!(c.offset));
        m.insert("returned_items".into(), json!(returned));
        m.insert("total_items".into(), json!(records.len()));
        m.insert("truncated".into(), json!(token.is_some()));
        if cx.p.seq > c.seq {
            m.insert("snapshot_advanced_from".into(), json!(c.seq));
            m.insert("snapshot_advanced_to".into(), json!(cx.p.seq));
        }
        if let Some(t) = &token {
            m.insert(
                "continuation".into(),
                json!({ "tool": "atm_brief", "cursor": t }),
            );
        }
        let v = Value::Object(m);
        if js_len(&v) <= max_chars {
            return Ok(v);
        }
        if returned > 0 {
            returned -= 1;
            continue;
        }
        return Err(too_large(
            format!("max_chars={max_chars} 放不下一条完整的记录续读"),
            json!({ "max_chars": max_chars, "recovery": { "action": "increase_max_chars", "preserve_cursor": true } }),
        ));
    }
}

fn snapshot_versions(
    cx: &Ctx<'_>,
    payload: &Map<String, Value>,
) -> Result<Vec<(String, String)>, DomainError> {
    record_keys(payload)
        .into_iter()
        .map(|k| {
            let v = record_version(cx, &k)?.ok_or_else(|| views::record_not_found(&k))?;
            Ok((k, v))
        })
        .collect()
}

/// 续读时核对冻结的记录：读不到或版本变了都是 STALE（S-056）。
fn resolve(
    cx: &Ctx<'_>,
    c: &Cursor,
    payload: &Map<String, Value>,
) -> Result<Vec<Value>, DomainError> {
    let current: Map<String, Value> = payload
        .get("records")
        .and_then(Value::as_array)
        .map(|rs| {
            rs.iter()
                .filter_map(|r| r["key"].as_str().map(|k| (k.to_owned(), r.clone())))
                .collect()
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    for (key, expected) in &c.records {
        let stale = || {
            cursor::stale(format!("brief 续读冻结的记录已经变化：{key}"))
                .detail("record_key", key.as_str())
        };
        let version = record_version(cx, key)?.ok_or_else(stale)?;
        if &version != expected {
            return Err(stale());
        }
        let record = match current.get(key) {
            Some(r) => r.clone(),
            None => {
                let full = views::record(cx, &views::record_id(cx, key)?)?;
                json!({
                    "key": full["key"], "kind": full["kind"], "summary": full["summary"],
                    "importance": full["importance"], "source_type": full["source_type"],
                })
            }
        };
        out.push(record);
    }
    Ok(out)
}

impl Service {
    /// atm_brief（S-050～S-059）。
    /// 界面的 brief（`GET /projects/:code/brief`，#41 的界面形状）：2.0 的整份快照，不分预算、不分段。
    /// 与 Agent 的 brief 同一份快照；3.0 给 Agent 加的 `ready`、`open`、`nextTitles`、`stale` 与记录 `key` 不在 2.0 里。
    pub fn ui_brief(
        &self,
        principal: &Principal,
        project: &str,
        session: Option<&str>,
    ) -> Result<Value, DomainError> {
        self.read_project(principal, Capability::ProjectRead, project, |cx| {
            let session = session.map(str::trim).filter(|s| !s.is_empty());
            let mut m = snapshot(cx, session, true)?;
            for k in [
                "ready",
                "open",
                "shelved",
                "nextTitles",
                "stale",
                "knowledge",
                "replies",
                "assigned",
            ] {
                m.remove(k);
            }
            // Agent 的 brief 里空的不写；2.0 的形状里它恒在。
            m.entry("artifacts").or_insert_with(|| json!([]));
            if let Some(Value::Array(records)) = m.get_mut("records") {
                for r in records.iter_mut().filter_map(Value::as_object_mut) {
                    r.remove("key");
                }
            }
            Ok(Value::Object(m))
        })
    }

    pub fn brief(
        &self,
        principal: &Principal,
        project: &str,
        r: &BriefRequest,
    ) -> Result<Value, DomainError> {
        self.read_project(principal, Capability::ProjectRead, project, |cx| {
            let include = parse_include(&r.include)?;
            let max_chars = r.max_chars.clamp(300, 5000);
            let session = r.session.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let target = Target {
                session,
                mask: mask(&include),
                task_key: r.task_key.as_deref(),
                since_seq: r.since_seq,
            };
            let decoded = match &r.cursor {
                Some(t) => {
                    let c = decode(cx, t)?;
                    // 默认（不带 include）的 mask 是“全部分节”，每加一个分节就多一位。旧版签发的默认游标绑的是
                    // 当时的全选（peer ATM-T-1218 r1 F1）：同一请求不带 include 时也认它，签名、期限、session、
                    // task_key、since_seq 照旧核对。
                    let legacy = include.is_empty()
                        && LEGACY_DEFAULT_MASKS
                            .iter()
                            .any(|&mask| c.target == target_hash(cx, &Target { mask, ..target }));
                    if c.target != target_hash(cx, &target) && !legacy {
                        return Err(cursor::target_mismatch("brief"));
                    }
                    Some(c)
                }
                None => None,
            };
            let wanted = |s: &str| include.is_empty() || include.contains(&s);
            let mut payload = snapshot(cx, session, wanted("handoff"))?;
            if let (Some(k), true) = (r.task_key.as_deref(), wanted("task")) {
                let t = views::task_by_key(cx, k)?;
                let view = views::task_view(cx, &t, TaskView::Context)?;
                let compact: Map<String, Value> = COMPACT_TASK
                    .iter()
                    .filter_map(|key| view.get(*key).map(|v| ((*key).to_owned(), v.clone())))
                    .collect();
                payload.insert("task".into(), Value::Object(compact));
            }
            if let (Some(since), true) = (r.since_seq, wanted("delta")) {
                let page = delta::events(cx, Some(since), 20, &[])?;
                payload.insert(
                    "delta".into(),
                    json!({ "events": page.events, "currentSequence": cx.p.seq, "hasMore": page.has_more }),
                );
            }
            let payload = match jsify(Value::Object(payload)) {
                Value::Object(m) => m,
                _ => Map::new(),
            };
            if let Some(c) = decoded {
                let records = resolve(cx, &c, &payload)?;
                return continue_whole(cx, &c, session, max_chars, &records);
            }
            let snapshot = if wanted("records") {
                snapshot_versions(cx, &payload)?
            } else {
                Vec::new()
            };
            let mut identity = Map::new();
            if let Some(s) = session {
                identity.insert("session_id".into(), json!(s));
                // C-17：已关闭的 session 在 brief 里给出提示。
                if let Ok(w) = who(cx, s)
                    && let Some(state) = w.state.filter(|st| st != "ONLINE")
                {
                    identity.insert("session_state".into(), json!(state));
                }
            }
            fit_whole(
                cx,
                &payload,
                Fit {
                    include: &include,
                    max_chars,
                    identity,
                    target,
                    begin: None,
                    snapshot,
                },
            )
        })
    }

    /// atm_begin 附带的 brief（02 §4.2 fitBegin；S-060）。身份永不裁剪。
    pub fn begin_brief(
        &self,
        principal: &Principal,
        begun: &Written,
        mode: BeginBrief,
        max_chars: usize,
    ) -> Result<Value, DomainError> {
        let result = &begun.result;
        let code = result["project"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let session = result["session"]["id"].as_str().map(str::to_owned);
        let mut identity = Map::new();
        identity.insert(
            "scope".into(),
            result.get("scope").cloned().unwrap_or(json!("project")),
        );
        identity.insert("session".into(), json!(session));
        identity.insert(
            "project".into(),
            if code.is_empty() {
                Value::Null
            } else {
                json!(code)
            },
        );
        identity.insert("surface_version".into(), json!(6));
        for (from, to) in [
            ("outcome", "outcome"),
            ("predecessorSessionId", "predecessor_session_id"),
            ("acknowledgedHandoffs", "acknowledged_handoffs"),
            ("resumeCandidates", "resume_candidates"),
            ("resumeCandidateCount", "resume_candidate_count"),
            ("sessionState", "session_state"),
            ("sessionRequired", "session_required"),
            // A3 ④：新建的项目与待写的 marker（C-L03）。
            ("projectCreated", "project_created"),
            ("sourcePath", "source_path"),
            ("marker", "marker"),
        ] {
            if let Some(v) = result.get(from).filter(|v| !v.is_null()) {
                identity.insert(to.into(), v.clone());
            }
        }
        if begun.replayed {
            identity.insert("replayed".into(), json!(true));
        }
        // A3 ③：quick task 不在任何项目里，没有 brief 可读。
        if result["scope"] == "quick" {
            identity.insert("quick".into(), result["quick"].clone());
            identity.insert("brief_mode".into(), json!("none"));
            identity.insert("brief_truncated".into(), json!(false));
            return Ok(jsify(Value::Object(identity)));
        }
        if mode == BeginBrief::None {
            identity.insert("brief_mode".into(), json!("none"));
            identity.insert("brief_truncated".into(), json!(false));
            return Ok(jsify(Value::Object(identity)));
        }
        let max_chars = max_chars.clamp(400, 5000);
        self.read_project(principal, Capability::ProjectRead, &code, |cx| {
            let payload = match jsify(Value::Object(snapshot(cx, session.as_deref(), true)?)) {
                Value::Object(m) => m,
                _ => Map::new(),
            };
            let minimal: [&'static str; 6] = [
                "counts", "next", "current", "handoff", "replies", "assigned",
            ];
            let selected = if mode == BeginBrief::Minimal {
                pick(&payload, &minimal)
            } else {
                payload
            };
            let snapshot = snapshot_versions(cx, &selected)?;
            fit_whole(
                cx,
                &selected,
                Fit {
                    include: &[],
                    max_chars,
                    identity,
                    target: Target {
                        session: session.as_deref(),
                        mask: mask(&[]),
                        task_key: None,
                        since_seq: None,
                    },
                    begin: Some(mode),
                    snapshot,
                },
            )
        })
    }
}

#[cfg(test)]
mod cursor_keys {
    use super::{full_key, short_key};

    #[test]
    fn short_keys_round_trip_with_site_segments_and_suffixes() {
        for key in [
            "ATM-T-0007",
            "ATM-D-012",
            "ATM-S2-T-0007",
            "ATM-T-0007~K3",
            "ATM-S2-T-0007~K3",
            "ATM~01J0000000000000000000ABCD",
        ] {
            assert_eq!(full_key("ATM", &short_key("ATM", key)), key, "{key}");
        }
        // 原来的短写法照旧；不是编号的原样。
        assert_eq!(full_key("ATM", "T-0007"), "ATM-T-0007");
        assert_eq!(full_key("ATM", "S-T-1"), "S-T-1");
        assert_eq!(full_key("ATM", "T-0007~"), "T-0007~");
        assert_eq!(full_key("ATM", "free text"), "free text");
    }
}
