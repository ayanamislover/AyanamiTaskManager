//! 发件表一行的读法（给 WI-07 的上传用）。
//!
//! `sync_outbox.tx_json` 是线上的事务记录（§5.8）。外置块（§5.11）的明文不在线上记录里，flush 时本机另存在
//! 同一个 JSON 的 `"$blocks"` 数组（下标 = 记录内的块序号 `k`），上传时写到 `o/<stream>/<q0>-<k>`，
//! 记录本身去掉这一项再进批。`$` 开头的键不会出现在线上格式里，解析方也不会把它当成未知字段带上传。

use atm_sync_protocol::desk::record::TxRecord;
use serde_json::Value;

use super::{internal, protocol};

/// 本机另存外置块明文的键。
pub const BLOCKS: &str = "$blocks";

/// 发件表的一行拆成线上记录与它的块明文（下标 = 块序号 `k`）。
pub fn wire(tx_json: &str) -> rusqlite::Result<(TxRecord, Vec<Vec<u8>>)> {
    let mut v: Value = serde_json::from_str(tx_json)
        .map_err(|e| internal("SYNC_OUTBOX", format!("tx_json：{e}")))?;
    let blocks = match v.as_object_mut().and_then(|m| m.remove(BLOCKS)) {
        None => Vec::new(),
        Some(Value::Array(xs)) => xs
            .into_iter()
            .map(|x| match x {
                Value::String(s) => Ok(s.into_bytes()),
                _ => Err(internal("SYNC_OUTBOX", "$blocks 的元素不是字符串")),
            })
            .collect::<rusqlite::Result<_>>()?,
        Some(_) => return Err(internal("SYNC_OUTBOX", "$blocks 不是数组")),
    };
    let rec = TxRecord::parse(&v).map_err(protocol)?;
    Ok((rec, blocks))
}
