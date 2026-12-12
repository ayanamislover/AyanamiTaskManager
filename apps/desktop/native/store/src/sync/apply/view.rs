//! 原始状态的叠加视图与合并（§6.3）、冲突判定（§6.4）。
//!
//! 应用一个事务时先在内存里合并：读原始状态（`sync_heads` / `sync_acts` / `sync_rows`）走「本事务的叠加层 →
//! 库」，合并结果、版本元数据、冲突都先记在这里。物化计划（含 `INCOMPLETE`、`NUMBER` 判断）也读这个视图。
//! 计划通过才一次写进库（[`View::write`]），所以暂存时库里什么都没动，不需要保存点。

use atm_sync_protocol::desk::ids::Rev;
use atm_sync_protocol::desk::record::{Body, Op, OpKind, Row};
use atm_sync_protocol::desk::units::unit_key;
use atm_sync_protocol::encoding::to_hex;
use atm_sync_protocol::jcs;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

use super::super::capture::write_head;
use super::super::plan::{larger, read_head};
use super::super::state::Head;
use super::super::{internal, protocol};

/// 一条要保存的冲突（§6.4 `record`）。
pub(super) struct Conflict {
    pub id: String,
    pub key: String,
    pub lost_rev: String,
    pub won_rev: String,
    pub lost_json: Option<String>,
    pub lost_hlc_ms: i64,
}

/// 一条事实：`(身份, r, 整行)`。
pub(super) type FactRow = (String, String, Map<String, Value>);

/// 被本事务改动的单元（物化与投影的输入）。
#[derive(Clone, Debug)]
pub(super) struct Changed {
    pub key: String,
    pub code: String,
    pub id: Value,
}

pub(super) struct View<'c> {
    pub conn: &'c Connection,
    pub project: String,
    heads: HashMap<String, Head>,
    acts: HashMap<String, Map<String, Value>>,
    facts: HashMap<String, (String, Map<String, Value>)>,
    /// 要写的版本元数据 `(单元键, rev, base)`。
    versions: Vec<(String, String, Option<String>)>,
    pub conflicts: Vec<Conflict>,
    /// 改动了原始状态的单元，按第一次改动的顺序。
    pub changed: Vec<Changed>,
    changed_keys: HashSet<String>,
    /// 本事务碰到的全部单元（不论是否改动了原始状态）：物化按它们找业务行。改号让出的条目只改了原始状态
    /// （改号版本已是头），它的业务行要等暂存事务应用时按头物化，而那时这个单元的 op 已经不会胜出。
    pub all: Vec<Changed>,
    all_keys: HashSet<String>,
    /// 比头版本旧、没有胜出的知识版本（作为非头修订追加，ADR D6）。
    pub older_kb: Vec<(Value, Map<String, Value>)>,
    known: Vec<String>,
}

pub(super) fn mirror_text(m: &Map<String, Value>) -> rusqlite::Result<String> {
    jcs::to_string(&Value::Object(m.clone())).map_err(protocol)
}

fn parse_obj(text: &str, what: &str) -> rusqlite::Result<Map<String, Value>> {
    serde_json::from_str(text).map_err(|e| internal("SYNC_STATE", format!("{what}：{e}")))
}

/// 冲突 ID `hex(SHA-256(JCS([unit_key, lost.rev])))`：各机器对同一事实得出同一 ID（§6.4）。
pub(super) fn conflict_id(key: &str, lost_rev: &str) -> rusqlite::Result<String> {
    let text = jcs::to_vec(&json!([key, lost_rev])).map_err(protocol)?;
    Ok(to_hex(&Sha256::digest(text)))
}

impl<'c> View<'c> {
    pub fn new(conn: &'c Connection, project: &str) -> View<'c> {
        View {
            conn,
            project: project.to_owned(),
            heads: HashMap::new(),
            acts: HashMap::new(),
            facts: HashMap::new(),
            versions: Vec::new(),
            conflicts: Vec::new(),
            changed: Vec::new(),
            changed_keys: HashSet::new(),
            all: Vec::new(),
            all_keys: HashSet::new(),
            older_kb: Vec::new(),
            known: Vec::new(),
        }
    }

    pub fn head(&self, key: &str) -> rusqlite::Result<Option<Head>> {
        match self.heads.get(key) {
            Some(h) => Ok(Some(h.clone())),
            None => read_head(self.conn, &self.project, key),
        }
    }

    /// 头版本的镜像（删除或没有头时 `None`）。
    pub fn mirror(&self, code: &str, id: &Value) -> rusqlite::Result<Option<Map<String, Value>>> {
        let key = unit_key(code, id).map_err(protocol)?;
        match self.head(&key)? {
            Some(h) if !h.deleted => h
                .mirror_json
                .as_deref()
                .map(|m| parse_obj(m, &key))
                .transpose(),
            _ => Ok(None),
        }
    }

    pub fn acts(&self, key: &str) -> rusqlite::Result<Option<Map<String, Value>>> {
        if let Some(a) = self.acts.get(key) {
            return Ok(Some(a.clone()));
        }
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT mirror_json FROM sync_acts WHERE project_id = ?1 AND unit_key = ?2",
                [&self.project, key],
                |r| r.get(0),
            )
            .optional()?;
        text.map(|t| parse_obj(&t, key)).transpose()
    }

    pub fn fact(&self, key: &str) -> rusqlite::Result<Option<(String, Map<String, Value>)>> {
        if let Some(f) = self.facts.get(key) {
            return Ok(Some(f.clone()));
        }
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT r, row_json FROM sync_rows WHERE project_id = ?1 AND unit_key = ?2",
                [&self.project, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(r, t)| Ok((r, parse_obj(&t, key)?))).transpose()
    }

    /// 原始状态层的存在（§4「外键检查」、§8.3 `exists`）：未删除的头版本，或事实。
    pub fn live(&self, code: &str, id: &Value) -> rusqlite::Result<bool> {
        let key = unit_key(code, id).map_err(protocol)?;
        Ok(self.head(&key)?.is_some_and(|h| !h.deleted) || self.fact(&key)?.is_some())
    }

    /// `t` 类事实里 `col = value` 的全部（库里的加上本事务的）：`(身份, r, 整行)`。
    pub fn facts_where(&self, t: &str, col: &str, value: &str) -> rusqlite::Result<Vec<FactRow>> {
        let prefix = format!("{t}|");
        let mut out: HashMap<String, (String, Map<String, Value>)> = HashMap::new();
        let mut st = self.conn.prepare_cached(
            "SELECT unit_key, r, row_json FROM sync_rows
              WHERE project_id = ?1 AND substr(unit_key, 1, length(?2)) = ?2
                AND json_extract(row_json, '$.' || ?3) = ?4",
        )?;
        let rows = st.query_map(params![self.project, prefix, col, value], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (key, r, text) = row?;
            out.insert(key.clone(), (r, parse_obj(&text, &key)?));
        }
        for (key, (r, row)) in &self.facts {
            if key.starts_with(&prefix) && row.get(col).and_then(Value::as_str) == Some(value) {
                out.insert(key.clone(), (r.clone(), row.clone()));
            }
        }
        let mut v: Vec<_> = out
            .into_iter()
            .map(|(k, (r, row))| (id_of(&k), r, row))
            .collect();
        v.sort_by(|a, b| a.1.cmp(&b.1));
        Ok(v)
    }

    fn mark(&mut self, key: &str, code: &str, id: &Value) {
        if self.changed_keys.insert(key.to_owned()) {
            self.changed.push(Changed {
                key: key.to_owned(),
                code: code.to_owned(),
                id: id.clone(),
            });
        }
    }

    fn has_version_on(&self, key: &str, rev: &str) -> rusqlite::Result<bool> {
        if self
            .versions
            .iter()
            .any(|(k, _, b)| k == key && b.as_deref() == Some(rev))
        {
            return Ok(true);
        }
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_versions WHERE project_id = ?1 AND unit_key = ?2 AND base = ?3)",
            params![self.project, key, rev],
            |r| r.get(0),
        )
    }

    /// §6.3 `merge_raw`，冲突按到达方向判定（§6.4）。
    pub fn merge(&mut self, op: &Op) -> rusqlite::Result<()> {
        let key = unit_key(&op.t, &op.id).map_err(protocol)?;
        match &op.kind {
            OpKind::L { r, b, cr, body } => {
                let mirror = match body {
                    Body::Mirror(m) => Some(m),
                    Body::Deleted => None,
                    Body::External { .. } => {
                        return Err(internal("SYNC_APPLY_EXTERNAL", key));
                    }
                };
                let text = mirror.map(mirror_text).transpose()?;
                let rev = r.to_string();
                let base = b.map(|b| b.to_string());
                self.versions.push((key.clone(), rev.clone(), base.clone()));
                let new = Head {
                    rev: rev.clone(),
                    base: base.clone(),
                    cr: cr.map(|c| c.to_string()),
                    deleted: mirror.is_none(),
                    mirror_json: text.clone(),
                    o_ref: None,
                };
                match self.head(&key)? {
                    None => {
                        self.heads.insert(key.clone(), new);
                        self.mark(&key, &op.t, &op.id);
                    }
                    Some(h) if rev > h.rev => {
                        // newer_arrived：x 不是在 h 上改的，且内容不同 → h 被覆盖。
                        if base.as_deref() != Some(h.rev.as_str()) && text != h.mirror_json {
                            self.conflict(&key, &h.rev, &rev, h.mirror_json.clone())?;
                        }
                        self.heads.insert(key.clone(), new);
                        self.mark(&key, &op.t, &op.id);
                    }
                    Some(h) if rev < h.rev => {
                        // older_arrived：没有任何已知版本是在 x 上改的 → x 被覆盖。
                        if text != h.mirror_json && !self.has_version_on(&key, &rev)? {
                            self.conflict(&key, &rev, &h.rev, text.clone())?;
                        }
                        if op.t == "kb"
                            && let Some(m) = mirror
                        {
                            self.older_kb.push((op.id.clone(), m.clone()));
                        }
                    }
                    // 同一版本（重复交付）；内容不同只可能是摘要碰撞，保留先到的（§6.3）。
                    Some(_) => {}
                }
            }
            OpKind::M { m } => {
                let mut acts = self.acts(&key)?.unwrap_or_default();
                let mut grew = false;
                for (c, v) in m {
                    if acts.get(c).is_none_or(|old| larger(v, old)) {
                        acts.insert(c.clone(), v.clone());
                        grew = true;
                    }
                }
                if grew {
                    self.acts.insert(key.clone(), acts);
                    self.mark(&key, &op.t, &op.id);
                }
            }
            OpKind::A { r, row } => {
                let Row::Inline(a) = row else {
                    return Err(internal("SYNC_APPLY_EXTERNAL", key));
                };
                if self.fact(&key)?.is_none() {
                    self.facts.insert(key.clone(), (r.to_string(), a.clone()));
                    self.mark(&key, &op.t, &op.id);
                }
            }
        }
        if self.all_keys.insert(key.clone()) {
            self.all.push(Changed {
                key: key.clone(),
                code: op.t.clone(),
                id: op.id.clone(),
            });
        }
        self.known.push(key);
        Ok(())
    }

    fn conflict(
        &mut self,
        key: &str,
        lost: &str,
        won: &str,
        lost_json: Option<String>,
    ) -> rusqlite::Result<()> {
        let hlc = Rev::parse(lost).map_err(protocol)?.hlc.physical_ms();
        self.conflicts.push(Conflict {
            id: conflict_id(key, lost)?,
            key: key.to_owned(),
            lost_rev: lost.to_owned(),
            won_rev: won.to_owned(),
            lost_json,
            lost_hlc_ms: i64::try_from(hlc).unwrap_or(i64::MAX),
        });
        Ok(())
    }

    /// 把合并结果写进原始状态（调用方已经拿着 `sync_applying`）。
    pub fn write(&self, now_ms: i64) -> rusqlite::Result<()> {
        for (key, h) in &self.heads {
            write_head(self.conn, &self.project, key, h)?;
        }
        for (key, a) in &self.acts {
            self.conn.execute(
                "INSERT OR REPLACE INTO sync_acts (project_id, unit_key, mirror_json) VALUES (?1, ?2, ?3)",
                params![self.project, key, mirror_text(a)?],
            )?;
        }
        for (key, (r, row)) in &self.facts {
            self.conn.execute(
                "INSERT OR IGNORE INTO sync_rows (project_id, unit_key, r, row_json) VALUES (?1, ?2, ?3, ?4)",
                params![self.project, key, r, mirror_text(row)?],
            )?;
        }
        for (key, rev, base) in &self.versions {
            self.conn.execute(
                "INSERT OR IGNORE INTO sync_versions (project_id, unit_key, rev, base, seen_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![self.project, key, rev, base, now_ms],
            )?;
        }
        for c in &self.conflicts {
            self.conn.execute(
                "INSERT OR IGNORE INTO sync_conflicts
                   (id, project_id, unit_key, lost_rev, won_rev, lost_json, source, publishable, detected_at_ms, lost_hlc_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'MERGE', 1, ?7, ?8)",
                params![c.id, self.project, c.key, c.lost_rev, c.won_rev, c.lost_json, now_ms, c.lost_hlc_ms],
            )?;
        }
        for key in &self.known {
            self.conn.execute(
                "INSERT OR IGNORE INTO sync_known (project_id, unit_key) VALUES (?1, ?2)",
                [&self.project, key],
            )?;
        }
        Ok(())
    }
}

/// 单元键里的身份（`t|"id"` → `id`）。
pub(super) fn id_of(key: &str) -> String {
    key.split_once('|')
        .and_then(|(_, id)| serde_json::from_str::<Value>(id).ok())
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}
