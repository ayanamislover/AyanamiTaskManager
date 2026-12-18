//! Windows DPAPI，进程内调用：密文只有当前 Windows 用户解得开（不带 `CRYPTPROTECT_LOCAL_MACHINE`），
//! 从不弹界面。**用途（entropy）由调用方显式传入**（ADR-020 §2.1、密钥库规格 §3.2）：同一用户下不同用途的密文
//! 互相解不开。各用途的 entropy 由各自的模块定义：同步密钥是本模块的 [`ENTROPY`]（3.0 的同步密钥、转换前与
//! 安装探测的自检都传它；2.x 宿主的 `--dpapi` 用的是同一组参数，`tests/secrets.rs` 独立写了一份对照，两边的
//! 密文互通）；密钥库的 `keyring.dpapi` 是 `atm_vault::limits::KEYRING_ENTROPY`。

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

#[cfg(test)]
mod tests {
    use super::*;

    /// 只给用例用的用途：不碰同步与密钥库的真实 entropy。
    const TEST: &[u8] = b"AyanamiTaskManager/dpapi-test/v1";
    const OTHER: &[u8] = b"AyanamiTaskManager/dpapi-test-other/v1";

    #[test]
    fn sealed_data_opens_only_through_dpapi() {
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
        assert_eq!(
            protect(b"", TEST).map(|s| unprotect(&s, TEST)),
            Some(Some(Vec::new()))
        );
    }

    /// 用途是显式的：别的用途、空用途都解不开；空用途也不能加密（不允许「没写用途」的调用）。
    #[test]
    fn the_purpose_is_explicit_and_binding() {
        let sealed = protect(b"value", TEST).expect("protect");
        assert_eq!(unprotect(&sealed, OTHER), None);
        assert_eq!(unprotect(&sealed, ENTROPY), None);
        assert_eq!(unprotect(&sealed, b""), None);
        assert_eq!(protect(b"value", b""), None);
    }
}
