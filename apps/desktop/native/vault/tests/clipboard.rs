//! 复制到剪贴板（规格 §6.12）。在本进程自己新建的窗口站里跑：每个窗口站有各自的剪贴板，所以不碰用户正在用的那一个。
//! 只有一个 `#[test]`：窗口站是整个进程的。
#![cfg(windows)]

use atm_vault::clipboard::{SecretClipboard, SystemClipboard, copyable};
use atm_vault::secret::SecretBytes;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};
use windows_sys::w;

const TEXT: u32 = 13;

fn secret(text: &str) -> SecretBytes {
    SecretBytes::new(text.as_bytes().to_vec())
}

fn with_open<T>(f: impl FnOnce() -> T) -> T {
    let until = Instant::now() + Duration::from_secs(5);
    let window = unsafe {
        CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!window.is_null(), "{}", std::io::Error::last_os_error());
    while unsafe { OpenClipboard(window) } == 0 {
        assert!(Instant::now() < until, "the clipboard stays open");
        std::thread::sleep(Duration::from_millis(5));
    }
    let out = f();
    unsafe {
        assert_ne!(CloseClipboard(), 0, "someone else opened it meanwhile");
        DestroyWindow(window);
    }
    out
}

/// 一种格式的内容（不在剪贴板上时 `None`）。
fn read(format: u32) -> Option<Vec<u8>> {
    with_open(|| unsafe {
        let memory = GetClipboardData(format);
        if memory.is_null() {
            return None;
        }
        let at = GlobalLock(memory).cast::<u8>();
        let out = std::slice::from_raw_parts(at, GlobalSize(memory)).to_vec();
        GlobalUnlock(memory);
        Some(out)
    })
}

fn text() -> Option<String> {
    let units: Vec<u16> = read(TEXT)?
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .take_while(|u| *u != 0)
        .collect();
    Some(String::from_utf16(&units).unwrap())
}

/// 别的程序复制了一段文字。
fn someone_copies(text: &str) {
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    with_open(|| unsafe {
        assert_ne!(EmptyClipboard(), 0);
        let memory = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
        std::ptr::copy_nonoverlapping(units.as_ptr(), GlobalLock(memory).cast(), units.len());
        GlobalUnlock(memory);
        assert!(!SetClipboardData(TEXT, memory).is_null());
    });
}

fn wait_gone() {
    let until = Instant::now() + Duration::from_secs(10);
    while text().is_some() {
        assert!(Instant::now() < until, "the value stays on the clipboard");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_copied_value_is_marked_private_and_cleared_only_while_it_is_still_ours() {
    // 自己的窗口站，从这里起本进程的剪贴板与用户的无关。
    unsafe {
        let station = CreateWindowStationW(null(), 0, 0x37F, null());
        assert!(!station.is_null(), "{}", std::io::Error::last_os_error());
        assert_ne!(SetProcessWindowStation(station), 0);
        // 建窗口要有桌面；之后起的线程也落在这个窗口站的 Default 上。
        let desktop = CreateDesktopW(w!("Default"), null(), null(), 0, 0x1FF, null());
        assert!(!desktop.is_null(), "{}", std::io::Error::last_os_error());
        assert_ne!(SetThreadDesktop(desktop), 0);
    }
    const LONG: Duration = Duration::from_secs(600);
    const SHORT: Duration = Duration::from_millis(300);

    // 文字原样（含多字节与代理对），三种「别收」的格式都在、值都对。
    let slow = SystemClipboard::clearing_after(LONG);
    assert!(slow.put(&secret("键-tok_😀-1")));
    assert_eq!(text().as_deref(), Some("键-tok_😀-1"));
    for (name, dword) in [
        (w!("ExcludeClipboardContentFromMonitorProcessing"), false),
        (w!("CanIncludeInClipboardHistory"), true),
        (w!("CanUploadToCloudClipboard"), true),
    ] {
        let data = read(unsafe { RegisterClipboardFormatW(name) }).expect("the format is missing");
        if dword {
            assert_eq!(data[..4], [0, 0, 0, 0]);
        }
    }

    // 退出时：还是我们的就清空；粘贴过（读过合成的 CF_TEXT）也照样清。
    assert!(read(1).is_some(), "CF_TEXT is synthesized");
    slow.clear_now();
    assert_eq!(text(), None);
    // 用户之后复制了别的：不动，哪怕文字相同。
    assert!(slow.put(&secret("same")));
    someone_copies("same");
    slow.clear_now();
    assert_eq!(text().as_deref(), Some("same"));

    // 到点清空。
    let quick = SystemClipboard::clearing_after(SHORT);
    assert!(quick.put(&secret("timed")));
    assert_eq!(text().as_deref(), Some("timed"));
    wait_gone();
    // 到点之前用户复制了别的：不动。
    assert!(quick.put(&secret("timed")));
    someone_copies("mine");
    std::thread::sleep(SHORT * 3);
    assert_eq!(text().as_deref(), Some("mine"));
    // 又复制了一次：前一次的到点不清后一次的。
    assert!(quick.put(&secret("first")));
    assert!(slow.put(&secret("second")));
    std::thread::sleep(SHORT * 3);
    assert_eq!(text().as_deref(), Some("second"));

    // 到点时别的程序正占着剪贴板（比一次尝试等得久）：放手之后照样清掉（评审 r1 R1-2）。
    assert!(quick.put(&secret("held")));
    with_open(|| std::thread::sleep(SHORT + Duration::from_millis(2_500)));
    wait_gone();
    // 退出时同样：占着的程序放手之前一直试（评审 r2 R2-1）。
    assert!(slow.put(&secret("quitting")));
    let (held, holding) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        with_open(|| {
            held.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(2_500));
        })
    });
    holding.recv().unwrap();
    slow.clear_now();
    holder.join().unwrap();
    assert_eq!(text(), None);
    assert!(slow.put(&secret("second")));

    // 放不了的值不动剪贴板。
    for bad in [&b"a\0b"[..], &b"\xff\xfe"[..]] {
        let bad = SecretBytes::new(bad.to_vec());
        assert!(!copyable(&bad));
        assert!(!slow.put(&bad));
        assert_eq!(text().as_deref(), Some("second"));
    }
}
