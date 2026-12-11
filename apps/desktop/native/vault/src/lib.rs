//! ATM 加密密钥库（ADR-020；规格 `docs/secrets-vault.md`）的基础部分（WI-01）：
//!
//! - [`limits`]：常量总表（§1）；
//! - [`codec`]：长度前缀 `lp`（§2.2）、`b32c`（§2.5）；
//! - [`secret`]：明文与钥匙类型（ADR-020 §2.3：不打印、不序列化、离开作用域清零）；[`plain`]：明文只写进一次分配、
//!   大小正好的缓冲区；
//! - [`local`]：本机条目密文（§4.1、§4.3、§4.4）；
//! - [`keyring`]、[`keyfile`]：`keyring.dpapi` 的格式与读写（§3.2）；[`acl`]：受保护 ACL。
//!
//! 条目、授权、使用记录这些「服务」在 `atm-service` 的 `vault` 模块；本 crate 不碰库。

pub mod acl;
pub mod codec;
pub mod json;
pub mod keyfile;
pub mod keyring;
pub mod limits;
pub mod local;
pub mod plain;
pub mod secret;

/// 密钥库基础层的错误。不带任何值或钥匙。
#[derive(Debug)]
pub enum VaultError {
    /// 密钥库不可用（DPAPI 自检失败、keyring 解不开、被引用的钥匙不在 keyring 里）。说明只写类别。
    Unavailable(String),
    /// 系统随机源取不到（§4.1：拒绝这次操作，不退回别的来源）。
    Random,
    /// AEAD 认证失败（钥匙不对、密文或 AAD 字段被改）。
    Crypto,
    /// 格式不对（明文 JSON、keyring、nonce 长度）。
    Corrupt,
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(why) => write!(f, "vault unavailable: {why}"),
            Self::Random => f.write_str("the system random source failed"),
            Self::Crypto => f.write_str("authentication failed"),
            Self::Corrupt => f.write_str("malformed vault data"),
        }
    }
}

impl std::error::Error for VaultError {}
