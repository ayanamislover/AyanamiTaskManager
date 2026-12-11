//! 发往手机的唯一出口（WI-03；用户决定 ATM-D-794：库里有外部直接改库留下的标脏时，同步出站整体暂停，手机同步
//! 也停）。
//!
//! 写进中继的东西只有这里能写：项目快照、head、命令回执、本机在场、撤销记录（`tests/guards.rs` 守着：别处出现
//! 这些写法即红）。暂停只在这里判断，判据只有一个全局标志（`Service::sync_paused`），业务路径不判断：
//!
//! ```text
//! 项目快照、head   每次写之前查一次；暂停 → 不写，本次发布到此为止
//! 命令回执         执行前查一次（暂停 → 不执行），写之前再查一次；任一次暂停 → 换成固定的「同步已暂停」
//! 在场、撤销       只有设备身份，原样写
//! ```
//!
//! 为什么「写之前查一次」就够（不需要内容与标志在同一个读快照里）：外部改库与它的标脏在同一个事务里提交，标脏
//! 只增不减，直到用户在宿主里解除（WI-11）。一份要写出去的内容，它的每个值——数据库行、从行派生的值、派单器
//! 内存里由行算出来的状态——都来自写之前某个时刻的读取。如果某次读取看到了外部修改，那次修改就提交在这次读取之前，
//! 也就在写之前的那次检查之前，检查一定看到它的标脏。所以检查为假时，写出去的内容里没有外部修改。
//!
//! 解除（删掉标脏）会打破「只增不减」。WI-11 的约束：解除只在宿主进程里做，先停下手机出站、等在途的发布与命令
//! 处理结束，提交后让派生缓存失效，再恢复出站并全量重发（见 `atm_store::sync::withheld`）。CLI、MCP 桥经宿主
//! HTTP 写入，不是独立写者；别的进程只会增加标脏。
//!
//! 从未开启多机捕获的库标志永远为假，这里不改变任何输出。

use serde_json::{Value, json};

use crate::errors::Failure;
use crate::host::Host;
use crate::snapshot::reader;
use crate::space::SpaceStore;
use crate::time::iso;

/// 回执里代替一切业务内容的错误码。
pub const PAUSED: &str = "SYNC_PAUSED";
const PAUSED_MESSAGE: &str =
    "电脑上的同步已暂停，命令没有执行或没有回传结果。请在电脑上处理后再试。";

/// 此刻同步出站是否整体暂停。
pub fn paused(host: &Host) -> Result<bool, Failure> {
    Ok(host.service()?.sync_paused(&reader())?)
}

/// 一次写的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    Written,
    /// 同步已暂停：没写。
    Paused,
}

/// 写一个项目快照（写之前查暂停）。
pub fn project(host: &Host, store: &SpaceStore, hash: &str, doc: &Value) -> Result<Sent, Failure> {
    if paused(host)? {
        return Ok(Sent::Paused);
    }
    store.write_project(hash, doc)?;
    Ok(Sent::Written)
}

/// 写 head（写之前查暂停）。
pub fn head(host: &Host, store: &SpaceStore, doc: &Value) -> Result<Sent, Failure> {
    if paused(host)? {
        return Ok(Sent::Paused);
    }
    store.write_head(doc)?;
    Ok(Sent::Written)
}

/// 写命令回执（写之前查暂停）：暂停时换成只有命令 ID、时间与固定错误的回执。
pub fn ack(host: &Host, store: &SpaceStore, ack: &Value) -> Result<Sent, Failure> {
    if paused(host)? {
        store.write_ack(&paused_ack(&ack["id"], host.now_ms()))?;
        return Ok(Sent::Paused);
    }
    store.write_ack(ack)?;
    Ok(Sent::Written)
}

/// 「同步已暂停」的回执：只有命令 ID、时间与固定错误，没有任何业务字段。
pub fn paused_ack(id: &Value, now_ms: i64) -> Value {
    json!({
        "v": 1, "id": id, "at": iso(now_ms), "ok": false,
        "error": { "code": PAUSED, "message": PAUSED_MESSAGE },
    })
}

/// 本机在场（只有设备身份与状态）。
pub fn device(store: &SpaceStore, doc: &Value) -> Result<(), Failure> {
    store.write_device(doc)?;
    Ok(())
}

/// 撤销记录（只有本机身份）。
pub fn revoked(store: &SpaceStore, doc: &Value) -> Result<(), Failure> {
    store.write_revoked(doc)?;
    Ok(())
}
