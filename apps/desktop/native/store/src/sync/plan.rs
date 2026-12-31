//! flush 的计划（§6.1.2）：只读地算出本事务要发的每个单元——op 与要写的原始状态，展开引用闭包与同行组；
//! 由 [`super::capture`] 落库。

use atm_sync_protocol::desk::ids::{Hlc, Rev};
use atm_sync_protocol::desk::record::{Body, Op, OpKind, Row};
use atm_sync_protocol::desk::units::{unit_digest, unit_key};
use atm_sync_protocol::jcs;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

use super::state::{Head, TxState};
use super::units::{self, Current};
use super::{internal, protocol};
use crate::sync_schema::{Merge, Unit};

/// `(project, unit_key)`。
pub(crate) type Slot = (String, String);

/// 落库时要写的原始状态。
pub(crate) enum Effect {
    /// L：新的头版本（连同 `sync_versions` 一行）。
    Head(Head),
    /// M：`sync_acts` 的新值。
    Acts(String),
    /// A：新建的事实 `(r, row_json)`。
    Fact(String, String),
    /// 原样补发头版本（`fw`）或沿用已有的事实：不写原始状态。
    Keep,
}

/// 计划里的一个单元。
pub(crate) struct Pending {
    pub unit: &'static Unit,
    pub id: Value,
    pub op: Op,
    pub effect: Effect,
    /// 事务开始时已在 `sync_known`（本机发布过或收到过这个单元）：引用它不需要补发。
    pub known: bool,
    mirror: Option<Map<String, Value>>,
}

#[derive(Default)]
pub(crate) struct Plan {
    /// 第一次放进计划的顺序（决定发件记录里组的顺序）。
    pub order: Vec<Slot>,
    pub items: HashMap<Slot, Pending>,
}

pub(crate) struct Planner<'c> {
    pub conn: &'c Connection,
    pub site: u16,
    pub hlc: Hlc,
    /// 整个重发的项目（[`TxState::republish`]）。
    again: HashSet<String>,
    /// 见 [`TxState::adopted`]。
    adopted: bool,
    pub scopes: HashSet<(String, String)>,
    /// 本连接标脏的单元先各自算好（`None`：范围关着、改回原值、行不在），按需放进计划。
    own: HashMap<Slot, Option<Pending>>,
    pub plan: Plan,
}

impl<'c> Planner<'c> {
    pub fn new(
        conn: &'c Connection,
        site: u16,
        hlc: Hlc,
        scopes: HashSet<(String, String)>,
        st: &TxState,
    ) -> Self {
        Planner {
            conn,
            site,
            hlc,
            again: st.republish.clone(),
            adopted: st.adopted,
            scopes,
            own: HashMap::new(),
            plan: Plan::default(),
        }
    }

    fn open(&self, project: &str, scope: &str) -> bool {
        self.scopes
            .contains(&(project.to_owned(), scope.to_owned()))
    }

    fn known(&self, project: &str, key: &str) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_known WHERE project_id = ?1 AND unit_key = ?2)",
            [project, key],
            |r| r.get(0),
        )
    }

    /// 本连接标脏的单元（按标脏顺序）：先各自算出 op，再按顺序放进计划、展开闭包。
    /// 本连接自己改过的单元以自己的版本为准，不被闭包的原样补发覆盖。
    pub fn run(
        &mut self,
        st: &mut TxState,
        dirty: &[(String, &'static Unit, Value)],
    ) -> rusqlite::Result<()> {
        let mut order = Vec::new();
        let injected: HashSet<Slot> = st
            .inject
            .iter()
            .map(|i| {
                Ok((
                    i.project.clone(),
                    unit_key(i.code, &i.id).map_err(protocol)?,
                ))
            })
            .collect::<rusqlite::Result<_>>()?;
        for (project, unit, id) in dirty {
            let slot = (project.clone(), unit_key(unit.code, id).map_err(protocol)?);
            if self.own.contains_key(&slot) || injected.contains(&slot) {
                continue;
            }
            let p = self.capture(st, project, unit, id)?;
            self.own.insert(slot.clone(), p);
            order.push(slot);
        }
        for slot in order {
            self.place(&slot)?;
        }
        Ok(())
    }

    /// 直接发出的 L 版本（[`TxState::inject`]，改号）：镜像与 base 由写入方给出，不读业务行。
    pub fn inject(&mut self, st: &mut TxState) -> rusqlite::Result<()> {
        for inj in st.inject.clone() {
            let unit =
                units::unit(inj.code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", inj.code))?;
            let key = unit_key(unit.code, &inj.id).map_err(protocol)?;
            let slot = (inj.project.clone(), key.clone());
            if self.plan.items.contains_key(&slot) {
                continue;
            }
            let scope = match inj.mirror.get("scope").and_then(Value::as_str) {
                Some("REVIEW_AUDIT") => "base".to_owned(),
                _ => units::static_scope(unit),
            };
            if !self.open(&inj.project, &scope) {
                continue;
            }
            if !st.base.contains_key(&slot) {
                let head = read_head(self.conn, &inj.project, &key)?;
                st.base.insert(slot.clone(), head);
            }
            let mv = Value::Object(inj.mirror.clone());
            let rev = Rev {
                hlc: self.hlc,
                site: self.site,
                digest: unit_digest(unit.code, &inj.id, Some(&mv)).map_err(protocol)?,
            };
            let base = parse_rev(&inj.base)?;
            let cr = inj.cr.as_deref().map(parse_rev).transpose()?;
            let head = Head {
                rev: rev.to_string(),
                base: Some(inj.base.clone()),
                cr: inj.cr.clone(),
                deleted: false,
                mirror_json: Some(text(&mv)?),
                o_ref: None,
            };
            let p = Pending {
                unit,
                id: inj.id.clone(),
                op: Op {
                    t: unit.code.to_owned(),
                    id: inj.id.clone(),
                    kind: OpKind::L {
                        r: rev,
                        b: Some(base),
                        cr,
                        body: Body::Mirror(inj.mirror.clone()),
                    },
                    fw: false,
                    extra: Map::new(),
                },
                effect: Effect::Head(head),
                known: false,
                mirror: Some(inj.mirror),
            };
            self.insert(slot, p)?;
            for op in inj.forwards {
                let Some(u) = units::unit(&op.t) else {
                    continue;
                };
                let slot = (
                    inj.project.clone(),
                    unit_key(u.code, &op.id).map_err(protocol)?,
                );
                if self.plan.items.contains_key(&slot) {
                    continue;
                }
                let mirror = match &op.kind {
                    OpKind::L {
                        body: Body::Mirror(m),
                        ..
                    } => Some(m.clone()),
                    OpKind::A {
                        row: Row::Inline(a),
                        ..
                    } => Some(a.clone()),
                    _ => None,
                };
                let id = op.id.clone();
                self.insert(
                    slot,
                    Pending {
                        unit: u,
                        id,
                        op: Op { fw: true, ..op },
                        effect: Effect::Keep,
                        known: false,
                        mirror,
                    },
                )?;
            }
        }
        Ok(())
    }

    /// 必须原样补发的单元（[`TxState::force`]，改号的同行单元）：有头版本或事实就带 `fw` 发出，不论接收方是否
    /// 应该已有。
    pub fn force(&mut self, st: &TxState) -> rusqlite::Result<()> {
        for (project, code, id) in &st.force {
            let unit = units::unit(code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", *code))?;
            let key = unit_key(unit.code, id).map_err(protocol)?;
            let slot = (project.clone(), key.clone());
            if self.plan.items.contains_key(&slot) {
                continue;
            }
            if let Some(mut p) = self.forward(project, unit, id, &key)? {
                p.op.fw = true;
                p.effect = Effect::Keep;
                self.insert(slot, p)?;
            }
        }
        Ok(())
    }

    /// 把本连接标脏的单元放进计划（已经放过、或不发就什么都不做），再展开它的闭包。
    fn place(&mut self, slot: &Slot) -> rusqlite::Result<()> {
        if self.plan.items.contains_key(slot) {
            return Ok(());
        }
        let Some(Some(p)) = self.own.remove(slot) else {
            return Ok(());
        };
        self.insert(slot.clone(), p)
    }

    fn insert(&mut self, slot: Slot, p: Pending) -> rusqlite::Result<()> {
        self.plan.items.insert(slot.clone(), p);
        self.closure(&slot)?;
        // 被引用的排在前面：太大要拆成几条记录时（`records::split`），后面的只等前面的，不会两条互相等。
        self.plan.order.push(slot);
        Ok(())
    }

    /// 引用闭包与同行组（§4）。
    fn closure(&mut self, slot: &Slot) -> rusqlite::Result<()> {
        let targets = {
            let p = &self.plan.items[slot];
            let mut t = p
                .mirror
                .as_ref()
                .map(|m| units::references(p.unit.code, &p.id, m))
                .unwrap_or_default();
            // 同一业务行的另一组从没发过时一起发出（接收方新建行要两组；编号单元与事实同事务，§4）。
            t.extend(
                units::companions(p.unit.code)
                    .iter()
                    .map(|c| (*c, p.id.clone())),
            );
            t
        };
        for (target, tid) in targets {
            self.ensure(&slot.0, target, &tid)?;
        }
        Ok(())
    }

    /// 闭包目标：不在 `sync_known` 就一起发。
    fn ensure(&mut self, project: &str, code: &'static str, id: &Value) -> rusqlite::Result<()> {
        let slot = (project.to_owned(), unit_key(code, id).map_err(protocol)?);
        if self.plan.items.contains_key(&slot) {
            return Ok(());
        }
        if let Some(Some(p)) = self.own.get(&slot) {
            // 本连接也改了它：已知的等它自己的顺序再放，不在 sync_known 的现在就放。
            if !p.known {
                self.place(&slot)?;
            }
            return Ok(());
        }
        if self.known(project, &slot.1)? {
            return Ok(());
        }
        let unit = units::unit(code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", code))?;
        if let Some(p) = self.forward(project, unit, id, &slot.1)? {
            self.insert(slot, p)?;
        }
        Ok(())
    }

    /// 不在 `sync_known` 的闭包目标：有头版本（或事实）就原样补发、带 `fw: 1`（§6.1.4），从没同步过的就是
    /// 本机的新版本；行不在（悬空引用）或范围关着（守卫④）就不发。
    fn forward(
        &mut self,
        project: &str,
        unit: &'static Unit,
        id: &Value,
        key: &str,
    ) -> rusqlite::Result<Option<Pending>> {
        let row = units::read_row(self.conn, unit, project, id, Some(self.site))?;
        match unit.merge {
            Merge::L => {
                let Some(head) = read_head(self.conn, project, key)? else {
                    return match row {
                        Some(_) => self.capture_with(None, project, unit, id, row),
                        None => Ok(None),
                    };
                };
                let scope = row
                    .as_ref()
                    .map_or_else(|| units::static_scope(unit), |r| r.scope.clone());
                if !self.open(project, &scope) {
                    return Ok(None);
                }
                let body = match &head.mirror_json {
                    Some(m) if !head.deleted => {
                        Body::Mirror(serde_json::from_str(m).map_err(|e| {
                            internal("SYNC_STATE", format!("sync_heads {key}：{e}"))
                        })?)
                    }
                    _ => Body::Deleted,
                };
                let mirror = match &body {
                    Body::Mirror(m) => Some(m.clone()),
                    _ => None,
                };
                Ok(Some(Pending {
                    unit,
                    id: id.clone(),
                    op: Op {
                        t: unit.code.to_owned(),
                        id: id.clone(),
                        kind: OpKind::L {
                            r: parse_rev(&head.rev)?,
                            b: head.base.as_deref().map(parse_rev).transpose()?,
                            cr: head.cr.as_deref().map(parse_rev).transpose()?,
                            body,
                        },
                        fw: true,
                        extra: Map::new(),
                    },
                    effect: Effect::Keep,
                    known: false,
                    mirror,
                }))
            }
            Merge::A => {
                let Some(row) = row else { return Ok(None) };
                if !self.open(project, &row.scope) {
                    return Ok(None);
                }
                self.capture_a(project, unit, id, key, row, false).map(Some)
            }
            // M 单元（wia）不是任何引用的目标。
            Merge::M | Merge::Event => Ok(None),
        }
    }

    /// 一个单元按本机当前行生成的 op（本连接标脏的单元，或从没同步过的闭包目标）。
    fn capture(
        &mut self,
        st: &mut TxState,
        project: &str,
        unit: &'static Unit,
        id: &Value,
    ) -> rusqlite::Result<Option<Pending>> {
        let row = units::read_row(self.conn, unit, project, id, Some(self.site))?;
        self.capture_with(Some(st), project, unit, id, row)
    }

    fn capture_with(
        &mut self,
        st: Option<&mut TxState>,
        project: &str,
        unit: &'static Unit,
        id: &Value,
        row: Option<Current>,
    ) -> rusqlite::Result<Option<Pending>> {
        let key = unit_key(unit.code, id).map_err(protocol)?;
        // 守卫④：范围在 flush 时已经关了的单元不进发件表（触发器只在标脏那一刻看范围）。
        let scope = row
            .as_ref()
            .map_or_else(|| units::static_scope(unit), |r| r.scope.clone());
        if !self.open(project, &scope) {
            return Ok(None);
        }
        let p = match unit.merge {
            Merge::L => self.capture_l(st, project, unit, id, &key, row)?,
            Merge::M => self.capture_m(st, project, unit, id, &key, row)?,
            Merge::A => match row {
                Some(row) => Some(self.capture_a(project, unit, id, &key, row, true)?),
                None => None,
            },
            Merge::Event => None,
        };
        let Some(mut p) = p else { return Ok(None) };
        p.known = self.known(project, &key)?;
        Ok(Some(p))
    }

    fn capture_l(
        &mut self,
        st: Option<&mut TxState>,
        project: &str,
        unit: &'static Unit,
        id: &Value,
        key: &str,
        row: Option<Current>,
    ) -> rusqlite::Result<Option<Pending>> {
        let slot = (project.to_owned(), key.to_owned());
        let again = self.again.contains(project);
        let (b0, forced, at) = match st {
            Some(st) => {
                if !st.base.contains_key(&slot) {
                    let head = read_head(self.conn, project, key)?;
                    st.base.insert(slot.clone(), head);
                }
                let at = st.at.get(&slot).copied();
                (st.base[&slot].clone(), st.touched.contains(&slot), at)
            }
            // 从没同步过的闭包目标：没有头版本。
            None => (None, false, None),
        };
        let mirror = row.map(|r| r.mirror);
        // 墓碑只有关系边与搁置有（§4）：别的 L 单元标了脏、行却被外部工具删掉了，没有内容可发。
        if mirror.is_none() && !unit.delete {
            return Ok(None);
        }
        let mv = mirror.clone().map(Value::Object);
        let dg = unit_digest(unit.code, id, mv.as_ref()).map_err(protocol)?;
        // 改了又改回原值：就当没改（头版本在重算前已恢复成事务开始时的样子）。整个重发时按原来的版本发。
        if let Some(b0) = &b0
            && !forced
            && (parse_rev(&b0.rev)?.digest == dg || lease_only(unit.code, b0, mirror.as_ref()))
        {
            return if again {
                as_it_was(unit, id, key, b0).map(Some)
            } else {
                Ok(None)
            };
        }
        let old = b0.as_ref().map(|b| parse_rev(&b.rev)).transpose()?;
        // 搁置里不是「此刻有人做的」：程序自己搁置、拿回来的，和以前就没了、现在才说的。
        let late = again || self.adopted;
        let quiet = unit.code == "shf"
            && mirror.as_ref().map_or(late, |m| {
                m.get("source").and_then(Value::as_str) == Some("AUTO")
            });
        let rev = Rev {
            hlc: match (at, old) {
                (Some(at), _) => at,
                _ if quiet => self.after_news(project, id, old.map(|r| r.hlc))?,
                _ if late && unit.code == "shf" || again && old.is_some() => {
                    self.edited(project, unit, id, old.map(|r| r.hlc))?
                }
                _ => self.hlc,
            },
            site: self.site,
            digest: dg,
        };
        let base = old;
        let cr = match b0.as_ref().and_then(|b| b.cr.as_deref()) {
            Some(cr) => Some(parse_rev(cr)?),
            None => units::numbered(unit.code).then_some(rev),
        };
        let head = Head {
            rev: rev.to_string(),
            base: base.map(|b| b.to_string()),
            cr: cr.map(|c| c.to_string()),
            deleted: mv.is_none(),
            mirror_json: mv.as_ref().map(text).transpose()?,
            o_ref: None,
        };
        let body = match &mirror {
            Some(m) => Body::Mirror(m.clone()),
            None => Body::Deleted,
        };
        Ok(Some(Pending {
            unit,
            id: id.clone(),
            op: Op {
                t: unit.code.to_owned(),
                id: id.clone(),
                kind: OpKind::L {
                    r: rev,
                    b: base.filter(|_| !again),
                    cr,
                    body,
                },
                fw: false,
                extra: Map::new(),
            },
            effect: Effect::Head(head),
            known: false,
            mirror,
        }))
    }

    /// 不是此刻有人做的搁置，算在本机知道的最后一次动静（这条线上的修改、进展、上一次搁置）之后一格，不算现在：
    /// 另一台有本机还不知道的动静时，那边的更新，这边不该压过它。从没发布过的没有可比的，用现在。
    fn after_news(&self, project: &str, id: &Value, old: Option<Hlc>) -> rusqlite::Result<Hlc> {
        let news: Option<String> = self.conn.query_row(
            "WITH RECURSIVE line(id) AS (
               SELECT ?2 UNION SELECT w.id FROM line JOIN work_items w ON w.project_id = ?1 AND w.parent_id = line.id)
             SELECT max(at) FROM (
               SELECT substr(h.rev, 1, 16) AS at FROM line JOIN sync_heads h ON h.project_id = ?1
                  AND h.unit_key IN ('wic|' || json_quote(line.id), 'wis|' || json_quote(line.id))
               UNION ALL
               SELECT substr(r.r, 1, 16) FROM line
                 JOIN progress_updates p ON p.project_id = ?1 AND p.work_item_id = line.id
                 JOIN sync_rows r ON r.project_id = ?1 AND r.unit_key = 'pu|' || json_quote(p.id))",
            params![project, id.as_str()],
            |r| r.get(0),
        )?;
        let news = news
            .as_deref()
            .map(Hlc::parse)
            .transpose()
            .map_err(protocol)?;
        Ok(news
            .max(old)
            .map_or(self.hlc, |h| Hlc(h.0 + 1).min(self.hlc)))
    }

    /// 整个重发时，退出期间改过的条目的版本时间：行上最后修改的时间，两边都改过时才分得出谁更新；一定晚于原来的
    /// 版本、不晚于现在。行上没有修改时间的（关系边、项目名、知识）用现在。
    fn edited(
        &self,
        project: &str,
        unit: &Unit,
        id: &Value,
        old: Option<Hlc>,
    ) -> rusqlite::Result<Hlc> {
        const STAMPED: [&str; 6] = [
            "objectives",
            "milestones",
            "work_items",
            "checklist_items",
            "blockers",
            "records",
        ];
        let (time, key) = match unit.table {
            "work_item_shelf" => ("at", "work_item_id"),
            t if STAMPED.contains(&t) => ("updated_at", "id"),
            _ => return Ok(self.hlc),
        };
        let written: Option<String> = self
            .conn
            .query_row(
                &format!(
                    "SELECT {time} FROM {} WHERE project_id = ?1 AND {key} = ?2",
                    unit.table
                ),
                [project, id.as_str().unwrap_or_default()],
                |r| r.get(0),
            )
            .optional()?;
        let at = self.at(written.as_deref())?;
        Ok(at.max(Hlc(old.map_or(0, |h| h.0 + 1))).min(self.hlc))
    }

    /// 行上记着的时间对应的版本时间，不晚于现在；没有或认不出是现在。
    fn at(&self, written: Option<&str>) -> rusqlite::Result<Hlc> {
        let ms: Option<i64> = self.conn.query_row(
            "SELECT CAST(round((julianday(?1) - 2440587.5) * 86400000.0) AS INTEGER)",
            [written],
            |r| r.get(0),
        )?;
        Ok(ms
            .and_then(|ms| u64::try_from(ms).ok()?.checked_mul(1 << 16))
            .map_or(self.hlc, |at| Hlc(at).min(self.hlc)))
    }

    /// M 单元（§6.1.2「M」）：op 是本行最终的非空复制列；`sync_acts` = 事务开始前的值与它逐列取最大。
    fn capture_m(
        &mut self,
        st: Option<&mut TxState>,
        project: &str,
        unit: &'static Unit,
        id: &Value,
        key: &str,
        row: Option<Current>,
    ) -> rusqlite::Result<Option<Pending>> {
        let (Some(row), Some(st)) = (row, st) else {
            return Ok(None);
        };
        let m: Map<String, Value> = row
            .mirror
            .into_iter()
            .filter(|(_, v)| !v.is_null())
            .collect();
        let slot = (project.to_owned(), key.to_owned());
        if !st.acts_base.contains_key(&slot) {
            let before: Option<String> = self
                .conn
                .query_row(
                    "SELECT mirror_json FROM sync_acts WHERE project_id = ?1 AND unit_key = ?2",
                    [project, key],
                    |r| r.get(0),
                )
                .optional()?;
            st.acts_base.insert(slot.clone(), before);
        }
        let mut acts: Map<String, Value> = match &st.acts_base[&slot] {
            Some(s) => serde_json::from_str(s)
                .map_err(|e| internal("SYNC_STATE", format!("sync_acts {key}：{e}")))?,
            None => Map::new(),
        };
        for (k, v) in &m {
            if acts.get(k).is_none_or(|old| larger(v, old)) {
                acts.insert(k.clone(), v.clone());
            }
        }
        Ok(Some(Pending {
            unit,
            id: id.clone(),
            op: Op {
                t: unit.code.to_owned(),
                id: id.clone(),
                kind: OpKind::M { m },
                fw: false,
                extra: Map::new(),
            },
            effect: Effect::Acts(text(&Value::Object(acts))?),
            known: false,
            mirror: None,
        }))
    }

    /// A 单元的事实：已在 `sync_rows` 里就原样沿用（创建它的 rev 不变；作为闭包目标时带 `fw`），否则按本事务的
    /// hlc 新建。
    fn capture_a(
        &mut self,
        project: &str,
        unit: &'static Unit,
        id: &Value,
        key: &str,
        row: Current,
        own: bool,
    ) -> rusqlite::Result<Pending> {
        let stored: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT r, row_json FROM sync_rows WHERE project_id = ?1 AND unit_key = ?2",
                [project, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (r, a, effect, fw) = match stored {
            Some((r, a)) => (
                parse_rev(&r)?,
                serde_json::from_str::<Map<String, Value>>(&a)
                    .map_err(|e| internal("SYNC_STATE", format!("sync_rows {key}：{e}")))?,
                Effect::Keep,
                !own,
            ),
            None => {
                // 退出期间记的进展，重发时按记下的时间：不是刚有的动静。
                let hlc = match row.mirror.get("created_at").and_then(Value::as_str) {
                    Some(at) if unit.code == "pu" && self.again.contains(project) => {
                        self.at(Some(at))?
                    }
                    _ => self.hlc,
                };
                let a = Value::Object(row.mirror.clone());
                let r = Rev {
                    hlc,
                    site: self.site,
                    digest: unit_digest(unit.code, id, Some(&a)).map_err(protocol)?,
                };
                let effect = Effect::Fact(r.to_string(), text(&a)?);
                (r, row.mirror, effect, false)
            }
        };
        Ok(Pending {
            unit,
            id: id.clone(),
            op: Op {
                t: unit.code.to_owned(),
                id: id.clone(),
                kind: OpKind::A {
                    r,
                    row: Row::Inline(a.clone()),
                },
                fw,
                extra: Map::new(),
            },
            effect,
            known: false,
            mirror: Some(a),
        })
    }
}

/// 头版本原样再发一次（整个重发项目时没改过的单元）：版本号不变，合并时谁新谁旧仍按当初修改的时间。
fn as_it_was(unit: &'static Unit, id: &Value, key: &str, head: &Head) -> rusqlite::Result<Pending> {
    let mirror: Option<Map<String, Value>> = match head.mirror_json.as_deref() {
        Some(m) if !head.deleted => Some(
            serde_json::from_str(m)
                .map_err(|e| internal("SYNC_STATE", format!("sync_heads {key}：{e}")))?,
        ),
        _ => None,
    };
    Ok(Pending {
        unit,
        id: id.clone(),
        op: Op {
            t: unit.code.to_owned(),
            id: id.clone(),
            kind: OpKind::L {
                r: parse_rev(&head.rev)?,
                b: None,
                cr: head.cr.as_deref().map(parse_rev).transpose()?,
                body: mirror.clone().map_or(Body::Deleted, Body::Mirror),
            },
            fw: true,
            extra: Map::new(),
        },
        effect: Effect::Keep,
        known: false,
        mirror,
    })
}

/// 只续租、不改状态的列（评审 min-r1 R1-1）。
const LEASE_ONLY: &[&str] = &["claim_lease_until"];

/// `wis` 相对事务开始时的头版本只改了租约（纯续租）：不发新版本。续租是本机持有领取的心跳，不是状态的变化；
/// 发出去的话，离线期间的一次读取会让旧状态拿到更新的版本，覆盖另一台电脑上已经做完的任务（R1-1）。新租约
/// 随下一次真正改状态组时一起带出去。
fn lease_only(code: &str, head: &Head, mirror: Option<&Map<String, Value>>) -> bool {
    if code != "wis" {
        return false;
    }
    let (Some(text), Some(now)) = (head.mirror_json.as_deref(), mirror) else {
        return false;
    };
    let Ok(mut before) = serde_json::from_str::<Map<String, Value>>(text) else {
        return false;
    };
    let mut now = now.clone();
    for c in LEASE_ONLY {
        before.remove(*c);
        now.remove(*c);
    }
    // 按 JCS 文本比较：库里的 REAL 与头版本里解析出的整数在 JCS 里写法相同。
    let canon = |m: Map<String, Value>| jcs::to_string(&Value::Object(m)).ok();
    matches!((canon(before), canon(now)), (Some(a), Some(b)) if a == b)
}

pub(crate) fn read_head(
    conn: &Connection,
    project: &str,
    key: &str,
) -> rusqlite::Result<Option<Head>> {
    conn.query_row(
        "SELECT rev, base, cr, deleted, mirror_json, o_ref FROM sync_heads WHERE project_id = ?1 AND unit_key = ?2",
        [project, key],
        |r| {
            Ok(Head {
                rev: r.get(0)?,
                base: r.get(1)?,
                cr: r.get(2)?,
                deleted: r.get(3)?,
                mirror_json: r.get(4)?,
                o_ref: r.get(5)?,
            })
        },
    )
    .optional()
}

fn parse_rev(s: &str) -> rusqlite::Result<Rev> {
    Rev::parse(s).map_err(protocol)
}

pub(crate) fn text(v: &Value) -> rusqlite::Result<String> {
    jcs::to_string(v).map_err(protocol)
}

/// 字符串按字典序，数字按数值，NULL 最小（§4「M」）。
pub(crate) fn larger(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (_, Value::Null) => !a.is_null(),
        (Value::Null, _) => false,
        (Value::String(x), Value::String(y)) => x > y,
        (Value::Number(x), Value::Number(y)) => x.as_f64() > y.as_f64(),
        _ => false,
    }
}
