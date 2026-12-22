//! Small Win32 helpers the renderer bridge needs locally: clipboard, Explorer, theme,
//! start-at-login. Everything here is synchronous and bounded.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GlobalFree, HANDLE};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_SZ, RRF_RT_REG_DWORD,
    RRF_RT_REG_SZ, RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};

/// Same value name Electron wrote (it used the Squirrel AppUserModelId). Keeping it means an
/// upgraded install has exactly one Run entry and the user's choice carries over.
pub const AUTOSTART_VALUE: &str = "com.squirrel.AyanamiTaskManagerDesktop.AyanamiTaskManager";
/// Toast notifications are keyed by AppUserModelId; keeping Squirrel's keeps the user's
/// Windows notification settings for ATM.
pub const APP_USER_MODEL_ID: &str = AUTOSTART_VALUE;
pub const LOGIN_ARGS: &str = "--background --random-startup-delay";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const CF_UNICODETEXT: u32 = 13;
const MAX_CLIPBOARD_CHARS: usize = 1 << 20;
const CLIPBOARD_RETRIES: u32 = 5;
const CLIPBOARD_RETRY_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

/// The user's Local AppData from the shell (FOLDERID_LocalAppData), not from the
/// environment: tests and sandboxes redirect LOCALAPPDATA, the known folder they do not.
pub fn known_local_app_data() -> Option<std::path::PathBuf> {
    known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData)
}

/// Roaming AppData (FOLDERID_RoamingAppData): where APPDATA points unless something redirected it.
pub fn known_roaming_app_data() -> Option<std::path::PathBuf> {
    known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_RoamingAppData)
}

/// The user profile (FOLDERID_Profile): where USERPROFILE points unless something redirected it.
pub fn known_profile() -> Option<std::path::PathBuf> {
    known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Profile)
}

fn known_folder(id: &windows_sys::core::GUID) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};

    let mut raw: windows_sys::core::PWSTR = null_mut();
    // SAFETY: the out pointer is ours; the shell allocates and we free it below either way.
    let status = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT as u32, null_mut(), &mut raw) };
    let path = (status >= 0 && !raw.is_null()).then(|| {
        // SAFETY: on success the shell returns a NUL-terminated wide string.
        let length = (0..)
            .take_while(|&index| unsafe { *raw.add(index) } != 0)
            .count();
        let units = unsafe { std::slice::from_raw_parts(raw, length) };
        std::path::PathBuf::from(std::ffi::OsString::from_wide(units))
    });
    // SAFETY: CoTaskMemFree accepts null.
    unsafe { CoTaskMemFree(raw.cast_const().cast()) };
    path
}

/// Neither maximized nor minimized, as Windows has it right now. Tao caches "maximized" and
/// updates the cache on WM_SIZE, which a system maximize (Win+Up, the system menu, Aero Snap)
/// sends after the WM_WINDOWPOSCHANGED that tao reports as Moved: by the cache, that Moved is
/// still a normal window with a maximized frame.
pub fn shown_normal(hwnd: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsZoomed};
    let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
    // SAFETY: both only read the state of a window handle this process owns.
    unsafe { IsZoomed(hwnd) == 0 && IsIconic(hwnd) == 0 }
}

/// Puts the window behind every other window without activating it (the background window
/// of test runs, [`crate::app::background_window`]).
pub fn send_to_back(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    };
    let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
    // SAFETY: only reorders a window handle this process owns.
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value
        .as_ref()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// 配对码带着中继令牌和空间密钥，是完整的凭据：不留在 Win+V 历史里，也不上传到云剪贴板。
fn is_credential(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("atmd1:") || text.starts_with("atm1:")
}

/// 往打开着的剪贴板放一种格式；成功后那块内存归系统。
unsafe fn put_clipboard<T: Copy>(format: u32, data: &[T]) -> bool {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(data));
        if memory.is_null() {
            return false;
        }
        let target = GlobalLock(memory).cast::<T>();
        if target.is_null() {
            GlobalFree(memory);
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
        GlobalUnlock(memory);
        // On success the clipboard owns the memory.
        if SetClipboardData(format, memory as HANDLE).is_null() {
            GlobalFree(memory);
            return false;
        }
        true
    }
}

pub fn set_clipboard_text(text: &str) -> bool {
    let units: Vec<u16> = text
        .encode_utf16()
        .take(MAX_CLIPBOARD_CHARS)
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        // 别的程序（剪贴板管理器、远程桌面）常常只占着它几毫秒：等一等再试，不要一次就放弃。
        let mut opened = OpenClipboard(null_mut()) != 0;
        for _ in 0..CLIPBOARD_RETRIES {
            if opened {
                break;
            }
            std::thread::sleep(CLIPBOARD_RETRY_WAIT);
            opened = OpenClipboard(null_mut()) != 0;
        }
        if !opened {
            return false;
        }
        if EmptyClipboard() == 0 {
            CloseClipboard();
            return false;
        }
        // 不收的标记先放，文字最后放：中途失败时剪贴板里没有这段码。
        let marked = !is_credential(text)
            || [
                windows_sys::w!("CanIncludeInClipboardHistory"),
                windows_sys::w!("CanUploadToCloudClipboard"),
            ]
            .into_iter()
            .all(|name| {
                let format = RegisterClipboardFormatW(name);
                format != 0 && put_clipboard(format, &[0u32])
            });
        let ok = marked && put_clipboard(CF_UNICODETEXT, &units);
        CloseClipboard();
        ok
    }
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn open_user_key(path: &str, access: u32) -> Option<Key> {
    let mut key: HKEY = null_mut();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, access, &mut key) };
    (status == ERROR_SUCCESS).then_some(Key(key))
}

pub fn prefers_dark() -> bool {
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(PERSONALIZE_KEY).as_ptr(),
            wide("AppsUseLightTheme").as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    let _ = REG_DWORD;
    status == ERROR_SUCCESS && value == 0
}

fn read_run_value() -> Option<String> {
    let mut size: u32 = 0;
    let name = wide(AUTOSTART_VALUE);
    let key = wide(RUN_KEY);
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS || size == 0 || size > 64 * 1024 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

/// The Run command for `launcher`: quoted path plus the fixed login arguments.
pub fn autostart_command(launcher: &Path) -> String {
    format!("\"{}\" {LOGIN_ARGS}", launcher.display())
}

/// Enabled only when the value names this application's launcher with the login arguments.
pub fn autostart_enabled(launcher: &Path) -> bool {
    read_run_value().is_some_and(|value| value.eq_ignore_ascii_case(&autostart_command(launcher)))
}

pub fn set_autostart(launcher: &Path, enabled: bool) -> bool {
    let Some(key) = open_user_key(RUN_KEY, KEY_SET_VALUE | KEY_QUERY_VALUE) else {
        return false;
    };
    let name = wide(AUTOSTART_VALUE);
    let status = if enabled {
        let data = wide(autostart_command(launcher));
        unsafe {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        }
    } else {
        match unsafe { RegDeleteValueW(key.0, name.as_ptr()) } {
            ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            other => other,
        }
    };
    status == ERROR_SUCCESS && autostart_enabled(launcher) == enabled
}

#[cfg(test)]
mod tests {
    use super::is_credential;

    #[test]
    fn only_pairing_codes_are_kept_out_of_the_clipboard_history() {
        assert!(is_credential("atmd1:abc"));
        assert!(is_credential(" atm1:abc"));
        assert!(!is_credential("ATM-T-0001"));
        assert!(!is_credential("请看 atmd1: 开头的那段"));
    }
}
