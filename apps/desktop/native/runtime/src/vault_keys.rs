//! 密钥库的 DPAPI 接线（ADR-020 §2.1，规格 §3.2）：`keyring.dpapi` 用进程内的 [`atm_sync::dpapi`]，用途是
//! [`atm_vault::limits::KEYRING_ENTROPY`]（与同步密钥的用途分开）。DPAPI 只有那一处实现，这里只绑定用途。

use atm_vault::keyfile::Sealer;
use std::path::Path;

/// 绑定了一个用途的进程内 DPAPI。
#[derive(Clone, Copy, Debug)]
pub struct PurposeDpapi(pub &'static [u8]);

/// `keyring.dpapi` 用的那一个。
pub const KEYRING: PurposeDpapi = PurposeDpapi(atm_vault::limits::KEYRING_ENTROPY);

impl Sealer for PurposeDpapi {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        atm_sync::dpapi::protect(data, self.0)
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        atm_sync::dpapi::unprotect(sealed, self.0)
    }
}

/// 宿主启动时打开密钥库：`<数据目录>/vault/`。不写任何文件（第一次写条目时才生成本机钥匙）。
pub fn open(data_dir: &Path) -> atm_service::vault::Vault {
    atm_service::vault::Vault::open(
        &data_dir.join(atm_vault::limits::VAULT_DIR),
        Box::new(KEYRING),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use atm_vault::keyfile::{KeyringFile, self_test};
    use atm_vault::keyring::Keyring;
    use atm_vault::secret::Key32;

    /// 用例专用的用途：不碰真实的 keyring 用途与真实的 keyring 文件。
    const TEST: PurposeDpapi = PurposeDpapi(b"AyanamiTaskManager/secret-vault-test/v1");

    #[test]
    fn the_keyring_is_bound_to_its_own_purpose() {
        assert_eq!(KEYRING.0, b"AyanamiTaskManager/secret-vault/v1");
        assert_ne!(KEYRING.0, atm_sync::dpapi::ENTROPY);
    }

    /// 真实 DPAPI（测试用途）：自检通过；keyring 落盘、读回；别的用途（包括同步密钥的）解不开。
    #[test]
    fn a_keyring_sealed_by_real_dpapi_round_trips_and_stays_bound() {
        assert!(self_test(&TEST));
        // 构建目录下（与其他用例一样），不在 %TEMP% 里留东西。
        let dir = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"))
            .join("runtime-tests")
            .join("vault-keys");
        let _ = std::fs::remove_dir_all(&dir);
        let mut k = Keyring::empty();
        k.add_lk(Key32::from_bytes([0x5c; 32]));
        let file = KeyringFile::new(&dir.join("vault"), Box::new(TEST));
        file.save(&k).unwrap();
        let back = file.load().unwrap().unwrap();
        assert_eq!(back.lk(1).unwrap().expose_secret(), &[0x5c; 32]);
        let sealed = std::fs::read(file.path()).unwrap();
        assert!(!sealed.windows(32).any(|w| w == [0x5c; 32]));
        assert_eq!(
            PurposeDpapi(b"AyanamiTaskManager/secret-vault-test-other/v1").unprotect(&sealed),
            None
        );
        assert_eq!(
            atm_sync::dpapi::unprotect(&sealed, atm_sync::dpapi::ENTROPY),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
