//! ATM 加密密钥库（ADR-020；规格 `docs/secrets-vault.md`）的基础部分（WI-01）：
//!
//! - [`limits`]：常量总表（§1）；
//! - [`codec`]：长度前缀 `lp`（§2.2）、`b32c`（§2.5）；
//! - [`secret`]：明文与钥匙类型（ADR-020 §2.3：不打印、不序列化、离开作用域清零）；[`plain`]：明文只写进一次分配、
//!   大小正好的缓冲区；
//! - [`local`]：本机条目密文（§4.1、§4.3、§4.4）；[`sync`]：经电脑同步通道上云的 VK 密文（ATM-D-797，规格勘误 E-1）；
//! - [`keyring`]、[`keyfile`]：`keyring.dpapi` 的格式与读写（§3.2）；[`acl`]：受保护 ACL；
//! - [`inject`]：带着密钥跑一条命令（`atm secret run`，§13）；
//! - [`clipboard`]：复制到剪贴板（§6.12，Windows）。
//!
//! 运行器（WI-03）：
//!
//! - [`program`]：程序解析、批处理路径与裸参数、两种命令行、环境变量名、工作目录（§6.11）；
//! - [`digest`]：授权摘要 `def_digest`（§6.10）；[`enc`]：编码片段（§6.9）；
//! - [`mask`]：遮罩器（§6.8）；[`ring`]：输出环形缓冲（§6.7）；
//! - [`runner`]：起进程、Job、等待、私有目录与工作目录钉住（§6.7 第 3～9 步，Windows）。
//!
//! 条目、授权、使用记录这些「服务」在 `atm-service` 的 `vault` 模块；本 crate 不碰库。

pub mod acl;
pub mod clipboard;
pub mod codec;
pub mod digest;
pub mod enc;
pub mod fold;
pub mod inject;
pub mod intake;
pub mod json;
pub mod keyfile;
pub mod keyring;
pub mod limits;
pub mod local;
pub mod mask;
pub mod plain;
pub mod program;
pub mod ring;
pub mod runner;
pub mod secret;
pub mod sync;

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
