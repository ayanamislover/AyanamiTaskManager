//! 第 I 部分对第 II 部分（同步与恢复码）的接触点（规格 §0.1 E1～E11）。
//!
//! 阶段 A 的代码只经这里与同步发生关系；第 II 部分以后怎么改，都只改这个 trait 的实现与阶段 B 的表，不回改阶段 A
//! 的代码。阶段 A 的实现是 [`PhaseA`]：全部空实现或固定默认值。
//!
//! | 编号 | 方法 | 阶段 A |
//! | ---- | ---- | ------ |
//! | E1 | [`SyncHooks::sync_on_write`] | 返回 `Ok`，不分配 `vrev`，不写同步表 |
//! | E2 | [`SyncHooks::sync_on_lk_rotate`] | 空实现（第 II 部分在这里重新加密 `vault_rekey_items`、重做 LK 的恢复封装，WI-11） |
//! | E3 | [`SyncHooks::sync_missing_key`] | 返回 `None`：只检查 `lk_active` |
//! | E4 | keyring 的其余顶层字段 | `atm_vault::keyring::Keyring` 原样写回，不在这里 |
//! | E5 | [`SyncHooks::sync_on_history_delete`] | 空实现（清理只删 `pinned = 0`，阶段 A 不置 1） |
//! | E6 | [`SyncHooks::sync_item_hint`] | 返回 `None`：只报 `MISSING_ITEM` |
//! | E7 | 预留列与枚举值 | 阶段 A 只写 `LOCAL` / `NULL` / `OVERWRITTEN` / `DELETED`；[`super::check_invariants`] 断言 |
//! | E9 | [`SyncHooks::sync_history_tomb`] | `false` |
//! | E10 | [`SyncHooks::sync_restore_target`] | `None`：历史恢复总是 `LOCAL` 写入 |
//! | E11 | [`SyncHooks::sync_status`] | 空：状态里没有第 II 部分的项与 `gen` |

use atm_domain::error::DomainError;
use rusqlite::Transaction;

/// 一次本机写入（§6.1 第 2、5 步交给 E1 的「改动」）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteChange {
    pub item_id: String,
    pub kind: WriteKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteKind {
    Create,
    Update,
    Delete,
}

/// 历史恢复的同步分支结果（E10，第 II 部分才有值）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreTarget {
    /// 恢复成新 ID 的本机条目（墓碑在、同步没开）。
    NewLocalId,
}

/// E6 的同步提示：绑定的条目还在下载。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemHint {
    Syncing,
}

pub trait SyncHooks: Send + Sync {
    /// E1：本机写入事务里，§6.1 第 2、5 步。
    fn sync_on_write(
        &self,
        _tx: &Transaction<'_>,
        _change: &WriteChange,
    ) -> Result<(), DomainError> {
        Ok(())
    }

    /// E2：LK 轮换事务里（§4.4），密文已换成新版本、`lk_active` 已改之后调用。也是「`lk_ver` 变化时重做 LK 恢复
    /// 封装」的钩子（WI-11 实现）。
    fn sync_on_lk_rotate(
        &self,
        _tx: &Transaction<'_>,
        _old_ver: u32,
        _new_ver: u32,
    ) -> Result<(), DomainError> {
        Ok(())
    }

    /// E3：启动检查里除 `lk_active` 之外按 `vault_meta.sstate` 必须在 keyring 里的钥匙；缺了返回缺的类别
    /// （诊断用，不含钥匙）。
    fn sync_missing_key(
        &self,
        _tx: &Transaction<'_>,
        _keyring: &atm_vault::keyring::Keyring,
    ) -> Result<Option<&'static str>, DomainError> {
        Ok(None)
    }

    /// E5：删除历史行的同一事务里。
    fn sync_on_history_delete(
        &self,
        _tx: &Transaction<'_>,
        _history_ids: &[String],
    ) -> Result<(), DomainError> {
        Ok(())
    }

    /// E6：条目不在本机时的同步提示。
    fn sync_item_hint(
        &self,
        _tx: &Transaction<'_>,
        _item_id: &str,
    ) -> Result<Option<ItemHint>, DomainError> {
        Ok(None)
    }

    /// E9：`GET /history?deleted=1` 里这个条目是不是墓碑。
    fn sync_history_tomb(
        &self,
        _tx: &Transaction<'_>,
        _item_id: &str,
    ) -> Result<bool, DomainError> {
        Ok(false)
    }

    /// E10：历史恢复事务里的同步分支。
    fn sync_restore_target(
        &self,
        _tx: &Transaction<'_>,
        _item_id: &str,
    ) -> Result<Option<RestoreTarget>, DomainError> {
        Ok(None)
    }

    /// E11：状态接口的同步部分（状态码）。
    fn sync_status(&self, _tx: &Transaction<'_>) -> Result<Vec<&'static str>, DomainError> {
        Ok(Vec::new())
    }

    /// 第 II 部分接上之后为 `true`：E7 的「阶段 A 只写 LOCAL / NULL / OVERWRITTEN / DELETED」断言随之关闭。
    fn phase_b(&self) -> bool {
        false
    }
}

/// 阶段 A：全部空实现。
#[derive(Clone, Copy, Debug, Default)]
pub struct PhaseA;

impl SyncHooks for PhaseA {}
