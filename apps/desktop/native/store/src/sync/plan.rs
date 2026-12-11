//! flush 的计划与暂扣（§6.1.2；评审 R2-P1-01）。
//!
//! ```text
//! ① 计划：只读地算出本事务要发的每个单元——op、要写的原始状态、它依赖的单元（引用闭包与同行组）
//! ② 暂扣：内容取自本机当前行、而这个单元有不属于本连接本事务的标脏（外部直接改库，或以前暂扣留下的）→ 暂扣；
//!         依赖暂扣单元的单元一并暂扣（闭包目标与同行组，见 [`super::withhold`]）
//! ③ 落库：capture 只把没暂扣的写进原始状态与发件表
//! ```
//!
//! 「直接改库」不同步（ADR §2.1）。镜像取整行当前值，只要单元被外部改过，本机之后对它的写入、闭包对它的
//! 补发都会把外部修改一起带出去，所以按单元暂扣：它的本事务写入不发，留在 `sync_dirty` 里由
//! [`crate::sync::withheld`] 列出，等用户在设置页选「发布」或「按云端恢复」（TODO(WI-11)）。

use atm_sync_protocol::desk::ids::{Hlc, Rev};
use atm_sync_protocol::desk::record::{Body, Op, OpKind, Row};
use atm_sync_protocol::desk::units::{unit_digest, unit_key};
use atm_sync_protocol::jcs;
use rusqlite::{Connection, OptionalExtension};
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
    /// 有不属于本连接本事务的标脏，且内容取自本机当前行。
    pub tainted: bool,
    /// 事务开始时已在 `sync_known`：接收方已经有这个单元的某个版本，引用它不需要它同时到达。
    pub known: bool,
    /// 接收方应用它之前必须一起收到的单元（本事务计划里、不在 `sync_known` 的闭包目标与同行组）。
    pub deps: Vec<Slot>,
    /// 本连接本事务标过脏（不是闭包带进来的）。
    pub own: bool,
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
    pub scopes: HashSet<(String, String)>,
    /// 不属于本连接本事务的标脏：`(project, unit_type, unit_id)`。
    pub foreign: HashSet<(String, String, String)>,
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
        foreign: HashSet<(String, String, String)>,
    ) -> Self {
        Planner {
            conn,
            site,
            hlc,
            scopes,
            foreign,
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

    fn tainted(&self, project: &str, unit: &Unit, id: &Value) -> rusqlite::Result<bool> {
        Ok(self.foreign.contains(&(
            project.to_owned(),
            unit.code.to_owned(),
            jcs::to_string(id).map_err(protocol)?,
        )))
    }

    /// 本连接标脏的单元（按标脏顺序）：先各自算出 op，再按顺序放进计划、展开闭包。
    /// 本连接自己改过的单元以自己的版本为准，不被闭包的原样补发覆盖。
    pub fn run(
        &mut self,
        st: &mut TxState,
        dirty: &[(String, &'static Unit, Value)],
    ) -> rusqlite::Result<()> {
        let mut order = Vec::new();
        for (project, unit, id) in dirty {
            let slot = (project.clone(), unit_key(unit.code, id).map_err(protocol)?);
            if self.own.contains_key(&slot) {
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

    /// 把本连接标脏的单元放进计划（已经放过、或不发就什么都不做），再展开它的闭包。
    fn place(&mut self, slot: &Slot) -> rusqlite::Result<()> {
        if self.plan.items.contains_key(slot) {
            return Ok(());
        }
        let Some(Some(mut p)) = self.own.remove(slot) else {
            return Ok(());
        };
        p.own = true;
        self.insert(slot.clone(), p)
    }

    fn insert(&mut self, slot: Slot, p: Pending) -> rusqlite::Result<()> {
        self.plan.order.push(slot.clone());
        self.plan.items.insert(slot.clone(), p);
        self.closure(&slot)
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
            if let Some(dep) = self.ensure(&slot.0, target, &tid)? {
                let deps = &mut self.plan.items.get_mut(slot).expect("placed").deps;
                if !deps.contains(&dep) {
                    deps.push(dep);
                }
            }
        }
        Ok(())
    }

    /// 闭包目标：接收方没有它（不在 `sync_known`）就一起发，返回依赖边。
    fn ensure(
        &mut self,
        project: &str,
        code: &'static str,
        id: &Value,
    ) -> rusqlite::Result<Option<Slot>> {
        let slot = (project.to_owned(), unit_key(code, id).map_err(protocol)?);
        if let Some(p) = self.plan.items.get(&slot) {
            return Ok((!p.known).then_some(slot));
        }
        if let Some(Some(p)) = self.own.get(&slot) {
            // 本连接也改了它：已知的等它自己的顺序再放；接收方没有的现在就放，作为依赖。
            if p.known {
                return Ok(None);
            }
            self.place(&slot)?;
            return Ok(Some(slot));
        }
        if self.known(project, &slot.1)? {
            return Ok(None);
        }
        let unit = units::unit(code).ok_or_else(|| internal("SYNC_UNKNOWN_UNIT", code))?;
        match self.forward(project, unit, id, &slot.1)? {
            Some(p) => {
                self.insert(slot.clone(), p)?;
                Ok(Some(slot))
            }
            None => Ok(None),
        }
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
                    tainted: false,
                    known: false,
                    deps: Vec::new(),
                    own: false,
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
        let (b0, forced) = match st {
            Some(st) => {
                if !st.base.contains_key(&slot) {
                    let head = read_head(self.conn, project, key)?;
                    st.base.insert(slot.clone(), head);
                }
                (st.base[&slot].clone(), st.touched.contains(&slot))
            }
            // 从没同步过的闭包目标：没有头版本。
            None => (None, false),
        };
        let mirror = row.map(|r| r.mirror);
        let mv = mirror.clone().map(Value::Object);
        let dg = unit_digest(unit.code, id, mv.as_ref()).map_err(protocol)?;
        // 改了又改回原值：就当没改（头版本在重算前已恢复成事务开始时的样子）。
        if let Some(b0) = &b0
            && parse_rev(&b0.rev)?.digest == dg
            && !forced
        {
            return Ok(None);
        }
        let rev = Rev {
            hlc: self.hlc,
            site: self.site,
            digest: dg,
        };
        let base = b0.as_ref().map(|b| parse_rev(&b.rev)).transpose()?;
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
                    b: base,
                    cr,
                    body,
                },
                fw: false,
                extra: Map::new(),
            },
            effect: Effect::Head(head),
            tainted: self.tainted(project, unit, id)?,
            known: false,
            deps: Vec::new(),
            own: false,
            mirror,
        }))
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
            tainted: self.tainted(project, unit, id)?,
            known: false,
            deps: Vec::new(),
            own: false,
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
        let (r, a, effect, fw, tainted) = match stored {
            Some((r, a)) => (
                parse_rev(&r)?,
                serde_json::from_str::<Map<String, Value>>(&a)
                    .map_err(|e| internal("SYNC_STATE", format!("sync_rows {key}：{e}")))?,
                Effect::Keep,
                !own,
                false,
            ),
            None => {
                let a = Value::Object(row.mirror.clone());
                let r = Rev {
                    hlc: self.hlc,
                    site: self.site,
                    digest: unit_digest(unit.code, id, Some(&a)).map_err(protocol)?,
                };
                let effect = Effect::Fact(r.to_string(), text(&a)?);
                (
                    r,
                    row.mirror,
                    effect,
                    false,
                    self.tainted(project, unit, id)?,
                )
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
            tainted,
            known: false,
            deps: Vec::new(),
            own: false,
            mirror: Some(a),
        })
    }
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
fn larger(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (_, Value::Null) => !a.is_null(),
        (Value::Null, _) => false,
        (Value::String(x), Value::String(y)) => x > y,
        (Value::Number(x), Value::Number(y)) => x.as_f64() > y.as_f64(),
        _ => false,
    }
}
