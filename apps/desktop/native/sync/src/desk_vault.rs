//! 密钥库经电脑同步通道上云（用户决定 ATM-D-797 的最小实现；密钥库规格 `docs/secrets-vault.md` §12）。
//!
//! 复用机器空间的一切：同一个中继、同一个空间、同一套信封 v2（空间密钥加密）、同一个出站暂停闸门、同一轮
//! `sync_now`；开启与加入时自动进入（本机在空间里、状态 ACTIVE，密钥库就在同步）。不经项目的事务流：
//! `sync_outbox`、`sync_heads`、收件表与事件里都没有密钥库的任何东西。每个条目版本是一个不可变对象：
//!
//! ```text
//! <D>/v/<V>/<vrev>   V = HMAC(names, "vault:" + 条目 ID) 的前 20 位；vrev = 16 hex 的 HLC + "-" + 4 位 site
//! 明文 {"v":1,"id","vrev","from","del","name","kind","n","c"}   n/c：用库同步钥 VK 加密的条目内容（第二层密文）
//! ```
//!
//! 一轮（项目的上传、拉取、应用之后）：
//!
//! ```text
//! 补齐   本机还没进同步的条目（开启、加入之前就有的）分配 vrev、标待传
//! 拉取   列 <D>/v/：每个 V 取最大的 vrev，比本机新的读下来交给服务层（VK 解开、LK 加密落库；取较新，本机还没
//!        传上去的那一版进历史 RECONCILE）。同名占用、条目数已满、读不懂的先放着，本机的密钥库再有改动时重试
//! 上传   出站暂停 → 不传。否则逐个待传条目：服务层用 LK 解开、用 VK 重新加密 → 写对象（CAS 0）→ 标已传
//! 回收   出站没暂停时，本机已有最新版的条目，删掉云端的旧版本与比本机版本旧、只写了一半的版本
//! ```
//!
//! 封装是确定的（内层 nonce 与外层 IV 都由位置与内容派生，见密钥库规格 §12）：一个版本传到一半被限流或断网，下一轮
//! 重传时分片键不变，已写的分片跳过，云端不会留下另一套孤儿分片。限流只让密钥库这一步停在半路，不算这一轮失败。
//!
//! 明文只在密钥库服务的清零缓冲里；这里只见到 VK 密文、名字、类型与版本号。对中继的写、删只经
//! [`crate::outbound`]。读不懂的对象（不是本空间的、版本不认识、`id` 与键对不上）跳过，不改本机。
//!
//! 推迟、只留接口（ATM-D-797）：恢复码；换钥与撤销电脑后的 VK 轮换（VK 由空间密钥派生，换空间时一起换）；授权
//! 与运行器；冲突的逐条处理界面；同步条目数与字节数的上限（规格 §1 的 `SYNC_ITEMS_MAX`、`SYNC_BYTES_MAX`）。

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use atm_service::vault::cloud::{Applied, Body, Incoming, Kind, Sealed, is_vrev};
use atm_service::write::Service;
use atm_sync_protocol::desk::DeskKeys;
use atm_sync_protocol::desk::envelope::{self, Kind as DocKind};
use atm_sync_protocol::desk::keys::{DeskKeyKind, classify, vault_item_key, vault_prefix};
use atm_sync_protocol::desk::limits::MACHINE_NAME_MAX;
use atm_sync_protocol::encoding::{from_base64url, to_base64url};
use serde_json::{Value, json};

use crate::desk::read_doc_by;
use crate::errors::Failure;
use crate::outbound::{self, DeskPut, Sent};
use crate::relay::{Document, DocumentMeta, RelayClient, RelayError, RelayErrorCode};

/// 文档格式版本。
const DOC_V: u64 = 1;

/// 一轮里上传最多发多少个写请求。一个 2 MiB 的文件条目封装后有二十几片，一口气写完再加上项目的请求，会把中继的
/// 限流额度（atm-relay 默认每秒 50 个）用光，连带项目的同步也被限流；分几轮写（确定封装，已写的分片跳过）。
/// 小条目一个版本一个请求，所以一轮最多传这么多个，其余的下一轮接着传。
pub const UPLOAD_PUTS_PER_ROUND: usize = 16;

/// 一轮密钥库同步的结果（不进 `round_value`：设置页从状态里读计数）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VaultRound {
    pub uploaded: usize,
    pub applied: usize,
    /// 云端较新、这次没能落库（同名占用、条目数已满）的条目数。
    pub held: usize,
    pub pruned: usize,
    pub paused: bool,
    /// 中继限流，或这一轮的写请求额度用完了：上传或回收停在半路，下一轮接着做（确定封装，已写的分片不重写）。
    pub limited: bool,
}

/// 读请求遇到中继限流（429）时就地等一会儿再读同一片，不从第 0 片重来（评审 R1-2：一个 2 MiB 的条目二十几片，
/// 每轮都从头读、每轮都在半路撞上限流，就永远收不完）。每一片最多重试这么多次。
const READ_RETRIES: u32 = 4;
/// 一次等待的上限（中继给的 `retry_after` 超过它也只等这么久）；没给时等 1 秒。
const READ_WAIT_MAX: Duration = Duration::from_secs(2);
/// 一轮里读请求累计等待的上限：到了就把限流交给这一轮（停在半路，下一轮接着做），不让一轮无限拖下去。
const READ_WAIT_ROUND: Duration = Duration::from_secs(10);

/// 带限流等待的读（见 [`READ_RETRIES`]）：列 `<D>/v/`（含翻页）与读对象共用这一轮的等待额度（评审 R2-1）。
struct PatientReader<'a> {
    client: &'a RelayClient,
    waited: Cell<Duration>,
}

impl PatientReader<'_> {
    /// 这个错误是限流、这个请求重试次数与这一轮的等待都还有余量：等一会儿，返回 `true`（重发同一个请求）。
    fn backoff(&self, e: &RelayError, tries: u32) -> bool {
        if e.code != RelayErrorCode::RateLimited || tries >= READ_RETRIES {
            return false;
        }
        let wait = e
            .retry_after
            .map_or(Duration::from_secs(1), Duration::from_secs_f64)
            .min(READ_WAIT_MAX);
        let total = self.waited.get() + wait;
        if total > READ_WAIT_ROUND {
            return false;
        }
        self.waited.set(total);
        std::thread::sleep(wait);
        true
    }

    fn get(&self, key: &str) -> Result<Option<Document>, RelayError> {
        let mut tries = 0;
        loop {
            match self.client.get_document(key, None) {
                Err(e) if self.backoff(&e, tries) => tries += 1,
                other => return other,
            }
        }
    }

    fn list(&self, prefix: &str) -> Result<Vec<DocumentMeta>, RelayError> {
        self.client
            .list_documents_with(prefix, |e, tries| self.backoff(e, tries))
    }
}

/// 跨轮的下载进度（评审 R2-1）：一个大对象在一轮的等待额度里收不完时，已经读到、核对过的分片留在连接器的内存里，
/// 下一轮从断的地方接着读，不从第 0 片重来。只留一个进行中的对象（最多一个对象的密文，2 MiB 量级），不落盘。
///
/// 绑定（空间、逻辑键、第 0 片里的密文摘要、分片号）：第 0 片的摘要变了（对方传了新的一版、或重新封装过）、换了
/// 对象，就整个丢掉重来；对象收齐（不管最后完整摘要与 AEAD 校验过没过）或读失败（限流以外的错）也清空。连接器随
/// 退出同步、换空间一起销毁，进度也随之没有。收齐之后照常做完整摘要与 AEAD 校验（`envelope::open`），这里的
/// 缓存不替代任何校验。
#[derive(Debug, Default)]
pub struct Progress(Option<Partial>);

#[derive(Debug)]
struct Partial {
    space_id: String,
    key: String,
    digest: String,
    shards: HashMap<String, Document>,
}

impl Progress {
    /// 进行中的对象已经收到的分片数（测试与诊断用）。
    pub fn shards(&self) -> usize {
        self.0.as_ref().map_or(0, |p| p.shards.len())
    }

    fn of(&self, space_id: &str, key: &str) -> Option<&Partial> {
        self.0
            .as_ref()
            .filter(|p| p.space_id == space_id && p.key == key)
    }

    /// 经 `reader` 读对象 `key` 的第 0 片或一个分片 `k`；分片先看进度里有没有。
    fn fetch(
        &mut self,
        reader: &PatientReader<'_>,
        space_id: &str,
        key: &str,
        k: &str,
    ) -> Result<Option<Document>, RelayError> {
        if k == key {
            let doc = reader.get(k)?;
            let digest = doc
                .as_ref()
                .and_then(|d| d.data.as_ref())
                .and_then(|d| d.get("d"))
                .and_then(Value::as_str);
            let same =
                digest.is_some_and(|d| self.of(space_id, key).is_some_and(|p| p.digest == d));
            if !same {
                self.0 = digest.map(|d| Partial {
                    space_id: space_id.to_owned(),
                    key: key.to_owned(),
                    digest: d.to_owned(),
                    shards: HashMap::new(),
                });
            }
            return Ok(doc);
        }
        if let Some(doc) = self.of(space_id, key).and_then(|p| p.shards.get(k)) {
            return Ok(Some(doc.clone()));
        }
        let doc = reader.get(k)?;
        if let (Some(p), Some(d)) = (self.0.as_mut(), doc.as_ref())
            && p.space_id == space_id
            && p.key == key
            && shard_checks(k, key, &p.digest, d)
        {
            p.shards.insert(k.to_owned(), d.clone());
        }
        Ok(doc)
    }
}

/// 留进度之前核对一片：键是 `<逻辑键>.<摘要>.<i>`，内容里的摘要与分片号与键一致、有内容。
fn shard_checks(k: &str, key: &str, digest: &str, doc: &Document) -> bool {
    let Some(index) = k
        .strip_prefix(key)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_prefix(digest))
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|i| i.parse::<u64>().ok())
    else {
        return false;
    };
    let Some(data) = doc.data.as_ref() else {
        return false;
    };
    data.get("d").and_then(Value::as_str) == Some(digest)
        && data.get("i").and_then(Value::as_u64) == Some(index)
        && data.get("c").is_some_and(Value::is_string)
}

/// 同名占用、条目数已满而没落库的版本：`V → (vrev, 当时本机密钥库的 version_seq)`。本机密钥库有改动
/// （`version_seq` 变了：写入、改名，以及本机删除与远端墓碑放出名字与容量，评审 R1-1）之后才重试，不在每一轮都
/// 重新下载。
pub type Held = HashMap<String, (String, i64)>;

pub struct Ctx<'a> {
    pub service: &'a Service,
    pub client: &'a RelayClient,
    pub keys: &'a DeskKeys,
    pub space_id: &'a str,
    /// 写进文档的本机名（对方显示「来自哪台电脑」）。
    pub from: &'a str,
}

/// 一轮。密钥库没接上、不可用或本机不在空间里时什么都不做，一个请求都不发。
///
/// 先拉后传：本机还没传上去的一版遇到对方更新的版本时，在接收那一步就能认出是冲突（旧值进历史 RECONCILE），
/// 而不是先传上去、再被当成普通的覆盖。
pub fn round(c: &Ctx<'_>, held: &mut Held, progress: &mut Progress) -> Result<VaultRound, Failure> {
    let mut r = VaultRound::default();
    if !c.service.vault_cloud_ready() {
        return Ok(r);
    }
    let vk = c.keys.vault_key();
    c.service.vault_cloud_adopt()?;
    let reader = PatientReader {
        client: c.client,
        waited: Cell::new(Duration::ZERO),
    };
    // 读（列表与对象）的限流已经就地等过；还是做不完就停在这里，下一轮接着做（不算这一轮失败）。
    let listed = match list(c, &reader) {
        Ok(listed) => listed,
        Err(e) if limited(&e) => {
            r.limited = true;
            return Ok(r);
        }
        Err(e) => return Err(e),
    };
    match pull(c, &vk, &listed.complete, held, &reader, progress) {
        Ok(n) => (r.applied, r.held) = n,
        Err(e) if limited(&e) => {
            r.limited = true;
            return Ok(r);
        }
        Err(e) => return Err(e),
    }
    if outbound::desk_paused(c.service)? {
        r.paused = true;
        return Ok(r);
    }
    // 大的文件条目一个版本几十片：限流时这一轮先停在这里，不算这一轮失败（项目的同步已经做完了）。
    match upload(c, &vk, &listed.present) {
        Ok((n, paused, more)) => (r.uploaded, r.paused, r.limited) = (n, paused, more),
        Err(e) if limited(&e) => {
            r.limited = true;
            return Ok(r);
        }
        Err(e) => return Err(e),
    }
    if !r.paused {
        match prune(c, &listed) {
            Ok(n) => r.pruned = n,
            Err(e) if limited(&e) => r.limited = true,
            Err(e) => return Err(e),
        }
    }
    Ok(r)
}

fn limited(e: &Failure) -> bool {
    matches!(
        e,
        Failure::Relay(RelayError {
            code: RelayErrorCode::RateLimited,
            ..
        })
    )
}

/// 每个 V 取最大的 vrev，比本机新的读下来交给服务层。返回 `(落库的条数, 先放着的条数)`。
fn pull(
    c: &Ctx<'_>,
    vk: &[u8; 32],
    listed: &BTreeMap<String, Versions>,
    held: &mut Held,
    reader: &PatientReader<'_>,
    progress: &mut Progress,
) -> Result<(usize, usize), Failure> {
    let known = c.service.vault_cloud_known()?;
    let mine: HashMap<String, String> = known
        .versions
        .into_iter()
        .map(|(id, vrev)| (c.keys.vault_item_hash(&id), vrev))
        .collect();
    let (mut applied, mut waiting) = (0, 0);
    for (v, versions) in listed {
        let Some(top) = versions.keys().next_back() else {
            continue;
        };
        if mine.get(v).is_some_and(|local| local >= top) {
            continue;
        }
        // 这个版本上次没落库（同名占用、条目数已满、读不懂），本机密钥库之后也没改过：不重新下载。
        if held
            .get(v)
            .is_some_and(|(at, seq)| at == top && *seq == known.seq)
        {
            waiting += 1;
            continue;
        }
        let key = vault_item_key(c.space_id, v, top)?;
        // 解不开、格式不对的对象（协议层的错）不挡这一轮：当作读不懂。中继的错照常是这一轮的失败。
        let read = read_doc_by(
            |k| progress.fetch(reader, c.space_id, &key, k),
            c.keys,
            c.space_id,
            &key,
        );
        // 限流停在半路：留着进度，下一轮接着读。其余结果（收齐并校验过、校验不过、读失败）都清空。
        if !matches!(&read, Err(e) if limited(e)) {
            *progress = Progress::default();
        }
        let plain = match read {
            Ok(Some((plain, _))) => Some(plain),
            Ok(None) => continue,
            Err(Failure::Protocol(_)) => None,
            Err(e) => return Err(e),
        };
        let outcome = match plain.and_then(|p| decode(c.keys, v, top, &p)) {
            Some(incoming) => c.service.vault_cloud_apply(vk, c.space_id, incoming)?,
            None => Applied::Rejected,
        };
        match outcome {
            Applied::Applied => {
                held.remove(v);
                applied += 1;
            }
            Applied::Held | Applied::Rejected => {
                held.insert(v.clone(), (top.clone(), known.seq));
                waiting += 1;
            }
            Applied::Stale => {}
        }
    }
    Ok((applied, waiting))
}

/// 逐个待传条目写对象（确定封装：同一个版本重传时分片键不变，`present` 里已有的不再写）。返回
/// `(传上去的条数, 是否因暂停停下, 是否因额度用完停下)`。
fn upload(
    c: &Ctx<'_>,
    vk: &[u8; 32],
    present: &HashSet<String>,
) -> Result<(usize, bool, bool), Failure> {
    let mut uploaded = 0;
    let mut budget = UPLOAD_PUTS_PER_ROUND;
    for (id, vrev) in c.service.vault_cloud_pending()? {
        let Some(out) = c.service.vault_cloud_seal(vk, c.space_id, &id, &vrev)? else {
            continue;
        };
        let key = vault_item_key(c.space_id, &c.keys.vault_item_hash(&id), &vrev)?;
        let plain = encode(&id, &vrev, c.from, out.as_ref());
        let sealed = envelope::seal_deterministic(c.keys, &key, &plain, DocKind::Immutable)?;
        match outbound::desk_object_missing(c.service, c.client, &sealed, present, &mut budget)? {
            None => return Ok((uploaded, false, true)),
            Some(DeskPut::Paused) => return Ok((uploaded, true, false)),
            // 409：同一个 vrev 只有本机写，云端已经有就是上一次写成了、没来得及记。
            Some(DeskPut::Written | DeskPut::Exists) => {
                c.service.vault_cloud_uploaded(&id, &vrev)?;
                uploaded += 1;
            }
        }
    }
    Ok((uploaded, false, false))
}

/// 一个 V 的全部版本：`vrev → [(键, 修订号)]`（分片也在，回收时一起删）。
type Versions = BTreeMap<String, Vec<(String, f64)>>;

/// 列 `<D>/v/` 的结果。
struct Listing {
    /// 每个 V 有第 0 片（提交点）的版本。
    complete: BTreeMap<String, Versions>,
    /// 只有分片、还没写第 0 片的版本（别的电脑正在传，或传到一半就被更新的版本取代了）。
    partial: BTreeMap<String, Versions>,
    /// 列出的全部键（上传时跳过已有的分片）。
    present: HashSet<String>,
}

fn list(c: &Ctx<'_>, reader: &PatientReader<'_>) -> Result<Listing, Failure> {
    let mut all: BTreeMap<String, Versions> = BTreeMap::new();
    let mut present = HashSet::new();
    for meta in reader.list(&vault_prefix(c.space_id)?)? {
        present.insert(meta.key.clone());
        let Some(k) = classify(c.space_id, &meta.key) else {
            continue;
        };
        if let DeskKeyKind::VaultItem(v, vrev) = k.kind {
            all.entry(v)
                .or_default()
                .entry(vrev)
                .or_default()
                .push((meta.key, meta.revision));
        }
    }
    let mut complete: BTreeMap<String, Versions> = BTreeMap::new();
    let mut partial: BTreeMap<String, Versions> = BTreeMap::new();
    for (v, versions) in all {
        for (vrev, keys) in versions {
            let done = keys.iter().any(|(k, _)| k.ends_with(vrev.as_str()));
            let into = if done { &mut complete } else { &mut partial };
            into.entry(v.clone()).or_default().insert(vrev, keys);
        }
    }
    Ok(Listing {
        complete,
        partial,
        present,
    })
}

/// 回收：本机已有最新版（或更新）的条目，删掉它在云端比最新版旧的完整版本；比本机版本旧、只写了一半的版本
/// （分片）也删掉。本机正在传的那一版（与本机版本相同）不动。
fn prune(c: &Ctx<'_>, listed: &Listing) -> Result<usize, Failure> {
    let known = c.service.vault_cloud_known()?;
    let mine: HashMap<String, String> = known
        .versions
        .into_iter()
        .map(|(id, vrev)| (c.keys.vault_item_hash(&id), vrev))
        .collect();
    let mut doomed: Vec<&Vec<(String, f64)>> = Vec::new();
    for (v, versions) in &listed.complete {
        let Some(top) = versions.keys().next_back() else {
            continue;
        };
        if mine.get(v).is_some_and(|local| local >= top) {
            doomed.extend(
                versions
                    .iter()
                    .filter(|(vrev, _)| *vrev != top)
                    .map(|(_, k)| k),
            );
        }
    }
    for (v, versions) in &listed.partial {
        if let Some(local) = mine.get(v) {
            doomed.extend(
                versions
                    .iter()
                    .filter(|(vrev, _)| *vrev < local)
                    .map(|(_, k)| k),
            );
        }
    }
    let mut pruned = 0;
    for keys in doomed {
        for (key, revision) in keys {
            if outbound::desk_remove(c.service, c.client, key, *revision)? == Sent::Paused {
                return Ok(pruned);
            }
        }
        pruned += 1;
    }
    Ok(pruned)
}

fn encode(id: &str, vrev: &str, from: &str, body: Option<&Body>) -> Vec<u8> {
    let doc = match body {
        None => json!({ "v": DOC_V, "id": id, "vrev": vrev, "from": from, "del": true }),
        Some(b) => json!({
            "v": DOC_V,
            "id": id,
            "vrev": vrev,
            "from": from,
            "del": false,
            "name": b.name,
            "kind": b.kind.as_str(),
            "n": to_base64url(&b.sealed.nonce),
            "c": to_base64url(&b.sealed.cipher),
        }),
    };
    serde_json::to_vec(&doc).unwrap_or_default()
}

/// 读出来的对象 → 交给服务层的版本。认不出（版本、字段、`id` 与键不符）的是 `None`。
fn decode(keys: &DeskKeys, v: &str, vrev: &str, plain: &[u8]) -> Option<Incoming> {
    let doc: Value = serde_json::from_slice(plain).ok()?;
    let o = doc.as_object()?;
    let id = o.get("id")?.as_str()?;
    let ok = o.get("v")?.as_u64()? == DOC_V
        && o.get("vrev")?.as_str()? == vrev
        && is_vrev(vrev)
        && !id.is_empty()
        && keys.vault_item_hash(id) == v;
    if !ok {
        return None;
    }
    let origin: String = o
        .get("from")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .take(MACHINE_NAME_MAX)
        .collect();
    let body = if o.get("del")?.as_bool()? {
        None
    } else {
        Some(Body {
            name: o.get("name")?.as_str()?.to_owned(),
            kind: Kind::parse(o.get("kind")?.as_str()?)?,
            sealed: Sealed {
                nonce: from_base64url(o.get("n")?.as_str()?)?,
                cipher: from_base64url(o.get("c")?.as_str()?)?,
            },
        })
    };
    Some(Incoming {
        item_id: id.to_owned(),
        vrev: vrev.to_owned(),
        origin,
        body,
    })
}

/// 设置页「多台电脑」的密钥库一行：`{items, pending}`；密钥库没接上、不可用时 `null`。
pub fn summary(service: &Service) -> Value {
    service
        .vault_cloud_summary()
        .ok()
        .flatten()
        .unwrap_or(Value::Null)
}
