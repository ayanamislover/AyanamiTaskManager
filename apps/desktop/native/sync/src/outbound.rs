//! 发往手机的唯一出口（WI-03 评审 R5-P1-02、R5-P1-03；用户决定：手机同步同样遵守「直接改库不同步」）。
//!
//! 写进中继的东西只有这里能写：项目快照、head、命令回执、本机在场、撤销记录（`tests/guards.rs` 守着：别处出现
//! `write_head(`、`write_project(`、`write_ack(`、`write_device(`、`write_revoked(`、`write_object(`、
//! `put_document(` 即红）。暂扣的判断只在这里做，业务路径不各自判断：
//!
//! ```text
//! 项目快照   内容与暂扣集合在同一个读快照里读（read → Witnessed）；读到的项目暂扣 → 不写，撤下已发布的文档
//! head       此刻暂扣的项目条目去掉，它们已发布的文档一并撤下（新近暂扣、还没轮到重建的项目）
//! 命令回执   命令所属项目执行前或发出前暂扣、或中间有过解除 → 换成固定的「项目暂扣中」，不带任何业务字段
//! 在场、撤销 只有设备身份，原样写
//! ```
//!
//! 为什么回执用「前后各查一次 + 解除计数」而不是同一个读快照：命令要写库，没法放进只读事务。外部改库只会增加
//! 暂扣行（触发器与业务修改同一个事务提交），所以执行中读到的外部修改，发出前再查一次一定看得到；暂扣行只会被
//! 本进程的用户出口删掉，删的时候递增 `atm_store::sync::release_generation`，前后不一致就按暂扣处理。
//!
//! 从未开启多机捕获的库暂扣集合永远为空，这里的过滤不改变任何输出。

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::errors::Failure;
use crate::host::Host;
use crate::snapshot::reader;
use crate::space::SpaceStore;
use crate::time::iso;

/// 回执里代替一切业务内容的错误码。
pub const WITHHELD: &str = "PROJECT_WITHHELD";
const WITHHELD_MESSAGE: &str = "这个项目在电脑上暂停同步，命令没有回传结果。请在电脑上处理后再试。";

/// 与内容同一个读快照里看到的暂扣项目（代码）。只能由 [`read`] 造出来。
pub struct Witnessed<T> {
    pub value: T,
    held: BTreeSet<String>,
}

/// 在同一个只读快照里读暂扣集合与 `f` 读的内容（`f` 经服务层读接口读的都落在这个快照上）。
pub fn read<T>(
    host: &Host,
    f: impl FnOnce() -> Result<T, Failure>,
) -> Result<Witnessed<T>, Failure> {
    let service = host.service()?;
    service.read_consistent(|| -> Result<Witnessed<T>, Failure> {
        let held = service.sync_withheld_projects(&reader())?;
        let value = f()?;
        Ok(Witnessed { value, held })
    })?
}

/// 此刻暂扣的项目代码（发出前的复查与命令执行前的检查）。
fn held_now(host: &Host) -> Result<BTreeSet<String>, Failure> {
    Ok(host.service()?.sync_withheld_projects(&reader())?)
}

/// 项目快照的结果。
pub enum Sent {
    Written,
    /// 与已发布的相同，没写。
    Unchanged,
    /// 项目暂扣：没写，已发布的文档撤下了。
    Withheld,
}

/// 写一个项目快照。`doc` 由 `read` 读到的内容生成；读它的那个快照里项目暂扣 → 不写，撤下这个项目已发布的文档
/// （即使内容没变）。`unchanged`：与已发布的相同，不暂扣时不写。
pub fn project<T>(
    store: &SpaceStore,
    code: &str,
    hash: &str,
    read: &Witnessed<T>,
    doc: &Value,
    unchanged: bool,
) -> Result<Sent, Failure> {
    if read.held.contains(code) {
        store.delete_project(hash)?;
        return Ok(Sent::Withheld);
    }
    if unchanged {
        return Ok(Sent::Unchanged);
    }
    store.write_project(hash, doc)?;
    Ok(Sent::Written)
}

/// head 里的项目条目，已去掉此刻暂扣的项目。只能由 [`head_projects`] 造出来，[`head`] 只收它。
pub struct HeadProjects(Vec<Value>);

impl HeadProjects {
    pub fn entries(&self) -> Vec<Value> {
        self.0.clone()
    }
}

/// head 的项目条目：`published` 是 `(项目代码, 文档 hash, head 条目)`。此刻暂扣的项目去掉、它已发布的文档撤下
/// （新近暂扣、还没轮到重建的项目）；返回留下的条目与被撤下的项目代码（调用方把它们从发布缓存里去掉，解除后
/// 按新项目重新发布）。
pub fn head_projects(
    host: &Host,
    store: &SpaceStore,
    published: Vec<(String, String, Value)>,
) -> Result<(HeadProjects, Vec<String>), Failure> {
    let held = held_now(host)?;
    let mut kept = Vec::new();
    let mut retracted = Vec::new();
    for (code, hash, entry) in published {
        if held.contains(&code) {
            store.delete_project(&hash)?;
            retracted.push(code);
        } else {
            kept.push(entry);
        }
    }
    Ok((HeadProjects(kept), retracted))
}

/// 写 head。`doc` 由 `projects` 的条目生成。
pub fn head(store: &SpaceStore, projects: &HeadProjects, doc: &Value) -> Result<(), Failure> {
    let _ = projects;
    store.write_head(doc)?;
    Ok(())
}

/// 此刻的解除计数（`atm_store::sync::release_generation`，经服务层）。
pub fn generation_now(host: &Host) -> Result<u64, Failure> {
    Ok(host.service()?.sync_release_generation())
}

/// 命令执行前：命令所属项目此刻暂扣就不执行，直接回「项目暂扣中」。
pub fn command_admitted(host: &Host, project: Option<&str>) -> Result<bool, Failure> {
    Ok(match project {
        Some(code) => !held_now(host)?.contains(code),
        None => true,
    })
}

/// 写命令回执。`generation` 是执行前记下的 [`generation_now`]。命令所属项目此刻暂扣、或者
/// 中间有过解除，就换成只带命令 ID、时间与固定错误的回执。
pub fn ack(
    host: &Host,
    store: &SpaceStore,
    project: Option<&str>,
    generation: u64,
    ack: &Value,
) -> Result<(), Failure> {
    let withheld = match project {
        Some(code) => held_now(host)?.contains(code) || generation_now(host)? != generation,
        None => false,
    };
    if withheld {
        store.write_ack(&withheld_ack(&ack["id"], host.now_ms()))?;
    } else {
        store.write_ack(ack)?;
    }
    Ok(())
}

/// 「项目暂扣中」的回执：只有命令 ID、时间与固定错误，没有任何业务字段。
pub fn withheld_ack(id: &Value, now_ms: i64) -> Value {
    json!({
        "v": 1, "id": id, "at": iso(now_ms), "ok": false,
        "error": { "code": WITHHELD, "message": WITHHELD_MESSAGE },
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
