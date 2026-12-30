//! 随任务带过去的代码（ADR-021 第 4 节）经电脑同步通道送到另一台。做快照、存盘、哪一份算数都在
//! `atm_service::carry`；这里只搬运。
//!
//! 一份是一行说明接着一个 git bundle，切成 `OBJECT_MAX_PLAINTEXT` 一段，每段一个不可变对象
//! `<D>/h/<从>-<到>/<E>/<rev>/<i>`，与别的对象同一套信封与密钥。第 0 段最后写：它在，这一份就齐了。中继只是信箱：
//! 对方存好就把它删掉；发出的一方清掉了的（任务结束、被新的一份取代、满 14 天）没人取也删掉。
//!
//! 排在一轮的最后：项目与密钥库都同步完了才轮到它，再大也不耽误它们。坏的、不全的跳过，不算这一轮失败。

use std::collections::{BTreeMap, HashSet};

use atm_service::carry::{Carry, Outgoing};
use atm_service::write::Service;
use atm_sync_protocol::desk::DeskKeys;
use atm_sync_protocol::desk::envelope::{self, Kind as DocKind};
use atm_sync_protocol::desk::keys::{DeskKeyKind, classify, code_part_key, code_prefix};
use atm_sync_protocol::desk::limits::OBJECT_MAX_PLAINTEXT;

use crate::desk::read_doc_by;
use crate::errors::Failure;
use crate::outbound::{self, DeskPut, Sent};
use crate::relay::Patient;

/// 连别处的中继时一轮最多这么多个写请求，与密钥库同一个道理（`crate::desk_vault`）。局域网的主机不限流，一轮传完。
const PUTS_PER_ROUND: usize = 16;

/// 一轮的结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodeRound {
    pub sent: usize,
    pub received: usize,
}

/// 跨轮记着的，只在内存里。
#[derive(Default)]
pub struct Inbox {
    /// 收到一半的那份：`(哪一份, 已经收到的几段)`。限流停在半路时，下一轮接着收。
    partial: Option<(Mail, Vec<u8>)>,
    /// 读不懂的：不在每一轮都重新下载。
    refused: HashSet<Mail>,
}

pub struct Ctx<'a> {
    pub service: &'a Service,
    pub relay: &'a Patient<'a>,
    pub keys: &'a DeskKeys,
    pub space_id: &'a str,
    pub me: u16,
    pub lan: bool,
}

/// 中继上的一份。同一个任务的按 `rev` 排，后面的新。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Mail {
    from: u16,
    to: u16,
    task: String,
    rev: String,
}

impl Mail {
    fn key(&self, c: &Ctx<'_>, i: usize) -> Result<String, Failure> {
        let i = u32::try_from(i).unwrap_or(u32::MAX);
        let route = (self.from, self.to);
        Ok(code_part_key(c.space_id, route, &self.task, &self.rev, i)?)
    }

    /// 同一个任务、同一个方向上不比它新的。
    fn replaces(&self, other: &Mail) -> bool {
        (self.from, self.to, &self.task) == (other.from, other.to, &other.task)
            && other.rev <= self.rev
    }
}

/// 每一份的 `(键, 修订号)`，分片也在。
type Listed = BTreeMap<Mail, Vec<(String, f64)>>;

pub fn round(c: &Ctx<'_>, inbox: &mut Inbox) -> Result<CodeRound, Failure> {
    let mut r = CodeRound::default();
    match step(c, inbox, &mut r) {
        // 限流：停在半路，下一轮接着做。
        Err(e) if crate::desk_vault::limited(&e) => Ok(r),
        other => other.map(|()| r),
    }
}

fn step(c: &Ctx<'_>, inbox: &mut Inbox, r: &mut CodeRound) -> Result<(), Failure> {
    let carry = c.service.carry();
    let listed = list(c)?;
    r.received = receive(c, &carry, &listed, inbox)?;

    // 有一份读不出来就停在这里：少了它，下面会把那台还没取走的当成没用的删掉。
    let mine: Vec<(Mail, Outgoing)> = carry
        .outgoing()
        .map_err(unreadable)?
        .into_iter()
        .map(|o| (mail(c, &o), o))
        .collect();
    for (m, docs) in listed.iter().filter(|(m, _)| m.from == c.me) {
        if !mine.iter().any(|(have, _)| have == m) {
            remove(c, docs)?;
        }
    }
    let mut budget = if c.lan { usize::MAX } else { PUTS_PER_ROUND };
    let there: HashSet<String> = listed.into_values().flatten().map(|(k, _)| k).collect();
    for o in c.service.code_waiting()? {
        let Some(blob) = carry.blob(&o) else {
            continue;
        };
        if !send(c, &mail(c, &o), &blob, &there, &mut budget)? {
            return Ok(());
        }
        carry
            .mark_sent(&o)
            .map_err(|e| Failure::Other(format!("记不下代码已经送到：{e}")))?;
        r.sent += 1;
    }
    Ok(())
}

fn unreadable(e: std::io::Error) -> Failure {
    Failure::Other(format!("读不出随任务带的代码的说明：{e}"))
}

fn mail(c: &Ctx<'_>, o: &Outgoing) -> Mail {
    Mail {
        from: c.me,
        to: o.to,
        task: c.keys.item_hash(&o.parcel.project, &o.parcel.task),
        rev: o.parcel.rev.clone(),
    }
}

fn list(c: &Ctx<'_>) -> Result<Listed, Failure> {
    let mut out = Listed::new();
    for meta in c.relay.list_documents(&code_prefix(c.space_id)?)? {
        if let Some(k) = classify(c.space_id, &meta.key)
            && let DeskKeyKind::CodePart {
                from,
                to,
                task,
                rev,
                ..
            } = k.kind
        {
            let m = Mail {
                from,
                to,
                task,
                rev,
            };
            out.entry(m).or_default().push((meta.key, meta.revision));
        }
    }
    Ok(out)
}

fn remove(c: &Ctx<'_>, docs: &[(String, f64)]) -> Result<(), Failure> {
    for (key, revision) in docs {
        if outbound::desk_remove(c.service, c.relay, key, *revision)? == Sent::Paused {
            break;
        }
    }
    Ok(())
}

/// 从后往前写，第 0 段最后。额度用完、出站暂停时返回 `false`，下一轮接着写（确定的封装，写过的跳过）。
fn send(
    c: &Ctx<'_>,
    m: &Mail,
    blob: &[u8],
    there: &HashSet<String>,
    budget: &mut usize,
) -> Result<bool, Failure> {
    for (i, part) in blob.chunks(OBJECT_MAX_PLAINTEXT).enumerate().rev() {
        let sealed = envelope::seal_deterministic(c.keys, &m.key(c, i)?, part, DocKind::Immutable)?;
        match outbound::desk_object_missing(c.service, c.relay, &sealed, there, budget)? {
            None | Some(DeskPut::Paused) => return Ok(false),
            Some(DeskPut::Written | DeskPut::Exists) => {}
        }
    }
    Ok(true)
}

/// 给这台的，每个任务只收最新的一份；存好了就把中继上的（连同更旧的）删掉。
fn receive(
    c: &Ctx<'_>,
    carry: &Carry,
    listed: &Listed,
    inbox: &mut Inbox,
) -> Result<usize, Failure> {
    let mut newest: Vec<Mail> = Vec::new();
    for m in listed.keys().filter(|m| m.to == c.me) {
        // 第 0 段在，这一份才齐。
        let first = m.key(c, 0)?;
        if listed[m].iter().any(|(k, _)| *k == first) {
            newest.retain(|old| !m.replaces(old));
            newest.push(m.clone());
        }
    }
    newest.retain(|m| !inbox.refused.contains(m));
    let have: HashSet<(String, String)> = carry
        .received()
        .map_err(unreadable)?
        .into_iter()
        .map(|p| (c.keys.item_hash(&p.project, &p.task), p.rev))
        .collect();
    let mut received = 0;
    for m in newest {
        if !have.contains(&(m.task.clone(), m.rev.clone())) {
            let Some(blob) = fetch(c, &m, inbox)? else {
                inbox.refused.insert(m);
                continue;
            };
            let kept = carry
                .receive(&blob)
                .map_err(|e| Failure::Other(format!("另一台带来的代码存不下来：{e}")))?;
            if !kept {
                inbox.refused.insert(m);
                continue;
            }
            received += 1;
        }
        for (_, docs) in listed.iter().filter(|(old, _)| m.replaces(old)) {
            remove(c, docs)?;
        }
    }
    Ok(received)
}

/// 逐段收齐一份；读不懂、缺了一段、与说明对不上是 `None`。
fn fetch(c: &Ctx<'_>, m: &Mail, inbox: &mut Inbox) -> Result<Option<Vec<u8>>, Failure> {
    let mut blob = match inbox.partial.take() {
        Some((half, bytes)) if half == *m => bytes,
        _ => Vec::new(),
    };
    loop {
        let expected = Carry::peek(&blob);
        if !blob.is_empty() {
            match &expected {
                None => return Ok(None),
                Some((p, len)) => {
                    let right = c.keys.item_hash(&p.project, &p.task) == m.task && p.rev == m.rev;
                    if !right || blob.len() > *len {
                        return Ok(None);
                    }
                    if blob.len() == *len {
                        return Ok(Some(blob));
                    }
                }
            }
        }
        let key = m.key(c, blob.len() / OBJECT_MAX_PLAINTEXT)?;
        match read_doc_by(|k| c.relay.get_document(k), c.keys, c.space_id, &key) {
            Ok(Some((part, _))) if !part.is_empty() && blob.len() % OBJECT_MAX_PLAINTEXT == 0 => {
                blob.extend(part);
            }
            Ok(_) | Err(Failure::Protocol(_)) => return Ok(None),
            Err(e) => {
                inbox.partial = Some((m.clone(), blob));
                return Err(e);
            }
        }
    }
}
