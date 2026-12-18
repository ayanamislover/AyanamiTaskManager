//! 仅当前用户 + SYSTEM 的受保护 ACL（规格 §3.2）：
//! 目录 `D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;<用户 SID>)`（带继承标志），文件 `D:P(A;;FA;;;SY)(A;;FA;;;<用户 SID>)`。
//! `P` 让 DACL 不继承上层目录的 ACE（照开发胶囊 `strictACL`）。

use std::io;
use std::path::Path;

/// 目录的 SDDL。
pub fn dir_sddl(user_sid: &str) -> String {
    format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{user_sid})")
}

/// 文件的 SDDL。
pub fn file_sddl(user_sid: &str) -> String {
    format!("D:P(A;;FA;;;SY)(A;;FA;;;{user_sid})")
}

/// 给目录设受保护 ACL。
pub fn protect_dir(path: &Path) -> io::Result<()> {
    apply(path, &dir_sddl(&current_user_sid()?))
}

/// 给文件设受保护 ACL。
pub fn protect_file(path: &Path) -> io::Result<()> {
    apply(path, &file_sddl(&current_user_sid()?))
}

#[cfg(windows)]
pub use imp::{canonical_sddl, current_user_sid, dacl_sddl};

#[cfg(windows)]
fn apply(path: &Path, sddl: &str) -> io::Result<()> {
    imp::apply(path, sddl)
}

#[cfg(not(windows))]
pub fn current_user_sid() -> io::Result<String> {
    Err(io::Error::other("ACLs are Windows-only"))
}

#[cfg(not(windows))]
fn apply(_: &Path, _: &str) -> io::Result<()> {
    Err(io::Error::other("ACLs are Windows-only"))
}

#[cfg(not(windows))]
pub fn dacl_sddl(_: &Path) -> io::Result<String> {
    Err(io::Error::other("ACLs are Windows-only"))
}

#[cfg(not(windows))]
pub fn canonical_sddl(_: &str) -> io::Result<String> {
    Err(io::Error::other("ACLs are Windows-only"))
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    };
    use windows_sys::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain(Some(0)).collect()
    }

    /// 读一个以 0 结尾、由系统 LocalAlloc 分配的宽字符串，并释放它。
    ///
    /// SAFETY: `p` 必须是系统返回的、以 0 结尾的 LocalAlloc 缓冲区。
    unsafe fn take_wide(p: *mut u16) -> String {
        let mut len = 0usize;
        // SAFETY: the caller guarantees a NUL-terminated buffer.
        while unsafe { *p.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` u16s were just read from this buffer.
        let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) });
        // SAFETY: allocated by the system with LocalAlloc; not used after this.
        unsafe { LocalFree(p.cast()) };
        text
    }

    /// 当前进程令牌的用户 SID（`S-1-5-21-…`）。
    pub fn current_user_sid() -> io::Result<String> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: the pseudo handle of the current process; `token` receives a handle closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut needed = 0u32;
        // SAFETY: a size query with no buffer.
        unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed) };
        // u64 对齐的缓冲区，TOKEN_USER 里有指针。
        let mut buf = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        // SAFETY: `buf` is at least `needed` bytes and suitably aligned.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        };
        let err = io::Error::last_os_error();
        // SAFETY: opened above, not used after this.
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(err);
        }
        // SAFETY: the call filled a TOKEN_USER at the start of `buf`.
        let user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `user.User.Sid` points into `buf`, which is alive here.
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a NUL-terminated LocalAlloc'd string from the call.
        Ok(unsafe { take_wide(text) })
    }

    pub fn apply(path: &Path, sddl: &str) -> io::Result<()> {
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let sddl_w = wide(sddl);
        // SAFETY: `sddl_w` is NUL-terminated; `sd` receives a LocalAlloc'd descriptor freed below.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_w.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let (mut present, mut defaulted) = (0, 0);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: `sd` is a valid descriptor from the call above.
        let got = unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) };
        let result = if got == 0 || present == 0 {
            Err(io::Error::other("the descriptor has no DACL"))
        } else {
            let name = wide(path.as_os_str());
            // SAFETY: `name` is NUL-terminated; `dacl` points into `sd`, alive until LocalFree below.
            let status = unsafe {
                SetNamedSecurityInfoW(
                    name.as_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    dacl,
                    std::ptr::null(),
                )
            };
            if status == 0 {
                Ok(())
            } else {
                Err(io::Error::from_raw_os_error(status as i32))
            }
        };
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(sd) };
        result
    }

    /// 读回一个路径的 DACL，写成 SDDL（用例核对 ACL 真的设上了）。
    pub fn dacl_sddl(path: &Path) -> io::Result<String> {
        let name = wide(path.as_os_str());
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `name` is NUL-terminated; `sd` receives a LocalAlloc'd descriptor freed below.
        let status = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let text = dacl_text(sd);
        // SAFETY: allocated by GetNamedSecurityInfoW.
        unsafe { LocalFree(sd) };
        text
    }

    /// 把一段 SDDL 按系统的写法重写一遍（用例比对用）：读回的 DACL 里，一些 SID 会被写成缩写
    /// （内置 Administrator 是 `LA`、SYSTEM 是 `SY`），期望值要先经过同一次转换才能逐字比较。
    pub fn canonical_sddl(sddl: &str) -> io::Result<String> {
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let sddl_w = wide(sddl);
        // SAFETY: `sddl_w` is NUL-terminated; `sd` receives a LocalAlloc'd descriptor freed below.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_w.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let text = dacl_text(sd);
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(sd) };
        text
    }

    fn dacl_text(sd: PSECURITY_DESCRIPTOR) -> io::Result<String> {
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `sd` is a valid descriptor owned by the caller; `text` receives a LocalAlloc'd string.
        let ok = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                sd,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a NUL-terminated LocalAlloc'd string from the call.
        Ok(unsafe { take_wide(text) })
    }
}
