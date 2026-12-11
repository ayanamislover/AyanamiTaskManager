//! 明文类型（ADR-020 §2.3）：`Debug` 输出 `[REDACTED]`，不实现 `Display`、`Serialize`、`Clone`，离开作用域清零。
//!
//! 取出字节只有 [`SecretBytes::expose_secret`] 一个入口，名字刻意好搜：生产代码里它只出现在密钥库模块与
//! 运行器里（`service/tests/vault_outflow.rs` 的静态守卫）。

use std::fmt;
use zeroize::{Zeroize, Zeroizing};

/// 一段明文（条目的值、解密出的明文 JSON）。
pub struct SecretBytes(Zeroizing<Vec<u8>>);

impl SecretBytes {
    /// 接管 `bytes`（同一块内存，不复制），离开作用域清零。
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// 读明文。调用方不得把结果复制进不会清零的地方（日志、错误、`String`）。
    pub fn expose_secret(&self) -> &[u8] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 缓冲区的容量（用例核对「一次分配、大小正好」：容量等于长度说明写的过程中没有扩容）。
    #[doc(hidden)]
    pub fn capacity(&self) -> usize {
        self.0.capacity()
    }
}

/// 一段明文文字（条目的备注：它和值一起只在密文里，ADR-020 §2.2）。同 [`SecretBytes`]：`Debug` 不外显，离开作用域
/// 清零。
#[derive(Default)]
pub struct SecretText(Zeroizing<String>);

impl SecretText {
    /// 接管 `text`（不复制）。
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    /// 从借来的文字复制进一块大小正好的缓冲区。
    pub fn copy_from(text: &str) -> Self {
        let mut s = String::with_capacity(text.len());
        s.push_str(text);
        Self::new(s)
    }

    pub fn expose_secret(&self) -> &str {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl PartialEq for SecretText {
    /// 只给用例比较用；不是常量时间。
    fn eq(&self, other: &Self) -> bool {
        self.0[..] == other.0[..]
    }
}

impl fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl PartialEq for SecretBytes {
    /// 只给用例比较用；不是常量时间。
    fn eq(&self, other: &Self) -> bool {
        self.0[..] == other.0[..]
    }
}

/// 32 字节钥匙（LK 与派生钥）。离开作用域清零。
pub struct Key32([u8; 32]);

impl Key32 {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// 系统随机源取一把新钥匙；取不到就是 `None`，调用方拒绝这次操作（规格 §4.1，不退回别的来源）。
    pub fn random() -> Option<Self> {
        atm_sync_protocol::encoding::random_bytes::<32>().map(Self)
    }

    pub fn expose_secret(&self) -> &[u8; 32] {
        &self.0
    }

    /// 同一把钥匙的另一份（keyring 快照交给写事务用）；两份各自清零。
    pub fn duplicate(&self) -> Self {
        Self(self.0)
    }
}

impl Drop for Key32 {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for Key32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key32([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_bytes() {
        let s = SecretBytes::new(b"tok_test_0123456789".to_vec());
        assert_eq!(format!("{s:?}"), "[REDACTED]");
        let k = Key32::from_bytes([0x41; 32]);
        assert_eq!(format!("{k:?}"), "Key32([REDACTED])");
        assert!(!format!("{:?}", (s, k)).contains("tok_"));
    }
}
