//! Windows ends a logon session by sending WM_QUERYENDSESSION / WM_ENDSESSION to top-level
//! windows, then terminates the process as soon as WM_ENDSESSION returns. The quit chain
//! never runs. The main window may not exist (background start, window closed), hence a
//! hidden top-level window of our own — message-only windows do not receive these
//! broadcasts. It lives on the event-loop thread, whose pump dispatches to it.
//!
//! The lifecycle marker `session-end` (W5g) keeps a normal logoff from being reported as
//! previous.unclean on the next start: it is the last record Windows lets us write.
//!
//! The process then ends itself instead of returning to the pump. tao marks its loop as
//! destroyed on WM_ENDSESSION and panics on the next event it dispatches; with the main window
//! open there always is one (focus, paint, WebView2 going away), so a normal shutdown was
//! recorded as a crash and counted toward the keepalive breaker (ATM-T-1319). Everything
//! committed is already in the WAL, so there is nothing left to save here.

use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, RegisterClassW, WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW,
    WS_OVERLAPPED,
};

static LOG_ROOT: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // Never veto: ATM has nothing unsaved that would justify blocking a logoff.
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION => {
            if wparam != 0 {
                leave();
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// The session is ending: log it and leave the lifecycle marker.
fn ended() {
    if let Some(dir) = LOG_ROOT.lock().ok().and_then(|dir| dir.clone()) {
        crate::log(&dir, "session end");
    }
    if let Some(lifecycle) = crate::lifecycle::global() {
        lifecycle.record(crate::lifecycle::Event::SessionEnd, &[]);
    }
}

/// The session is ending: leave the marker, then end the process at once. Also called when tao's
/// own windows got WM_ENDSESSION before ours and its loop reports `LoopDestroyed` while nobody
/// asked ATM to quit.
pub fn leave() -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    ended();
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    // Not reached: terminating the current process does not return.
    std::process::exit(0)
}

/// Creates the hidden window on the calling (event-loop) thread.
pub fn install(log_root: &std::path::Path) {
    if let Ok(mut dir) = LOG_ROOT.lock() {
        *dir = Some(log_root.to_path_buf());
    }
    let class = wide("AyanamiTaskManager.SessionEnd");
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let definition = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&definition);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            crate::log(log_root, "session-end window could not be created");
        }
    }
}
