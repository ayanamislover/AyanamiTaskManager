//! 密钥库的系统加密接线（ADR-020 §2.1、ADR-021 §5，规格 §3.2）：`keyring.dpapi` 用进程内的 [`atm_sync::dpapi`]，用途是
//! [`atm_vault::limits::KEYRING_ENTROPY`]（与同步密钥的用途分开）。加密只有那一处实现，这里只绑定用途与目录：
//! Windows 上是 DPAPI，目录不参与；macOS 上主钥是 keyring 旁边的 `secrets.key`。

use atm_vault::keyfile::Sealer;
use std::path::{Path, PathBuf};

/// 绑定了一个用途、放在一个目录里的系统加密。
#[derive(Clone, Debug)]
pub struct Sealed {
    dir: PathBuf,
    purpose: &'static [u8],
}

impl Sealer for Sealed {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        atm_sync::dpapi::protect_in(&self.dir, data, self.purpose)
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        atm_sync::dpapi::unprotect_in(&self.dir, sealed, self.purpose)
    }
}

/// 宿主启动时打开密钥库：`<数据目录>/vault/`。本机钥匙到第一次写条目时才生成；macOS 上自检会先放好主钥文件。
pub fn open(data_dir: &Path) -> atm_service::vault::Vault {
    let dir = data_dir.join(atm_vault::limits::VAULT_DIR);
    let sealer = Sealed {
        dir: dir.clone(),
        purpose: atm_vault::limits::KEYRING_ENTROPY,
    };
    atm_service::vault::Vault::open(&dir, Box::new(sealer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use atm_vault::keyfile::{KeyringError, KeyringFile, self_test};
    use atm_vault::keyring::Keyring;
    use atm_vault::secret::Key32;

    /// 用例专用的用途：不碰真实的 keyring 用途与真实的 keyring 文件。
    fn sealed(dir: &Path, purpose: &'static [u8]) -> Box<Sealed> {
        Box::new(Sealed {
            dir: dir.to_owned(),
            purpose,
        })
    }
    const TEST: &[u8] = b"AyanamiTaskManager/secret-vault-test/v1";

    #[test]
    fn the_keyring_is_bound_to_its_own_purpose() {
        assert_eq!(
            atm_vault::limits::KEYRING_ENTROPY,
            b"AyanamiTaskManager/secret-vault/v1"
        );
        assert_ne!(atm_vault::limits::KEYRING_ENTROPY, atm_sync::dpapi::ENTROPY);
    }

    /// 真实的系统加密（测试用途）：自检通过；keyring 落盘、读回；别的用途（包括同步密钥的）解不开。
    #[test]
    fn a_keyring_sealed_by_the_system_round_trips_and_stays_bound() {
        // 构建目录下（与其他用例一样），不在 %TEMP% 里留东西。
        let root = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"))
            .join("runtime-tests")
            .join("vault-keys");
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("vault");
        assert!(self_test(&*sealed(&dir, TEST)));
        let mut k = Keyring::empty();
        k.add_lk(Key32::from_bytes([0x5c; 32]));
        let file = KeyringFile::new(&dir, sealed(&dir, TEST));
        file.save(&k).unwrap();
        let back = file.load().unwrap().unwrap();
        assert_eq!(back.lk(1).unwrap().expose_secret(), &[0x5c; 32]);
        let bytes = std::fs::read(file.path()).unwrap();
        assert!(!bytes.windows(32).any(|w| w == [0x5c; 32]));
        for other in [
            &b"AyanamiTaskManager/secret-vault-test-other/v1"[..],
            atm_sync::dpapi::ENTROPY,
        ] {
            assert_eq!(sealed(&dir, other).unprotect(&bytes), None);
        }

        // macOS：主钥只有自己能读；丢了就打不开，keyring 原样留着，不会被新钥匙盖掉。
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let key = dir.join(atm_sync::dpapi::KEY_FILE);
            let mode = std::fs::metadata(&key).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            std::fs::remove_file(&key).unwrap();
            assert!(self_test(&*sealed(&dir, TEST)));
            assert!(matches!(file.load(), Err(KeyringError::Unsealable)));
            assert_eq!(std::fs::read(file.path()).unwrap(), bytes);
        }
        #[cfg(windows)]
        let _ = KeyringError::Unsealable;
        let _ = std::fs::remove_dir_all(&root);
    }
}
