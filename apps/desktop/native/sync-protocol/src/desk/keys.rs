//! 机器空间的文档键（§2.8）。`<D>` = `atm2/<spaceId>`；项目的键在 `<D>/p/<P>/…`，知识库在 `<D>/kb/…`
//! （没有 `m`、`k`）。全部键满足中继的 `^[A-Za-z0-9_./-]{1,200}$`，构造时就核对，不合格是 KEY_INVALID。
//!
//! 分片键 `<逻辑键>.<d>.<i>`（`d` 是密文摘要前 16 位 hex，`i` 1～47）只出现在最后一段，而且逻辑键的最后一段
//! 不会是「16 hex + 点 + 数字」的样子，所以 [`classify`] 能无歧义地把分片认出来。

use crate::Result;
use crate::desk::ids::{StreamId, check_site, is_hex_of, is_object_address, parse_q_key, q_key};
use crate::desk::limits::{KEY_PREFIX, MAX_PARTS_V2};
use crate::error::{SyncError, SyncErrorCode as C};
use crate::keys::{is_doc_key, is_space_id};

fn invalid(what: &str) -> SyncError {
    SyncError::with(C::KeyInvalid, what)
}

fn checked(key: String) -> Result<String> {
    if is_doc_key(&key) {
        Ok(key)
    } else {
        Err(invalid("key"))
    }
}

/// 机器设备 ID：`pc-` + 12 位小写 hex（只有电脑）。
pub fn is_desk_device_id(s: &str) -> bool {
    s.strip_prefix("pc-").is_some_and(|r| is_hex_of(r, 12))
}

/// 一个项目（`P` 20 hex）或知识库：键里的 `p/<P>` 或 `kb`。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scope {
    Project(String),
    Kb,
}

impl Scope {
    pub fn project(p_hash: &str) -> Result<Scope> {
        if is_hex_of(p_hash, 20) {
            Ok(Scope::Project(p_hash.to_owned()))
        } else {
            Err(invalid("P"))
        }
    }

    /// 设备文档 `applied` 与 `want` 里的写法：`P` 或 `kb`。
    pub fn label(&self) -> &str {
        match self {
            Scope::Project(p) => p,
            Scope::Kb => "kb",
        }
    }

    pub fn from_label(s: &str) -> Result<Scope> {
        if s == "kb" {
            Ok(Scope::Kb)
        } else {
            Scope::project(s)
        }
    }

    fn path(&self) -> String {
        match self {
            Scope::Project(p) => format!("p/{p}"),
            Scope::Kb => "kb".to_owned(),
        }
    }
}

/// `<D>`。
pub fn space_root(space_id: &str) -> Result<String> {
    if !is_space_id(space_id) {
        return Err(invalid("spaceId"));
    }
    Ok(format!("{KEY_PREFIX}/{space_id}"))
}

/// 列出整个空间用的前缀 `<D>/`。
pub fn space_prefix(space_id: &str) -> Result<String> {
    Ok(format!("{}/", space_root(space_id)?))
}

pub fn roster_key(space_id: &str) -> Result<String> {
    checked(format!("{}/roster", space_root(space_id)?))
}

pub fn device_key(space_id: &str, device_id: &str) -> Result<String> {
    if !is_desk_device_id(device_id) {
        return Err(invalid("deviceId"));
    }
    checked(format!("{}/dev/{device_id}", space_root(space_id)?))
}

/// 代码占位 `<D>/code/<C>`。
pub fn code_key(space_id: &str, c_hash: &str) -> Result<String> {
    if !is_hex_of(c_hash, 20) {
        return Err(invalid("C"));
    }
    checked(format!("{}/code/{c_hash}", space_root(space_id)?))
}

pub fn revoked_key(space_id: &str) -> Result<String> {
    checked(format!("{}/revoked", space_root(space_id)?))
}

pub fn moved_key(space_id: &str, site: u16) -> Result<String> {
    let site = check_site(u64::from(site)).map_err(|_| invalid("site"))?;
    checked(format!("{}/moved/{site}", space_root(space_id)?))
}

fn scoped(space_id: &str, scope: &Scope, rest: &str) -> Result<String> {
    checked(format!("{}/{}/{rest}", space_root(space_id)?, scope.path()))
}

fn project_only(scope: &Scope) -> Result<()> {
    match scope {
        Scope::Project(_) => Ok(()),
        Scope::Kb => Err(invalid("知识库没有这种文档")),
    }
}

/// 项目清单 `<D>/p/<P>/m`（知识库没有）。
pub fn project_manifest_key(space_id: &str, scope: &Scope) -> Result<String> {
    project_only(scope)?;
    scoped(space_id, scope, "m")
}

/// 检查点清单 `<D>/p/<P>/cm` 或 `<D>/kb/cm`。
pub fn checkpoint_key(space_id: &str, scope: &Scope) -> Result<String> {
    scoped(space_id, scope, "cm")
}

/// 领取文档 `<D>/p/<P>/k/<E>`（知识库没有）。
pub fn claim_key(space_id: &str, scope: &Scope, e_hash: &str) -> Result<String> {
    project_only(scope)?;
    if !is_hex_of(e_hash, 20) {
        return Err(invalid("E"));
    }
    scoped(space_id, scope, &format!("k/{e_hash}"))
}

/// 批 `…/b/<stream>/<q0>`。
pub fn batch_key(space_id: &str, scope: &Scope, stream: StreamId, q0: u64) -> Result<String> {
    parse_q_key(&q_key(q0)).map_err(|_| invalid("q"))?;
    scoped(space_id, scope, &format!("b/{stream}/{}", q_key(q0)))
}

/// 段 `…/g/<stream>/<q0>-<q1>`，`q0 ≤ q1`。
pub fn segment_key(
    space_id: &str,
    scope: &Scope,
    stream: StreamId,
    q0: u64,
    q1: u64,
) -> Result<String> {
    for q in [q0, q1] {
        parse_q_key(&q_key(q)).map_err(|_| invalid("q"))?;
    }
    if q0 > q1 {
        return Err(invalid("q"));
    }
    scoped(
        space_id,
        scope,
        &format!("g/{stream}/{}-{}", q_key(q0), q_key(q1)),
    )
}

/// 列出某种日志用的前缀：`…/b/`、`…/g/`，给了流就是 `…/b/<stream>/`。
pub fn log_prefix(
    space_id: &str,
    scope: &Scope,
    segment: bool,
    stream: Option<StreamId>,
) -> Result<String> {
    let group = if segment { "g" } else { "b" };
    let tail = stream.map(|s| format!("{s}/")).unwrap_or_default();
    scoped(space_id, scope, &format!("{group}/{tail}"))
}

/// 检查点分区（含 B 对象）`…/c/<A>`。
pub fn partition_key(space_id: &str, scope: &Scope, address: &str) -> Result<String> {
    if !is_object_address(address) {
        return Err(invalid("A"));
    }
    scoped(space_id, scope, &format!("c/{address}"))
}

/// 事务记录里的大镜像块 `…/o/<stream>/<q0>-<k>`：地址由 `(stream, q, k)` 决定（§5.11）。
pub fn record_block_key(
    space_id: &str,
    scope: &Scope,
    stream: StreamId,
    q: u64,
    k: u32,
) -> Result<String> {
    parse_q_key(&q_key(q)).map_err(|_| invalid("q"))?;
    scoped(space_id, scope, &format!("o/{stream}/{}-{k}", q_key(q)))
}

/// 发布者为分区新写的大镜像块 `…/x/<A>`。
pub fn publisher_block_key(space_id: &str, scope: &Scope, address: &str) -> Result<String> {
    if !is_object_address(address) {
        return Err(invalid("A"));
    }
    scoped(space_id, scope, &format!("x/{address}"))
}

/// 信封 v2 的分片键 `<逻辑键>.<d>.<i>`，`i` 1～47。
pub fn shard_key(logical_key: &str, digest16: &str, index: usize) -> Result<String> {
    if !is_hex_of(digest16, 16) || !(1..MAX_PARTS_V2).contains(&index) {
        return Err(invalid("part"));
    }
    checked(format!("{logical_key}.{digest16}.{index}"))
}

/// 密钥库条目版本的 vrev（ATM-D-797）：16 位小写 hex 的 HLC + `-` + 4 位十进制 site。
pub fn is_vault_vrev(s: &str) -> bool {
    s.split_once('-').is_some_and(|(h, site)| {
        is_hex_of(h, 16) && site.len() == 4 && site.bytes().all(|b| b.is_ascii_digit())
    })
}

/// 列出密钥库全部对象用的前缀 `<D>/v/`。
pub fn vault_prefix(space_id: &str) -> Result<String> {
    Ok(format!("{}/v/", space_root(space_id)?))
}

/// 密钥库条目的一个版本 `<D>/v/<V>/<vrev>`（不可变对象，ATM-D-797）。
pub fn vault_item_key(space_id: &str, v_hash: &str, vrev: &str) -> Result<String> {
    if !is_hex_of(v_hash, 20) {
        return Err(invalid("V"));
    }
    if !is_vault_vrev(vrev) {
        return Err(invalid("vrev"));
    }
    checked(format!("{}/v/{v_hash}/{vrev}", space_root(space_id)?))
}

/// 列出随任务带过去的代码用的前缀 `<D>/h/`（ADR-021 第 4 节）。
pub fn code_prefix(space_id: &str) -> Result<String> {
    Ok(format!("{}/h/", space_root(space_id)?))
}

/// 一份代码快照的版本：12 位小写 hex 的 Unix 毫秒 + `-` + 内容摘要的前 12 位 hex。按字典序比就是先后。
pub fn is_code_rev(s: &str) -> bool {
    s.split_once('-')
        .is_some_and(|(at, digest)| is_hex_of(at, 12) && is_hex_of(digest, 12))
}

/// 一份代码快照的第 `i` 段 `<D>/h/<从>-<到>/<E>/<rev>/<i>`（不可变对象；`E` 是任务的哈希）。第 0 段最后写。
pub fn code_part_key(
    space_id: &str,
    (from, to): (u16, u16),
    e_hash: &str,
    rev: &str,
    i: u32,
) -> Result<String> {
    for site in [from, to] {
        check_site(u64::from(site)).map_err(|_| invalid("site"))?;
    }
    if !is_hex_of(e_hash, 20) {
        return Err(invalid("E"));
    }
    if !is_code_rev(rev) {
        return Err(invalid("rev"));
    }
    checked(format!(
        "{}/h/{from}-{to}/{e_hash}/{rev}/{i}",
        space_root(space_id)?
    ))
}

/// 键的种类（[`classify`] 的结果）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeskKeyKind {
    Roster,
    Device(String),
    Code(String),
    Revoked,
    Moved(u16),
    ProjectManifest(Scope),
    Checkpoint(Scope),
    Claim(Scope, String),
    Batch(Scope, StreamId, u64),
    Segment(Scope, StreamId, u64, u64),
    Partition(Scope, String),
    RecordBlock(Scope, StreamId, u64, u32),
    PublisherBlock(Scope, String),
    /// 密钥库条目的一个版本：`(V, vrev)`。
    VaultItem(String, String),
    /// 一份代码快照的一段。
    CodePart {
        from: u16,
        to: u16,
        task: String,
        rev: String,
        i: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassifiedDeskKey {
    pub kind: DeskKeyKind,
    pub logical_key: String,
    /// 分片：`(d, i)`；逻辑键本身（第 0 片）是 `None`。
    pub shard: Option<(String, usize)>,
}

/// 中继列出的一个键属于这个空间的哪种文档；不属于或格式不对的 `None`。
pub fn classify(space_id: &str, key: &str) -> Option<ClassifiedDeskKey> {
    if !is_doc_key(key) {
        return None;
    }
    let prefix = space_prefix(space_id).ok()?;
    let rest = key.strip_prefix(&prefix)?;
    let (logical_rest, shard) = split_shard(rest)?;
    let kind = kind_of(logical_rest)?;
    Some(ClassifiedDeskKey {
        kind,
        logical_key: format!("{prefix}{logical_rest}"),
        shard,
    })
}

type ShardSplit<'a> = (&'a str, Option<(String, usize)>);

fn split_shard(rest: &str) -> Option<ShardSplit<'_>> {
    let last = rest.rsplit('/').next()?;
    let pieces: Vec<&str> = last.rsplitn(3, '.').collect();
    if let [index, digest, _] = pieces.as_slice()
        && is_hex_of(digest, 16)
        && !index.is_empty()
        && index.len() <= 2
        && index.bytes().all(|b| b.is_ascii_digit())
        && !index.starts_with('0')
    {
        let i: usize = index.parse().ok()?;
        if !(1..MAX_PARTS_V2).contains(&i) {
            return None;
        }
        let logical = &rest[..rest.len() - index.len() - digest.len() - 2];
        return Some((logical, Some(((*digest).to_owned(), i))));
    }
    Some((rest, None))
}

fn kind_of(rest: &str) -> Option<DeskKeyKind> {
    let parts: Vec<&str> = rest.split('/').collect();
    Some(match parts.as_slice() {
        ["roster"] => DeskKeyKind::Roster,
        ["revoked"] => DeskKeyKind::Revoked,
        ["dev", d] if is_desk_device_id(d) => DeskKeyKind::Device((*d).to_owned()),
        ["code", c] if is_hex_of(c, 20) => DeskKeyKind::Code((*c).to_owned()),
        ["moved", n] => DeskKeyKind::Moved(decimal_site(n)?),
        ["p", p, tail @ ..] => scoped_kind(Scope::project(p).ok()?, tail)?,
        ["kb", tail @ ..] => scoped_kind(Scope::Kb, tail)?,
        ["v", v, vrev] if is_hex_of(v, 20) && is_vault_vrev(vrev) => {
            DeskKeyKind::VaultItem((*v).to_owned(), (*vrev).to_owned())
        }
        ["h", sites, e, rev, i] if is_hex_of(e, 20) && is_code_rev(rev) => {
            let (from, to) = sites.split_once('-')?;
            DeskKeyKind::CodePart {
                from: decimal_site(from)?,
                to: decimal_site(to)?,
                task: (*e).to_owned(),
                rev: (*rev).to_owned(),
                i: decimal(i)?,
            }
        }
        _ => return None,
    })
}

/// 不带前导零的十进制。
fn decimal(n: &str) -> Option<u32> {
    let canonical = n.bytes().all(|b| b.is_ascii_digit()) && (n == "0" || !n.starts_with('0'));
    canonical.then(|| n.parse().ok()).flatten()
}

fn decimal_site(n: &str) -> Option<u16> {
    let canonical = !n.is_empty()
        && n.len() <= 4
        && n.bytes().all(|b| b.is_ascii_digit())
        && (n == "0" || !n.starts_with('0'));
    canonical.then(|| check_site(n.parse().ok()?).ok())?
}

fn scoped_kind(scope: Scope, tail: &[&str]) -> Option<DeskKeyKind> {
    let project = matches!(scope, Scope::Project(_));
    Some(match tail {
        ["m"] if project => DeskKeyKind::ProjectManifest(scope),
        ["cm"] => DeskKeyKind::Checkpoint(scope),
        ["k", e] if project && is_hex_of(e, 20) => DeskKeyKind::Claim(scope, (*e).to_owned()),
        ["b", s, q] => DeskKeyKind::Batch(scope, StreamId::parse(s).ok()?, parse_q_key(q).ok()?),
        ["g", s, range] => {
            let (q0, q1) = range.split_once('-')?;
            let (q0, q1) = (parse_q_key(q0).ok()?, parse_q_key(q1).ok()?);
            if q0 > q1 {
                return None;
            }
            DeskKeyKind::Segment(scope, StreamId::parse(s).ok()?, q0, q1)
        }
        ["c", a] if is_object_address(a) => DeskKeyKind::Partition(scope, (*a).to_owned()),
        ["x", a] if is_object_address(a) => DeskKeyKind::PublisherBlock(scope, (*a).to_owned()),
        ["o", s, qk] => {
            let (q, k) = qk.split_once('-')?;
            DeskKeyKind::RecordBlock(
                scope,
                StreamId::parse(s).ok()?,
                parse_q_key(q).ok()?,
                decimal(k)?,
            )
        }
        _ => return None,
    })
}
