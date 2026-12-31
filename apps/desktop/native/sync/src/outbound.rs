//! 机器空间写中继的三种操作：写一个不可变对象、接着写一个没写完的对象、按修订号删一个对象。

use atm_sync_protocol::desk::envelope::SealedV2;

use crate::errors::Failure;
use crate::relay::{Patient, RelayClient};

/// 写一个不可变对象（批、外置块；CAS 0）。先写 1..n-1 片、最后写第 0 片（提交点，§5.1）。分片键带密文摘要，分片 409
/// 就是同样的密文已经在了。返回 `false` 表示第 0 片 409：这个键上已经有对象，由调用方读回比较。
pub fn desk_object(client: &RelayClient, sealed: &SealedV2) -> Result<bool, Failure> {
    for part in &sealed.shards {
        match client.put_document(&part.key, 0.0, &part.data) {
            Ok(_) => {}
            Err(e) if e.status == 409 => {}
            Err(e) => return Err(e.into()),
        }
    }
    match client.put_document(&sealed.head.key, 0.0, &sealed.head.data) {
        Ok(_) => Ok(true),
        Err(e) if e.status == 409 => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// 密钥库上云（ATM-D-797）、随任务带过去的代码（ADR-021）：写一个确定封装的不可变对象，`present` 里已有的分片不再写
/// （上一轮写到一半被限流、断网或用完请求额度时，下一轮从断的地方接着写）。第 0 片仍然最后写，是提交点；它已经在，就
/// 一个请求都不发。`budget` 是这一轮还能发的写请求数，每发一个减一；用完时还没写到第 0 片就返回 `false`（这个对象
/// 下一轮接着写）。
///
/// 经 [`Patient`] 写：限流时有界地等、重发同一个请求（同样的 CAS 0 与内容）。预算按写出去的请求算，等待重发不另扣。
pub fn desk_object_missing(
    relay: &Patient<'_>,
    sealed: &SealedV2,
    present: &std::collections::HashSet<String>,
    budget: &mut usize,
) -> Result<bool, Failure> {
    if present.contains(&sealed.head.key) {
        return Ok(true);
    }
    let shards = sealed.shards.iter().filter(|p| !present.contains(&p.key));
    for part in shards.chain([&sealed.head]) {
        if *budget == 0 {
            return Ok(false);
        }
        *budget -= 1;
        match relay.put_document(&part.key, 0.0, &part.data) {
            Ok(_) => {}
            Err(e) if e.status == 409 => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

/// 密钥库上云、随任务带过去的代码：删一个对象（密钥库条目被取代的旧版本、取走了的代码，及其分片）。按列出时的修订号
/// 条件删除；已经不在（404）、或修订号变了（409）都当作不用再删。经 [`Patient`] 删：限流时有界地等、重发同一个条件
/// 删除。
pub fn desk_remove(relay: &Patient<'_>, key: &str, revision: f64) -> Result<(), Failure> {
    match relay.delete_document(key, revision) {
        Ok(_) => Ok(()),
        Err(e) if e.status == 409 => Ok(()),
        Err(e) => Err(e.into()),
    }
}
