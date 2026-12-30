//! 加密密钥库的服务（ADR-020；规格 docs/secrets-vault.md 第 I 部分；WI-01）。
//!
//! - [`Vault`]：keyring 的持有者。打开时做 DPAPI 自检、读 keyring；任何一步不通过，整个密钥库不可用
//!   （`VAULT_UNAVAILABLE`），**绝不退回明文**。DPAPI 由宿主注入（`atm_sync::dpapi` 带上
//!   `atm_vault::limits::KEYRING_ENTROPY`）。
//! - 钥匙的两步（§3.2）：新 LK 先落盘进 keyring，再由一个库事务激活（`vault_local.lk_active`）。库里引用的钥匙
//!   一定在 keyring 里；反过来 keyring 可以多出没被引用的钥匙。
//! - 写入只经 `store.write`：密钥库服务**不产生事件、不进全局流与搜索、不写幂等回执**（§3.3；守卫在
//!   `tests/vault_outflow.rs`）。错误只带允许字段（§6.14）。
//! - 每个写事务末尾检查 I6 与 E7（[`check_invariants`]）。
//!
//! 上云（ATM-D-797 的最小实现）：[`cloud`]——E1、E11 接上电脑同步通道，上传时 LK → VK、接收时 VK → LK。
//!
//! 子模块：[`items`] 条目，[`restore`] 历史恢复，[`views`] 状态、已删除条目与使用记录的读，[`keys`] LK 的初始化与
//! 轮换，[`cleanup`] 保留与清理（系统任务 `vault.cleanup`），[`audit`] 使用记录，[`hooks`] 第 II 部分的接触点，[`allowed`] 允许字段（错误只经它构造）。
//! 运行器（WI-03）：[`grants`] 授权命令，[`runs`] 起运行（§6.7 第 1～9 步），[`run_views`] 状态、输出、取消与回收。

pub mod access;
pub mod allowed;
pub mod audit;
pub mod cleanup;
pub mod cloud;
pub mod grants;
pub mod hooks;
pub mod items;
pub mod keys;
pub mod restore;
pub mod reveal;
pub mod run_views;
pub mod runs;
pub mod views;

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use atm_domain::error::{DomainError, ErrorCode};
use atm_vault::keyfile::{KeyringError, KeyringFile, Sealer, self_test};
use atm_vault::keyring::Keyring;
use atm_vault::secret::Key32;
use rusqlite::{OptionalExtension, Transaction};

use crate::write::Service;
use hooks::SyncHooks;

/// 不可用的类别（诊断用；不含钥匙）。界面经 `error.reason` 显示。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// 宿主没有接上密钥库（不是 Windows、测试没配）。
    NotConfigured,
    /// DPAPI 自检没通过。
    Dpapi,
    /// keyring 文件在，但这个 Windows 账户解不开（换了用户或电脑、文件被改）。
    KeyringUnsealable,
    /// keyring 解得开，内容不是合法的 keyring。
    KeyringCorrupt,
    /// keyring 文件读不了。
    KeyringUnreadable,
    /// 库里引用的 LK 不在 keyring 里。
    MissingLk,
    /// E3：第 II 部分要求的钥匙不在 keyring 里。
    MissingSyncKey,
}

impl Unavailable {
    pub const fn reason(self) -> &'static str {
        match self {
            Unavailable::NotConfigured => "VAULT_NOT_CONFIGURED",
            Unavailable::Dpapi => "VAULT_DPAPI_UNAVAILABLE",
            Unavailable::KeyringUnsealable => "VAULT_KEYRING_UNSEALABLE",
            Unavailable::KeyringCorrupt => "VAULT_KEYRING_CORRUPT",
            Unavailable::KeyringUnreadable => "VAULT_KEYRING_UNREADABLE",
            Unavailable::MissingLk => "VAULT_KEY_MISSING",
            Unavailable::MissingSyncKey => "VAULT_KEY_MISSING",
        }
    }

    pub fn error(self) -> DomainError {
        allowed::error(
            ErrorCode::VAULT_UNAVAILABLE,
            if cfg!(windows) {
                "密钥库当前不可用（Windows 数据保护或本机钥匙不可用），没有做任何改动"
            } else {
                "密钥库只在 Windows 上可用，没有做任何改动"
            },
            Some(self.reason()),
            Vec::new(),
        )
    }
}

enum KeyState {
    Ready(Keyring),
    Unavailable(Unavailable),
}

/// 一台电脑的密钥库钥匙：`<数据目录>/vault/keyring.dpapi` 与它在内存里的样子。
pub struct Vault {
    file: KeyringFile,
    state: Mutex<KeyState>,
    /// 密钥库的写入一个接一个做：取钥匙快照、落盘新钥匙、库事务之间不让别的写入或轮换插进来。
    ops: Mutex<()>,
    hooks: Arc<dyn SyncHooks>,
    /// 运行器（WI-03）：宿主环境、本宿主的运行（输出环、取消）、并发名额。
    pub(crate) runs: runs::Runs,
}

impl Vault {
    /// 打开（宿主启动时）。`dir` 是 `<数据目录>/vault`；`sealer` 是绑定了 keyring 用途的 DPAPI。
    /// 不建目录、不写文件：第一次写入条目时才生成 LK。
    pub fn open(dir: &Path, sealer: Box<dyn Sealer>) -> Self {
        Self::open_with_hooks(dir, sealer, Arc::new(cloud::DeskLink))
    }

    /// 同 [`Vault::open`]，换掉第 II 部分的接触点（第 II 部分接线、用例）。
    pub fn open_with_hooks(dir: &Path, sealer: Box<dyn Sealer>, hooks: Arc<dyn SyncHooks>) -> Self {
        let file = KeyringFile::new(dir, sealer);
        let state = if !self_test(file.sealer()) {
            KeyState::Unavailable(Unavailable::Dpapi)
        } else {
            match file.load() {
                Ok(Some(k)) => KeyState::Ready(k),
                Ok(None) => KeyState::Ready(Keyring::empty()),
                Err(KeyringError::Unsealable) => {
                    KeyState::Unavailable(Unavailable::KeyringUnsealable)
                }
                Err(KeyringError::Corrupt) => KeyState::Unavailable(Unavailable::KeyringCorrupt),
                Err(KeyringError::Io(_) | KeyringError::Protect) => {
                    KeyState::Unavailable(Unavailable::KeyringUnreadable)
                }
            }
        };
        Self {
            file,
            state: Mutex::new(state),
            ops: Mutex::new(()),
            hooks,
            runs: runs::Runs::default(),
        }
    }

    /// 打开时就不可用的原因；`None` 是可用（库里引用的钥匙在不在，要到用的时候按库核对）。
    pub fn unavailable(&self) -> Option<Unavailable> {
        match &*lock(&self.state) {
            KeyState::Ready(_) => None,
            KeyState::Unavailable(u) => Some(*u),
        }
    }

    pub fn keyring_path(&self) -> std::path::PathBuf {
        self.file.path()
    }

    pub(crate) fn hooks(&self) -> Arc<dyn SyncHooks> {
        self.hooks.clone()
    }

    pub(crate) fn serialize(&self) -> MutexGuard<'_, ()> {
        lock(&self.ops)
    }

    /// keyring 里全部 LK 的一份副本（交给写事务；离开作用域清零）。
    pub(crate) fn snapshot(&self) -> Result<Keys, DomainError> {
        match &*lock(&self.state) {
            KeyState::Unavailable(u) => Err(u.error()),
            KeyState::Ready(k) => Ok(Keys(
                k.lk_versions()
                    .into_iter()
                    .filter_map(|v| k.lk(v).map(|key| (v, key.duplicate())))
                    .collect(),
            )),
        }
    }

    /// §3.2 第 1 步：生成一把新 LK，版本号 = keyring 里已有的最大 `ver` + 1，**先落盘**；返回版本号。
    /// 落盘失败时内存里也不留它（与磁盘一致）。
    pub(crate) fn add_lk(&self) -> Result<u32, DomainError> {
        let mut state = lock(&self.state);
        let KeyState::Ready(keyring) = &mut *state else {
            let KeyState::Unavailable(u) = &*state else {
                unreachable!()
            };
            return Err(u.error());
        };
        let key = Key32::random().ok_or_else(random_failed)?;
        let ver = keyring.add_lk(key);
        if let Err(e) = self.file.save(keyring) {
            // 磁盘上没有这一版：内存里也去掉（重读磁盘）。读不回来就整体不可用。
            *state = match self.file.load() {
                Ok(Some(k)) => KeyState::Ready(k),
                Ok(None) => KeyState::Ready(Keyring::empty()),
                Err(_) => KeyState::Unavailable(Unavailable::KeyringUnreadable),
            };
            return Err(match e {
                KeyringError::Protect => Unavailable::Dpapi.error(),
                _ => allowed::error(
                    ErrorCode::INTERNAL_ERROR,
                    "本机钥匙没有保存成功，没有做任何改动",
                    Some("VAULT_KEYRING_WRITE_FAILED"),
                    Vec::new(),
                ),
            });
        }
        Ok(ver)
    }

    /// E3：按库核对 keyring（写事务开头）。
    pub(crate) fn check_sync_keys(&self, tx: &Transaction<'_>) -> Result<(), DomainError> {
        let state = lock(&self.state);
        let KeyState::Ready(keyring) = &*state else {
            return Err(Unavailable::NotConfigured.error());
        };
        match self.hooks.sync_missing_key(tx, keyring)? {
            Some(_) => Err(Unavailable::MissingSyncKey.error()),
            None => Ok(()),
        }
    }
}

/// keyring 的 LK 快照。
pub(crate) struct Keys(Vec<(u32, Key32)>);

impl Keys {
    pub(crate) fn get(&self, ver: u32) -> Result<&Key32, DomainError> {
        self.0
            .iter()
            .find(|(v, _)| *v == ver)
            .map(|(_, k)| k)
            .ok_or_else(|| Unavailable::MissingLk.error())
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn random_failed() -> DomainError {
    allowed::error(
        ErrorCode::INTERNAL_ERROR,
        "系统随机数源不可用，没有做任何改动",
        Some("VAULT_RANDOM_FAILED"),
        Vec::new(),
    )
}

/// 库错误：只给固定说明（SQLite 的错误文字不进密钥库的错误，§6.14）。
pub(crate) fn store_failed(_: impl std::fmt::Debug) -> DomainError {
    allowed::error(
        ErrorCode::INTERNAL_ERROR,
        "密钥库存储出错，没有做任何改动",
        Some("VAULT_STORE_FAILED"),
        Vec::new(),
    )
}

pub(crate) fn crypto_failed() -> DomainError {
    allowed::error(
        ErrorCode::INTERNAL_ERROR,
        "密钥库里的密文解不开，没有做任何改动",
        Some("VAULT_DECRYPT_FAILED"),
        Vec::new(),
    )
}

/// 在用的 LK 版本（`vault_local.lk_active`）；还没有密钥库为 `None`。
pub(crate) fn lk_active(tx: &Transaction<'_>) -> Result<Option<u32>, DomainError> {
    tx.query_row(
        "SELECT lk_active FROM vault_local WHERE singleton = 1",
        [],
        |r| r.get::<_, u32>(0),
    )
    .optional()
    .map_err(store_failed)
}

/// 每个写事务的末尾：I6（全部密文行 `lk_ver = lk_active`）、E7（`mode` 只有 `LOCAL` 与 `SYNCED`；历史只有
/// `OVERWRITTEN` / `DELETED` 与上云冲突的 `RECONCILE`，`vrev`、`source_site` 为 NULL，`pinned` 不置 1）与 S1
/// （[`cloud::consistent`]：`SYNCED` ⇔ 有未删除、vrev 相同的同步行）。不成立就回滚这次写入。
pub(crate) fn check_invariants(tx: &Transaction<'_>, phase_b: bool) -> Result<(), DomainError> {
    let count = |sql: &str| -> Result<i64, DomainError> {
        tx.query_row(sql, [], |r| r.get(0)).map_err(store_failed)
    };
    let i6 = count(
        "SELECT (SELECT count(*) FROM vault_items WHERE lk_ver IS NOT (SELECT lk_active FROM vault_local))
              + (SELECT count(*) FROM vault_item_history WHERE lk_ver IS NOT (SELECT lk_active FROM vault_local))",
    )?;
    if i6 != 0 {
        return Err(invariant_broken("I6"));
    }
    if !phase_b {
        let e7 = count(
            "SELECT (SELECT count(*) FROM vault_items WHERE mode NOT IN ('LOCAL', 'SYNCED'))
                  + (SELECT count(*) FROM vault_item_history
                      WHERE reason NOT IN ('OVERWRITTEN','DELETED','RECONCILE') OR vrev IS NOT NULL
                         OR source_site IS NOT NULL OR pinned <> 0)",
        )?;
        if e7 != 0 {
            return Err(invariant_broken("E7"));
        }
    }
    if !cloud::consistent(tx)? {
        return Err(invariant_broken("S1"));
    }
    Ok(())
}

fn invariant_broken(which: &'static str) -> DomainError {
    allowed::error(
        ErrorCode::INTERNAL_ERROR,
        "密钥库的内部一致性检查没有通过，这次写入已撤销",
        Some("VAULT_INVARIANT"),
        vec![("invariant", allowed::Allowed::word(which))],
    )
}

impl Service {
    /// 接上密钥库（宿主启动时）。没接时密钥库的每个入口都是 `VAULT_UNAVAILABLE`。
    pub fn with_vault(mut self, vault: Vault) -> Self {
        self.vault = Some(Arc::new(vault));
        self
    }

    pub(crate) fn vault(&self) -> Result<&Arc<Vault>, DomainError> {
        let vault = self
            .vault
            .as_ref()
            .ok_or_else(|| Unavailable::NotConfigured.error())?;
        if let Some(u) = vault.unavailable() {
            return Err(u.error());
        }
        Ok(vault)
    }

    /// 测试用：接上的密钥库（换运行器的宿主环境、注入故障）。
    #[doc(hidden)]
    pub fn vault_handle(&self) -> Option<Arc<Vault>> {
        self.vault.clone()
    }

    /// 宿主状态与界面用：密钥库现在可用吗（打开时的检查；库里引用的钥匙在用到时核对）。
    pub fn vault_unavailable(&self) -> Option<Unavailable> {
        match &self.vault {
            None => Some(Unavailable::NotConfigured),
            Some(v) => v.unavailable(),
        }
    }

    pub(crate) fn vault_now(&self) -> String {
        self.clock().to_string()
    }
}

impl Service {
    /// 被拒绝的操作也留一条使用记录（§6.14 `REFUSED:<错误码>`；评审 r1 P2-01）。业务事务已经回滚，这里另开一个写
    /// 事务，只写允许字段：动作、条目 ID（是 ULID 才写）、错误码。
    ///
    /// 不记的：能力检查的拒绝（调用方在进来之前就挡掉了，Agent 的拒绝保持零副作用，守卫②）；`INTERNAL_ERROR`、
    /// `STORE_BUSY`、`SERVICE_UNAVAILABLE` 这类不是「拒绝」而是没做成的（§6.14 的 `FAILED:` 只给运行，§5.4）；
    /// `VAULT_UNAVAILABLE`（密钥库整体不可用时什么都不写，库与文件保持原样，评审 r1 P1-01）。
    /// 密钥库不可用（没接上、DPAPI 不可用、keyring 解不开、缺库里在用的 LK）时一律不写，不论原来是什么错误码。
    /// 记录本身写不进去时不改变原来的结果。
    pub(crate) fn vault_refusal_audit<T>(
        &self,
        principal: &atm_domain::principal::Principal,
        action: audit::Action,
        item_id: Option<&str>,
        result: Result<T, DomainError>,
    ) -> Result<T, DomainError> {
        let Err(e) = &result else {
            return result;
        };
        if matches!(
            e.code,
            ErrorCode::INTERNAL_ERROR
                | ErrorCode::STORE_BUSY
                | ErrorCode::SERVICE_UNAVAILABLE
                | ErrorCode::USER_AUTHORIZATION_REQUIRED
                | ErrorCode::PRINCIPAL_CAPABILITY_DENIED
                | ErrorCode::VAULT_UNAVAILABLE
        ) {
            return result;
        }
        let code = e.code;
        let who = audit::principal_kind(principal);
        let now = self.vault_now();
        let ids: Vec<String> = item_id
            .filter(|i| allowed::is_ulid(i))
            .map(str::to_owned)
            .into_iter()
            .collect();
        // 只在密钥库确实可用时写（评审 r2 P1-01）：参数校验可能先于可用性检查失败，所以不能只看原来的错误码。
        // 与业务入口同一套检查：接上了、打开时的检查通过、库里引用的 LK 在 keyring 里（同一个写事务里核对）。
        let Ok(vault) = self.vault().map(Arc::clone) else {
            return result;
        };
        let Ok(keys) = vault.snapshot() else {
            return result;
        };
        let _ = self.store().write(move |tx| {
            if keys::require_keys(tx, &vault, &keys).is_err() {
                return Ok(());
            }
            audit::write(
                tx,
                who,
                &now,
                &audit::Entry {
                    action,
                    item_ids: &ids,
                    outcome: audit::Outcome::Refused(code),
                },
            )
        });
        result
    }
}
