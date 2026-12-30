//! 名册 `<D>/roster`（§5.3）与协议等级的协商（§6.17）：可变、单片、严格 CAS。
//!
//! 这里只有纯函数：读到名册后先 [`reconcile`]，再在它的结果上 [`join`] 或 [`require_level`]。名册有变化就
//! 由连接器按读到时的修订号 CAS 写回；409 就重读，从 `reconcile` 重算，不复用冲突前的名册。

use serde_json::{Map, Value, json};

use crate::Result;
use crate::desk::ids::{Inc, check_site};
use crate::desk::keys::is_desk_device_id;
use crate::desk::limits::{MACHINE_NAME_MAX, MAX_SITE, MUTABLE_MAX_PLAINTEXT, ROSTER_MAX_ENTRIES};
use crate::desk::wire::{Obj, bad, compact, with_rest};
use crate::error::{SyncError, SyncErrorCode as C};

/// 协议等级的范围 `[min, max]`，`1 ≤ min ≤ max`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub min: u32,
    pub max: u32,
}

impl Range {
    pub fn new(min: u32, max: u32) -> Result<Range> {
        if 1 <= min && min <= max {
            Ok(Range { min, max })
        } else {
            Err(bad("等级范围"))
        }
    }

    pub fn contains(self, level: u32) -> bool {
        self.min <= level && level <= self.max
    }

    fn intersects(self, other: Range) -> bool {
        self.min <= other.max && other.min <= self.max
    }
}

/// 名册里的一台机器。
#[derive(Debug, Clone, PartialEq)]
pub struct SiteEntry {
    pub site: u16,
    /// `pc-` + 12 hex。
    pub dev: String,
    /// 1～32 个字符，同一名册里不区分大小写唯一。
    pub name: String,
    /// 生效的支持范围（线上的 `min`、`max`）。
    pub range: Range,
    pub app: String,
    /// 当前进程的化身。
    pub inc: Inc,
    pub joined: String,
    pub revoked: Option<String>,
    /// 程序已经改成这个范围、但还没生效（§6.17）。
    pub want: Option<Range>,
    /// `want` 对象里同版本不认识的字段；`want` 撤回或生效时一起去掉。
    pub want_extra: Map<String, Value>,
    pub extra: Map<String, Value>,
}

impl SiteEntry {
    pub fn is_active(&self) -> bool {
        self.revoked.is_none()
    }

    /// 协商用的范围 `E_i`：有 `want` 用它，否则用生效范围。
    pub fn negotiating(&self) -> Range {
        self.want.unwrap_or(self.range)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Roster {
    pub level: u32,
    /// 只增；新机器取 `site = next_site`。
    pub next_site: u32,
    pub sites: Vec<SiteEntry>,
    pub extra: Map<String, Value>,
}

fn range_of(o: &mut Obj<'_>) -> Result<Range> {
    let min = u32::try_from(o.uint("min")?).map_err(|_| bad("min"))?;
    let max = u32::try_from(o.uint("max")?).map_err(|_| bad("max"))?;
    Range::new(min, max)
}

fn timestamp(s: &str) -> bool {
    (1..=64).contains(&s.len())
}

fn name_key(name: &str) -> String {
    name.to_lowercase()
}

fn name_ok(name: &str) -> bool {
    let len = crate::encoding::js_len(name);
    (1..=MACHINE_NAME_MAX).contains(&len) && name.trim() == name
}

impl SiteEntry {
    fn parse(value: &Value) -> Result<SiteEntry> {
        let mut o = Obj::of(value, "roster.sites[]")?;
        let site = check_site(o.uint("site")?)?;
        let dev = o.pat("dev", is_desk_device_id)?;
        let name = o.pat("name", name_ok)?;
        let range = range_of(&mut o)?;
        let app = o.text("app", 0, 32)?;
        let inc = Inc::parse(o.str("inc")?)?;
        let joined = o.pat("joined", timestamp)?;
        let revoked = match o.opt("revoked") {
            None => None,
            Some(v) => Some(
                v.as_str()
                    .filter(|s| timestamp(s))
                    .ok_or_else(|| bad("revoked"))?
                    .to_owned(),
            ),
        };
        let (want, want_extra) = match o.opt("want") {
            None => (None, Map::new()),
            Some(v) => {
                let mut wo = Obj::of(v, "want")?;
                (Some(range_of(&mut wo)?), wo.rest())
            }
        };
        Ok(SiteEntry {
            site,
            dev,
            name,
            range,
            app,
            inc,
            joined,
            revoked,
            want,
            want_extra,
            extra: o.rest(),
        })
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("site".into(), json!(self.site));
        m.insert("dev".into(), json!(self.dev));
        m.insert("name".into(), json!(self.name));
        m.insert("min".into(), json!(self.range.min));
        m.insert("max".into(), json!(self.range.max));
        m.insert("app".into(), json!(self.app));
        m.insert("inc".into(), json!(self.inc.to_string()));
        m.insert("joined".into(), json!(self.joined));
        if let Some(r) = &self.revoked {
            m.insert("revoked".into(), json!(r));
        }
        if let Some(w) = self.want {
            let mut wm = Map::new();
            wm.insert("min".into(), json!(w.min));
            wm.insert("max".into(), json!(w.max));
            m.insert("want".into(), with_rest(wm, &self.want_extra));
        }
        with_rest(m, &self.extra)
    }
}

impl Roster {
    /// 新空间的名册：建空间的机器是 S0，等级就是它的程序支持范围里最低的那个。
    pub fn create(first: JoinRequest) -> Result<(Roster, u16)> {
        Self::create_at(first, 0, 0)
    }

    /// 退出过的机器再建一个空间（ADR-021）：沿用它自己的机器号 `site`，`used` 以下的号不发给新来的机器——它们在
    /// 上一个空间里可能属于别的电脑，本机的数据里还有那些段的编号。
    pub fn create_at(first: JoinRequest, site: u16, used: u32) -> Result<(Roster, u16)> {
        let empty = Roster {
            level: first.program.min,
            next_site: used,
            sites: Vec::new(),
            extra: Map::new(),
        };
        match join_at(&empty, first, Some(site))? {
            JoinOutcome::Joined { roster, site } => Ok((roster, site)),
            _ => Err(bad("roster")),
        }
    }

    /// 解析（不认识的 `v` 先用 `wire::version` 分流）。结构核对：机器号唯一且小于 `nextSite`、条目数、
    /// 名字（含已撤销的）不区分大小写唯一、未撤销机器的设备 ID 唯一。
    pub fn parse(value: &Value) -> Result<Roster> {
        let mut o = Obj::doc(value, "roster")?;
        let level = u32::try_from(o.uint("level")?).map_err(|_| bad("level"))?;
        let next_site = u32::try_from(o.uint("nextSite")?).map_err(|_| bad("nextSite"))?;
        let sites = o
            .array("sites")?
            .iter()
            .map(SiteEntry::parse)
            .collect::<Result<Vec<_>>>()?;
        let roster = Roster {
            level,
            next_site,
            sites,
            extra: o.rest(),
        };
        roster.check()?;
        Ok(roster)
    }

    fn check(&self) -> Result<()> {
        if self.level < 1
            || self.next_site > u32::from(MAX_SITE) + 1
            || self.sites.len() > ROSTER_MAX_ENTRIES
        {
            return Err(bad("roster"));
        }
        for (i, a) in self.sites.iter().enumerate() {
            if u32::from(a.site) >= self.next_site {
                return Err(bad("roster: site ≥ nextSite"));
            }
            for b in &self.sites[i + 1..] {
                let same_dev = a.is_active() && b.is_active() && a.dev == b.dev;
                if a.site == b.site || same_dev || name_key(&a.name) == name_key(&b.name) {
                    return Err(bad("roster: 重复的机器"));
                }
            }
        }
        Ok(())
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("v".into(), json!(1));
        m.insert("k".into(), json!("roster"));
        m.insert("level".into(), json!(self.level));
        m.insert("nextSite".into(), json!(self.next_site));
        m.insert(
            "sites".into(),
            Value::Array(self.sites.iter().map(SiteEntry::to_json).collect()),
        );
        with_rest(m, &self.extra)
    }

    /// 明文（紧凑 JSON），超过 `MUTABLE_MAX_PLAINTEXT` 是 OBJECT_TOO_LARGE。
    pub fn to_plaintext(&self) -> Result<Vec<u8>> {
        let bytes = compact(&self.to_json())?;
        if bytes.len() > MUTABLE_MAX_PLAINTEXT {
            return Err(SyncError::new(C::ObjectTooLarge));
        }
        Ok(bytes)
    }

    pub fn entry(&self, site: u16) -> Option<&SiteEntry> {
        self.sites.iter().find(|e| e.site == site)
    }

    fn active(&self) -> impl Iterator<Item = &SiteEntry> {
        self.sites.iter().filter(|e| e.is_active())
    }

    /// 生效名册的约束：`max(min_i) ≤ level ≤ min(max_i)`（只算未撤销的）。
    pub fn satisfies_negotiation(&self) -> bool {
        self.active().all(|e| e.range.contains(self.level))
    }
}

/// 本机能不能在这个等级下同步（§6.17 ④）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LevelStatus {
    Ok,
    /// 本机程序的最高等级低于空间等级：SYNC_UPGRADE_REQUIRED。
    UpgradeRequired,
    /// 本机要求更高的等级，但这些（未撤销的）机器的协商范围与本机没有交集：SYNC_LEVEL_INCOMPATIBLE。
    Incompatible {
        sites: Vec<u16>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reconciled {
    pub roster: Roster,
    /// 与读到的名册不同：要按读到时的修订号 CAS 写回。
    pub changed: bool,
    pub status: LevelStatus,
}

/// §6.17 的 `reconcile`。`me` 是本机的机器号（还没加入时 `None`），`program` 是本机程序支持的 `[min, max]`。
pub fn reconcile(roster: &Roster, me: Option<u16>, program: Range) -> Reconciled {
    let mut r = roster.clone();
    // ① 本机声明对齐实际能力（本机在名册里、未撤销时）。
    if let Some(e) = me
        .and_then(|s| r.sites.iter_mut().find(|e| e.site == s))
        .filter(|e| e.is_active())
    {
        e.want = (program != e.range).then_some(program);
        if e.want.is_none() {
            e.want_extra.clear();
        }
    }
    // ② 提交：全体未撤销机器的协商范围有不低于当前等级的公共等级时，一次换掉全部 want。
    let mut active = r.sites.iter().filter(|e| e.is_active()).peekable();
    if active.peek().is_some() {
        let (lo, hi) = active.fold((u32::MIN, u32::MAX), |(lo, hi), e| {
            let n = e.negotiating();
            (lo.max(n.min), hi.min(n.max))
        });
        if lo <= hi && hi >= r.level {
            for e in r.sites.iter_mut().filter(|e| e.is_active()) {
                if let Some(w) = e.want.take() {
                    e.want_extra.clear();
                    e.range = w;
                }
            }
            r.level = r.level.max(lo);
        }
    }
    // ④ 本机只在 level ∈ P 时同步。
    let status = if program.contains(r.level) {
        LevelStatus::Ok
    } else if program.max < r.level {
        LevelStatus::UpgradeRequired
    } else {
        let sites = r
            .active()
            .filter(|e| Some(e.site) != me && !e.negotiating().intersects(program))
            .map(|e| e.site)
            .collect();
        LevelStatus::Incompatible { sites }
    };
    let changed = r != *roster;
    Reconciled {
        roster: r,
        changed,
        status,
    }
}

/// 加入的申请：生效范围 = 本机程序范围，没有 `want`。
#[derive(Debug, Clone, PartialEq)]
pub struct JoinRequest {
    pub dev: String,
    pub name: String,
    pub app: String,
    pub inc: Inc,
    pub joined: String,
    pub program: Range,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JoinOutcome {
    /// 写回 `roster`（同一次 CAS 里取号、登记、选定等级）。
    Joined { roster: Roster, site: u16 },
    /// 这台机器（同一 `dev`）已经在名册里、未撤销。
    AlreadyMember { site: u16 },
    /// 名字与已有机器（含已撤销的）不区分大小写相同。
    NameTaken,
    /// 生效范围（含自己）没有不低于当前等级的公共等级：SYNC_LEVEL_INCOMPATIBLE。`upgrade` 是要升级的已有机器，
    /// `upgrade_self` 表示本机自己要升级。
    LevelIncompatible {
        upgrade: Vec<u16>,
        upgrade_self: bool,
    },
}

/// 在 `reconcile` 之后的名册上加入（§6.17「加入」）。`nextSite > MAX_SITE` 或条目已满是 ROSTER_FULL。
/// 等级只看**生效范围**：当前等级在公共范围内就不变，低于公共范围就抬到满足全体的最小等级，否则拒绝。
pub fn join(roster: &Roster, req: JoinRequest) -> Result<JoinOutcome> {
    join_at(roster, req, None)
}

/// 同 [`join`]，机器在上一个空间里是 `prefer` 号、这个号现在没人用时就还给它（ADR-021）：它的编号段、会话与
/// 任务归属都记着这个号。
pub fn join_at(roster: &Roster, req: JoinRequest, prefer: Option<u16>) -> Result<JoinOutcome> {
    if !is_desk_device_id(&req.dev)
        || !name_ok(&req.name)
        || crate::encoding::js_len(&req.app) > 32
        || !timestamp(&req.joined)
    {
        return Err(bad("加入申请"));
    }
    if let Some(e) = roster.active().find(|e| e.dev == req.dev) {
        return Ok(JoinOutcome::AlreadyMember { site: e.site });
    }
    if roster.next_site > u32::from(MAX_SITE) || roster.sites.len() >= ROSTER_MAX_ENTRIES {
        return Err(SyncError::new(C::RosterFull));
    }
    if roster
        .sites
        .iter()
        .any(|e| name_key(&e.name) == name_key(&req.name))
    {
        return Ok(JoinOutcome::NameTaken);
    }
    let (lo, hi) = roster
        .active()
        .map(|e| e.range)
        .chain(std::iter::once(req.program))
        .fold((u32::MIN, u32::MAX), |(lo, hi), r| {
            (lo.max(r.min), hi.min(r.max))
        });
    let level = if lo <= hi && hi >= roster.level {
        roster.level.max(lo)
    } else {
        // 没有可用的公共等级：最高等级低于「需要的等级」的那几台要升级。需要的等级是当前等级与
        // 各机器最低等级的较大者（等级不降）。
        let need = lo.max(roster.level);
        let upgrade = roster
            .active()
            .filter(|e| e.range.max < need)
            .map(|e| e.site)
            .collect();
        return Ok(JoinOutcome::LevelIncompatible {
            upgrade,
            upgrade_self: req.program.max < need,
        });
    };
    let site = prefer
        .filter(|p| *p <= MAX_SITE && roster.entry(*p).is_none())
        .unwrap_or(roster.next_site as u16);
    let mut r = roster.clone();
    r.level = level;
    r.next_site = r.next_site.max(u32::from(site) + 1);
    r.sites.push(SiteEntry {
        site,
        dev: req.dev,
        name: req.name,
        range: req.program,
        app: req.app,
        inc: req.inc,
        joined: req.joined,
        revoked: None,
        want: None,
        want_extra: Map::new(),
        extra: Map::new(),
    });
    Ok(JoinOutcome::Joined { roster: r, site })
}

#[derive(Debug, Clone, PartialEq)]
pub enum RequireLevel {
    /// 已满足，不写。
    Satisfied,
    /// 写回这份名册（`level = need`）。
    Raise(Roster),
    /// 这些未撤销机器的生效最高等级低于 `need`：SYNC_LEVEL_INCOMPATIBLE，名册不改。
    Incompatible { sites: Vec<u16> },
}

/// §6.17.1 `require_level`：只升不降、只在全体未撤销机器支持时升。调用方先 `reconcile`。
pub fn require_level(roster: &Roster, need: u32) -> RequireLevel {
    if roster.level >= need {
        return RequireLevel::Satisfied;
    }
    let bad: Vec<u16> = roster
        .active()
        .filter(|e| e.range.max < need)
        .map(|e| e.site)
        .collect();
    if !bad.is_empty() {
        return RequireLevel::Incompatible { sites: bad };
    }
    let mut r = roster.clone();
    r.level = need;
    RequireLevel::Raise(r)
}
