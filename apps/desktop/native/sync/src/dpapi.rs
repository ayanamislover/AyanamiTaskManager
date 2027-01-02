//! Windows DPAPI，进程内调用：密文只有当前 Windows 用户解得开（不带 `CRYPTPROTECT_LOCAL_MACHINE`），
//! 从不弹界面。**用途（entropy）由调用方显式传入**（ADR-020 §2.1、密钥库规格 §3.2）：同一用户下不同用途的密文
//! 互相解不开。各用途的 entropy 由各自的模块定义：同步密钥是本模块的 [`ENTROPY`]（3.0 的同步密钥、转换前与
//! 安装探测的自检都传它；2.x 宿主的 `--dpapi` 用的是同一组参数，`tests/secrets.rs` 独立写了一份对照，两边的
//! 密文互通）；密钥库的 `keyring.dpapi` 是 `atm_vault::limits::KEYRING_ENTROPY`。
//!
//! macOS 没有 DPAPI：[`protect_in`] 用 AES-256-GCM，主钥是密文旁边单独一个 0600 的文件（ADR-021 §5），与 DPAPI 对同一个
//! 用户的程序防护相当。[`protect`] 不知道密文在哪，在 macOS 上恒为 `None`。密钥库的 keyring 走同一条路，主钥在它自己的目录里。

/// 同步密钥的用途绑定：同一用户下别的程序加密的东西在这里解不开，这里加密的东西别处不带它也解不开。
/// 2.x 的密文都带着它，改了就等于让每个用户重新配对手机。
pub const ENTROPY: &[u8] = b"AyanamiTaskManager/sync-secret/v1";

/// 加密，绑定用途 `entropy`。失败（不是 Windows、DPAPI 不可用）或 `entropy` 为空（必须显式给用途）为 `None`。
pub fn protect(data: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
    call(data, entropy, true)
}

/// 解密。密文被改过、换了 Windows 用户或机器、`entropy` 与加密时不同或为空都是 `None`。
pub fn unprotect(sealed: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
    call(sealed, entropy, false)
}

/// 同 [`protect`]，密文要放在目录 `dir` 里。
#[cfg(windows)]
pub fn protect_in(_dir: &std::path::Path, data: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
    protect(data, entropy)
}

/// 同 [`unprotect`]，密文来自目录 `dir`。
#[cfg(windows)]
pub fn unprotect_in(_dir: &std::path::Path, sealed: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
    unprotect(sealed, entropy)
}

#[cfg(not(windows))]
pub use file_key::{KEY_FILE, protect_in, unprotect_in};

#[cfg(windows)]
fn call(data: &[u8], purpose: &[u8], protect: bool) -> Option<Vec<u8>> {
    if purpose.is_empty() {
        return None;
    }
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).ok()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(purpose.len()).ok()?,
        pbData: purpose.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: `input` and `entropy` point at live buffers of the stated sizes, which the calls
    // only read; `output` is a local the call fills with a LocalAlloc'd buffer, freed below.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input,
                std::ptr::null(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    } != 0;
    if output.pbData.is_null() {
        // 空明文可能不分配缓冲区。
        return ok.then(Vec::new);
    }
    // SAFETY: the call hands back `cbData` bytes at `pbData`.
    let bytes = unsafe { std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize) };
    let result = ok.then(|| bytes.to_vec());
    // 解出来的是明文：系统的那份抹掉再释放。
    bytes.fill(0);
    // SAFETY: allocated by the call with LocalAlloc and not used after this.
    unsafe { LocalFree(output.pbData.cast()) };
    result
}

#[cfg(not(windows))]
fn call(_: &[u8], _: &[u8], _: bool) -> Option<Vec<u8>> {
    None
}

/// 密文 = 版本 1 ‖ 12 字节随机 nonce ‖ AES-256-GCM 的密文与标签；用途是 AAD。
#[cfg(not(windows))]
mod file_key {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use aes_gcm::{Aes256Gcm, Nonce};
    use atm_sync_protocol::encoding::{random_bytes, to_hex};
    use std::fs::{self, DirBuilder, File, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::path::Path;

    /// 主钥：32 个随机字节，第一次加密时生成。
    pub const KEY_FILE: &str = "secrets.key";
    const VERSION: u8 = 1;
    const NONCE: usize = 12;

    /// 同 [`super::protect`]，密文要放在目录 `dir` 里。
    pub fn protect_in(dir: &Path, data: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
        if entropy.is_empty() {
            return None;
        }
        let nonce = random_bytes::<NONCE>()?;
        let sealed = cipher(&read(dir).or_else(|| create(dir))?)?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: data,
                    aad: entropy,
                },
            )
            .ok()?;
        Some([&[VERSION][..], &nonce, &sealed].concat())
    }

    /// 同 [`super::unprotect`]，密文来自目录 `dir`。
    pub fn unprotect_in(dir: &Path, sealed: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
        let (nonce, body) = sealed.strip_prefix(&[VERSION])?.split_at_checked(NONCE)?;
        if entropy.is_empty() {
            return None;
        }
        cipher(&read(dir)?)?
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: body,
                    aad: entropy,
                },
            )
            .ok()
    }

    fn cipher(key: &[u8]) -> Option<Aes256Gcm> {
        Aes256Gcm::new_from_slice(key).ok()
    }

    fn read(dir: &Path) -> Option<Vec<u8>> {
        fs::read(dir.join(KEY_FILE))
            .ok()
            .filter(|key| key.len() == 32)
    }

    /// 写好、落盘之后才以 [`KEY_FILE`] 的名字出现；别人先建好了就用那一个，从不覆盖（覆盖了，旧密文就都解不开了）。
    fn create(dir: &Path) -> Option<Vec<u8>> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .ok()?;
        let temporary = dir.join(format!("{KEY_FILE}.{}.tmp", to_hex(&random_bytes::<8>()?)));
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .and_then(|mut file| {
                file.write_all(&random_bytes::<32>().ok_or(std::io::ErrorKind::Other)?)?;
                file.sync_all()
            });
        // 已经有了会失败：下面读到的就是那一个。
        let _ = written.and_then(|()| fs::hard_link(&temporary, dir.join(KEY_FILE)));
        let _ = fs::remove_file(&temporary);
        File::open(dir).and_then(|d| d.sync_all()).ok()?;
        read(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// 只给用例用的用途：不碰同步与密钥库的真实 entropy。
    const TEST: &[u8] = b"AyanamiTaskManager/dpapi-test/v1";
    const OTHER: &[u8] = b"AyanamiTaskManager/dpapi-test-other/v1";

    /// 放密文的目录：还不存在。Windows 上没有人看它。
    fn dir(name: &str) -> PathBuf {
        let d = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/sync-tests/dpapi")
            .join(name);
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn sealed_data_opens_only_through_dpapi() {
        let d = dir("round-trip");
        let (protect, unprotect) = (
            |data: &[u8], purpose: &[u8]| protect_in(&d, data, purpose),
            |sealed: &[u8], purpose: &[u8]| unprotect_in(&d, sealed, purpose),
        );
        let secret = b"atr_relay-token:space-secret";
        let sealed = protect(secret, TEST).expect("protect");
        assert!(!sealed.is_empty());
        assert!(
            !sealed.windows(secret.len()).any(|w| w == secret),
            "the blob must not contain the plaintext"
        );
        assert_eq!(unprotect(&sealed, TEST).as_deref(), Some(&secret[..]));
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert_eq!(unprotect(&tampered, TEST), None);
        assert_eq!(unprotect(b"not a dpapi blob", TEST), None);
        assert_eq!(unprotect(b"", TEST), None);
        assert_eq!(
            protect(b"", TEST).map(|s| unprotect(&s, TEST)),
            Some(Some(Vec::new()))
        );
    }

    /// 用途是显式的：别的用途、空用途都解不开；空用途也不能加密（不允许「没写用途」的调用）。
    #[test]
    fn the_purpose_is_explicit_and_binding() {
        let d = dir("purpose");
        let sealed = protect_in(&d, b"value", TEST).expect("protect");
        assert_eq!(unprotect_in(&d, &sealed, OTHER), None);
        assert_eq!(unprotect_in(&d, &sealed, ENTROPY), None);
        assert_eq!(unprotect_in(&d, &sealed, b""), None);
        assert_eq!(protect_in(&d, b"value", b""), None);
    }

    /// 主钥只有本人能读，密文离开它就解不开；不给目录的调用没有加密可用。
    #[test]
    #[cfg(not(windows))]
    fn the_master_key_stays_beside_the_secrets_for_the_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let (d, elsewhere) = (dir("key/sync"), dir("key-elsewhere/sync"));
        let sealed = protect_in(&d, b"value", TEST).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&d.join(KEY_FILE)), 0o600);
        assert_eq!(mode(&d), 0o700);
        assert_eq!(
            std::fs::read_dir(&d).unwrap().count(),
            1,
            "nothing else is left behind"
        );
        let key = std::fs::read(d.join(KEY_FILE)).unwrap();
        assert_eq!(key.len(), 32);
        assert!(!sealed.windows(32).any(|w| w == key));
        assert_ne!(
            protect_in(&d, b"value", TEST).unwrap(),
            sealed,
            "a fresh nonce"
        );
        assert_eq!(
            std::fs::read(d.join(KEY_FILE)).unwrap(),
            key,
            "the key is kept"
        );

        protect_in(&elsewhere, b"x", TEST).unwrap();
        assert_eq!(unprotect_in(&elsewhere, &sealed, TEST), None);
        std::fs::remove_file(d.join(KEY_FILE)).unwrap();
        assert_eq!(unprotect_in(&d, &sealed, TEST), None);
        assert!(!d.join(KEY_FILE).exists(), "reading never makes a key");

        assert_eq!(protect(b"value", TEST), None);
        assert_eq!(unprotect(&sealed, TEST), None);
    }

    /// 坏了的主钥不覆盖：换掉它，旧密文就再也解不开了。
    #[test]
    #[cfg(not(windows))]
    fn a_broken_master_key_is_reported_and_kept() {
        let d = dir("broken-key");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(KEY_FILE), b"short").unwrap();
        assert_eq!(protect_in(&d, b"value", TEST), None);
        assert_eq!(std::fs::read(d.join(KEY_FILE)).unwrap(), b"short");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
    }

    /// 手机同步与多台电脑各开一份存储，第一次可能同时要主钥：只有一把。
    #[test]
    #[cfg(not(windows))]
    fn first_uses_at_the_same_time_share_one_key() {
        let d = dir("race");
        let all: Vec<Vec<u8>> = std::thread::scope(|s| {
            let started: Vec<_> = (0..8)
                .map(|_| s.spawn(|| protect_in(&d, b"value", TEST).unwrap()))
                .collect();
            started.into_iter().map(|t| t.join().unwrap()).collect()
        });
        for sealed in &all {
            assert_eq!(
                unprotect_in(&d, sealed, TEST).as_deref(),
                Some(&b"value"[..])
            );
        }
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
    }
}
