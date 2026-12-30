//! 对手机中继的唯一出口（WI-03；用户决定 ATM-D-794：库里有未经 ATM 的直接修改时，同步出站整体暂停，手机同步
//! 也停）。
//!
//! 中继上的写、删只有这里能做（`tests/guards.rs` 守着：别处出现写中继、删中继的调用即红）。暂停只在这里判断，
//! 判据只有一个全局标志（`Service::sync_paused`），业务路径不判断。每个**逻辑**出站操作（写一个对象、删一个对象）
//! 之前查一次；暂停时一个请求都不发：
//!
//! ```text
//! 项目快照、head、删项目文档   暂停 → 不写不删，本次发布到此为止，发布缓存不动
//! 命令回执、删命令             暂停 → 不写不删，命令留在中继上、不记已处理，解除后再处理（幂等身份不变）
//! 清旧回执                     暂停 → 不删，不记清理时间
//! 本机在场                     暂停 → 不写
//! 重置配对：清空旧空间、写撤销   不查（用户发起的安全操作，只删数据或只写本机身份，不来自库内容）
//! 机器空间（WI-07）的批与外置块  暂停 → 不写，发件记录留在 PENDING，解除后照常上传
//! 机器空间的代码占位与项目清单   暂停 → 不写（WI-09 开启同步时写；内容是项目 ID 与代码）
//! 机器空间的名册                 不查（加入、开启时登记本机身份，只有机器号、设备 ID、名字与版本）
//! 机器空间里密钥库条目的版本     暂停 → 不写，条目留在待传（ATM-D-797，`desk_vault`；值是 VK 密文）
//! 删密钥库条目的旧版本           暂停 → 不删（回收只在出站没暂停时做）
//! 随任务带过去的代码             暂停 → 不写不删，留在待传（ADR-021 第 4 节，`desk_code`）
//! ```
//!
//! 一个逻辑操作通过检查之后完整做完：它的载荷在检查之前就定了，分片、409 重试、删多余旧分片都只是这一次写的
//! 提交过程（`SpaceStore::write_object` 先写 1..n-1 片、最后写第 0 片），中途停下反而会让手机上的对象读不出来。
//!
//! 为什么「写之前查一次」就够（不需要内容与标志在同一个读快照里）：未经 ATM 的修改与它留下的证据（`sync_dirty`
//! 的外部行、`sync_touch`）在同一个事务里提交，证据只增不减，直到用户在宿主里解除（WI-11）。一份要写出去的
//! 内容，它的每个值——数据库行、从行派生的值、派单器内存里由行算出来的状态——都来自写之前某个时刻的读取。如果
//! 某次读取看到了外部修改，那次修改就提交在这次读取之前，也就在写之前的那次检查之前，检查一定看到它的证据。
//! 所以检查为假时，写出去的内容里没有外部修改。证据覆盖哪些表见 `atm_store::sync_schema::WATCHED`。
//!
//! 解除（删掉证据）会打破「只增不减」。WI-11 的约束：解除只在宿主进程里做，先停下手机出站、等在途的发布与命令
//! 处理结束，提交后让派生缓存失效，再恢复出站、重新扫描命令并全量重发（见 `atm_store::sync::withheld`）。CLI、
//! MCP 桥经宿主 HTTP 写入，不是独立写者；别的进程只会增加证据。
//!
//! 从未开启多机捕获的库标志永远为假，这里不改变任何输出。

use atm_service::write::Service;
use atm_sync_protocol::desk::envelope::SealedV2;
use atm_sync_protocol::keys::space_prefix;
use serde_json::Value;

use crate::errors::Failure;
use crate::host::Host;
use crate::relay::{Patient, RelayClient};
use crate::snapshot::reader;
use crate::space::SpaceStore;

/// 此刻同步出站是否整体暂停。
pub fn paused(host: &Host) -> Result<bool, Failure> {
    Ok(host.service()?.sync_paused(&reader())?)
}

/// 一次出站操作的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Sent {
    Done,
    /// 同步已暂停：一个请求都没发。
    Paused,
}

fn gated(host: &Host, op: impl FnOnce() -> Result<(), Failure>) -> Result<Sent, Failure> {
    if paused(host)? {
        return Ok(Sent::Paused);
    }
    op()?;
    Ok(Sent::Done)
}

/// 写一个项目快照。
pub fn project(host: &Host, store: &SpaceStore, hash: &str, doc: &Value) -> Result<Sent, Failure> {
    gated(host, || Ok(store.write_project(hash, doc)?))
}

/// 删一个项目文档（项目不再活动）。
pub fn retract_project(host: &Host, store: &SpaceStore, hash: &str) -> Result<Sent, Failure> {
    gated(host, || Ok(store.delete_project(hash)?))
}

/// 写 head。
pub fn head(host: &Host, store: &SpaceStore, doc: &Value) -> Result<Sent, Failure> {
    gated(host, || Ok(store.write_head(doc)?))
}

/// 写命令回执。
pub fn ack(host: &Host, store: &SpaceStore, ack: &Value) -> Result<Sent, Failure> {
    gated(host, || Ok(store.write_ack(ack)?))
}

/// 删一条命令（回执写完、或回执早已写过）。
pub fn remove_command(host: &Host, store: &SpaceStore, id: &str) -> Result<Sent, Failure> {
    gated(host, || Ok(store.delete_command(id)?))
}

/// 删一条旧回执（按天清理）。
pub fn remove_ack(host: &Host, store: &SpaceStore, id: &str) -> Result<Sent, Failure> {
    gated(host, || Ok(store.delete_ack(id)?))
}

/// 本机在场（只有设备身份与状态）。
pub fn device(host: &Host, store: &SpaceStore, doc: &Value) -> Result<Sent, Failure> {
    gated(host, || Ok(store.write_device(doc)?))
}

/// 重置配对时写进旧空间的撤销记录（只有本机身份）。不查暂停：用户发起的安全操作，不来自库内容。
pub fn revoked(store: &SpaceStore, doc: &Value) -> Result<(), Failure> {
    store.write_revoked(doc)?;
    Ok(())
}

/// 重置配对时删掉旧空间前缀下的全部文档（含分片），返回删掉的个数。不查暂停：用户发起的安全操作，只删不写。
pub fn purge_space(client: &RelayClient, space_id: &str) -> Result<u64, Failure> {
    let mut removed = 0;
    for meta in client.list_documents(&space_prefix(space_id)?)? {
        match client.delete_document(&meta.key, meta.revision) {
            Ok(true) => removed += 1,
            Ok(false) => {}
            Err(e) if e.status == 409 => {
                if let Some(current) = client.get_document(&meta.key, None)?
                    && client.delete_document(&meta.key, current.meta.revision)?
                {
                    removed += 1;
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(removed)
}

/// 机器空间（WI-07）：此刻出站是否整体暂停。判据与手机同步相同。
pub fn desk_paused(service: &Service) -> Result<bool, Failure> {
    Ok(service.sync_paused(&reader())?)
}

/// 机器空间写一个不可变对象的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum DeskPut {
    Written,
    /// 第 0 片 409：这个键上已经有对象，由调用方读回比较。
    Exists,
    /// 同步已暂停：一个请求都没发。
    Paused,
}

/// 机器空间（WI-07）：写一个不可变对象（批、外置块；CAS 0）。先写 1..n-1 片、最后写第 0 片（提交点，§5.1）。
/// 分片键带密文摘要，分片 409 就是同样的密文已经在了。
pub fn desk_object(
    service: &Service,
    client: &RelayClient,
    sealed: &SealedV2,
) -> Result<DeskPut, Failure> {
    if desk_paused(service)? {
        return Ok(DeskPut::Paused);
    }
    for part in &sealed.shards {
        match client.put_document(&part.key, 0.0, &part.data) {
            Ok(_) => {}
            Err(e) if e.status == 409 => {}
            Err(e) => return Err(e.into()),
        }
    }
    match client.put_document(&sealed.head.key, 0.0, &sealed.head.data) {
        Ok(_) => Ok(DeskPut::Written),
        Err(e) if e.status == 409 => Ok(DeskPut::Exists),
        Err(e) => Err(e.into()),
    }
}

/// 机器空间（密钥库上云 ATM-D-797、随任务带过去的代码 ADR-021）：写一个确定封装的不可变对象，`present` 里已有的分片
/// 不再写（上一轮写到一半被限流、断网或用完请求额度时，下一轮从断的地方接着写）。第 0 片仍然最后写，是提交点；它已经
/// 在就是 [`DeskPut::Exists`]，一个请求都不发。`budget` 是这一轮还能发的写请求数，每发一个减一；用完时还没写到第 0
/// 片就返回 `None`（这个对象下一轮接着写）。
///
/// 经 [`Patient`] 写：限流时有界地等、重发同一个请求（同样的 CAS 0 与内容）；每次重发前再看一次出站暂停，暂停了
/// 就不重发。预算按写出去的请求算，等待重发不另扣。
pub fn desk_object_missing(
    service: &Service,
    relay: &Patient<'_>,
    sealed: &SealedV2,
    present: &std::collections::HashSet<String>,
    budget: &mut usize,
) -> Result<Option<DeskPut>, Failure> {
    if desk_paused(service)? {
        return Ok(Some(DeskPut::Paused));
    }
    if present.contains(&sealed.head.key) {
        return Ok(Some(DeskPut::Exists));
    }
    let still = || !desk_paused(service).unwrap_or(true);
    for part in sealed.shards.iter().filter(|p| !present.contains(&p.key)) {
        if *budget == 0 {
            return Ok(None);
        }
        *budget -= 1;
        match relay.put_document(&part.key, 0.0, &part.data, still) {
            Ok(_) => {}
            Err(e) if e.status == 409 => {}
            Err(e) => return Err(e.into()),
        }
    }
    if *budget == 0 {
        return Ok(None);
    }
    if desk_paused(service)? {
        return Ok(Some(DeskPut::Paused));
    }
    *budget -= 1;
    match relay.put_document(&sealed.head.key, 0.0, &sealed.head.data, still) {
        Ok(_) => Ok(Some(DeskPut::Written)),
        Err(e) if e.status == 409 => Ok(Some(DeskPut::Exists)),
        Err(e) => Err(e.into()),
    }
}

/// 机器空间（密钥库上云 ATM-D-797、随任务带过去的代码 ADR-021）：删一个对象（密钥库条目被取代的旧版本、取走了的
/// 代码，及其分片）。按列出时的修订号条件删除；已经不在（404）、或修订号变了（409）都当作不用再删。经 [`Patient`]
/// 删：限流时有界地等、重发同一个条件删除，重发前再看一次出站暂停。
pub fn desk_remove(
    service: &Service,
    relay: &Patient<'_>,
    key: &str,
    revision: f64,
) -> Result<Sent, Failure> {
    if desk_paused(service)? {
        return Ok(Sent::Paused);
    }
    match relay.delete_document(key, revision, || !desk_paused(service).unwrap_or(true)) {
        Ok(_) => Ok(Sent::Done),
        Err(e) if e.status == 409 => Ok(Sent::Done),
        Err(e) => Err(e.into()),
    }
}

/// 机器空间（WI-09）：按修订号 CAS 写名册（`expected_revision` 为 0 是新建）。返回 `false` 表示 409（名册被别人
/// 改过，调用方重读再试）。不查暂停：名册里只有本机身份，不来自库内容。
pub fn desk_roster(
    client: &RelayClient,
    sealed: &SealedV2,
    expected_revision: f64,
) -> Result<bool, Failure> {
    match client.put_document(&sealed.head.key, expected_revision, &sealed.head.data) {
        Ok(_) => Ok(true),
        Err(e) if e.status == 409 => Ok(false),
        Err(e) => Err(e.into()),
    }
}
