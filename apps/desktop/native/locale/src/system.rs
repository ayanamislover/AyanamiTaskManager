//! 系统显示语言（ADR-018 第 2 节）。Windows：用户首选界面语言列表的第一项，失败时退回 `GetUserDefaultUILanguage`。
//! 不用 `GetUserDefaultLocaleName`：那是区域格式，不是显示语言。macOS：「语言与地区」里排第一的语言。

/// 系统显示语言的标签（`zh-CN`、`en-US`，macOS 上是 `zh-Hans-CN`…）；读不到为 `None`（调用方按英文处理）。
#[cfg(windows)]
pub fn system_language() -> Option<String> {
    preferred().or_else(default_ui)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn system_language() -> Option<String> {
    None
}

#[cfg(target_os = "macos")]
pub fn system_language() -> Option<String> {
    use std::ffi::{CStr, c_char, c_void};
    const UTF8: u32 = 0x0800_0100;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> *const c_void;
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
        fn CFStringGetCString(
            string: *const c_void,
            buffer: *mut c_char,
            size: isize,
            encoding: u32,
        ) -> u8;
        fn CFRelease(object: *const c_void);
    }
    let mut buffer = [0u8; 64];
    // SAFETY: 数组归本函数（Copy 规则），用完释放；取出的字符串只在数组活着时用；缓冲区长度如实给出，成功时以 0 结尾。
    let read = unsafe {
        let languages = CFLocaleCopyPreferredLanguages();
        if languages.is_null() {
            return None;
        }
        let read = CFArrayGetCount(languages) > 0
            && CFStringGetCString(
                CFArrayGetValueAtIndex(languages, 0),
                buffer.as_mut_ptr().cast(),
                buffer.len() as isize,
                UTF8,
            ) != 0;
        CFRelease(languages);
        read
    };
    let tag = CStr::from_bytes_until_nul(&buffer).ok()?.to_str().ok()?;
    (read && !tag.is_empty()).then(|| tag.to_owned())
}

#[cfg(windows)]
fn preferred() -> Option<String> {
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let mut count = 0u32;
    let mut len = 0u32;
    // 先问长度，再取：多字符串（以 NUL 分隔、双 NUL 结尾），只要第一项。
    let ok = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            std::ptr::null_mut(),
            &mut len,
        )
    };
    if ok == 0 || len == 0 || len > 4096 {
        return None;
    }
    let mut buffer = vec![0u16; len as usize];
    let ok = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer.as_mut_ptr(), &mut len)
    };
    if ok == 0 || count == 0 {
        return None;
    }
    let end = buffer.iter().position(|&u| u == 0).unwrap_or(buffer.len());
    let first = String::from_utf16_lossy(&buffer[..end]);
    (!first.is_empty()).then_some(first)
}

#[cfg(windows)]
fn default_ui() -> Option<String> {
    use windows_sys::Win32::Globalization::{
        GetUserDefaultUILanguage, LCIDToLocaleName, LOCALE_ALLOW_NEUTRAL_NAMES,
    };
    let langid = unsafe { GetUserDefaultUILanguage() };
    let mut buffer = [0u16; 85];
    let written = unsafe {
        LCIDToLocaleName(
            u32::from(langid),
            buffer.as_mut_ptr(),
            buffer.len() as i32,
            LOCALE_ALLOW_NEUTRAL_NAMES,
        )
    };
    if written <= 1 {
        return None;
    }
    let end = buffer.iter().position(|&u| u == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

#[cfg(test)]
mod tests {
    /// 与机器语言无关：只要求读得出一个形如 `xx` / `xx-YY` 的标签。
    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn the_system_language_reads_as_a_tag() {
        let tag = super::system_language().expect("a display language");
        let primary = tag.split('-').next().unwrap();
        assert!(
            (2..=3).contains(&primary.len()) && primary.chars().all(|c| c.is_ascii_alphabetic()),
            "{tag}"
        );
    }
}
