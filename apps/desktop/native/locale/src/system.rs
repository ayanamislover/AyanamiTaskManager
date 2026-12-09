//! Windows 显示语言（ADR-018 第 2 节）。用户首选界面语言列表的第一项，失败时退回 `GetUserDefaultUILanguage`。
//! 不用 `GetUserDefaultLocaleName`：那是区域格式，不是显示语言。

/// 系统显示语言的标签（`zh-CN`、`en-US`…）；两个 API 都失败时为 `None`（调用方按英文处理）。
#[cfg(windows)]
pub fn system_language() -> Option<String> {
    preferred().or_else(default_ui)
}

#[cfg(not(windows))]
pub fn system_language() -> Option<String> {
    None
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
    #[cfg(windows)]
    fn the_system_language_reads_as_a_tag() {
        let tag = super::system_language().expect("a Windows display language");
        let primary = tag.split('-').next().unwrap();
        assert!(
            (2..=3).contains(&primary.len()) && primary.chars().all(|c| c.is_ascii_alphabetic()),
            "{tag}"
        );
    }
}
