//! 复制密钥（docs/secrets-vault.md §6.12）：宿主直接写系统剪贴板，不经网页的剪贴板接口。
//!
//! 只留在这台 Mac 上，不进通用剪贴板；带上剪贴板管理程序通行的「别记下来」标记。写完记下剪贴板的版本号，
//! `CLIPBOARD_CLEAR_S` 之后或退出时，版本号没变才清空：之后用户复制了别的东西就不动它。

use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use atm_vault::clipboard::{SecretClipboard, copyable};
use atm_vault::limits::CLIPBOARD_CLEAR_S;
use atm_vault::secret::SecretBytes;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSPasteboard, NSPasteboardContentsOptions, NSPasteboardTypeString};
use objc2_foundation::NSString;

/// nspasteboard.org 的约定：剪贴板管理程序看到它就不记录。
const CONCEALED: &str = "org.nspasteboard.ConcealedType";

/// 哪一个剪贴板：`None` 是系统的那一个，用例给私有的名字。
type Board = Option<String>;

pub struct SystemClipboard {
    board: Board,
    clear_after: Duration,
    /// 最近一次放上去之后的版本号；清掉了（或者从没放过）为 `None`。
    ours: Arc<Mutex<Option<isize>>>,
}

impl Default for SystemClipboard {
    fn default() -> Self {
        Self {
            board: None,
            clear_after: Duration::from_secs(u64::from(CLIPBOARD_CLEAR_S)),
            ours: Arc::default(),
        }
    }
}

impl SystemClipboard {
    /// 退出时：还是最近放上去的那一份就清空，进程没了就没有人再来清。
    pub fn clear_now(&self) {
        let ours = *self.ours.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(version) = ours {
            clear_if(&self.board, &self.ours, version);
        }
    }
}

impl SecretClipboard for SystemClipboard {
    fn put(&self, text: &SecretBytes) -> bool {
        if !copyable(text) {
            return false;
        }
        // 先起好到点清空的线程再写：起不来就不放上去，不会留下没人清的一份。
        let (board, ours, after) = (self.board.clone(), self.ours.clone(), self.clear_after);
        let (written, version) = mpsc::channel::<isize>();
        let timer = std::thread::Builder::new()
            .name("atm-clipboard-clear".into())
            .spawn(move || {
                // 没写成：发送端直接丢掉，线程结束。
                let Ok(version) = version.recv() else {
                    return;
                };
                std::thread::sleep(after);
                clear_if(&board, &ours, version);
            });
        let Some(version) = timer.ok().and_then(|_| write(&self.board, text)) else {
            return false;
        };
        *self.ours.lock().unwrap_or_else(PoisonError::into_inner) = Some(version);
        let _ = written.send(version);
        true
    }
}

fn open(board: &Board) -> Retained<NSPasteboard> {
    match board {
        None => NSPasteboard::generalPasteboard(),
        Some(name) => NSPasteboard::pasteboardWithName(&NSString::from_str(name)),
    }
}

/// 写好之后的版本号。先写标记再写正文：中间没有一刻是没带标记的明文。任何一步失败都清空。
fn write(board: &Board, text: &SecretBytes) -> Option<isize> {
    let text = std::str::from_utf8(text.expose_secret()).ok()?;
    // 带明文的系统字符串随池子一起放掉，不留到线程结束。
    autoreleasepool(|_| {
        let board = open(board);
        board.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
        let concealed = NSString::from_str(CONCEALED);
        let ok = board.setString_forType(&NSString::from_str(""), &concealed)
            // SAFETY: 系统的常量。
            && board.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
        if !ok {
            board.clearContents();
            return None;
        }
        Some(board.changeCount())
    })
}

/// 版本号还是 `version` 才清空。
fn clear_if(board: &Board, ours: &Mutex<Option<isize>>, version: isize) {
    autoreleasepool(|_| {
        let board = open(board);
        if board.changeCount() == version {
            board.clearContents();
        }
    });
    let mut ours = ours.lock().unwrap_or_else(PoisonError::into_inner);
    if *ours == Some(version) {
        *ours = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(text: &[u8]) -> SecretBytes {
        SecretBytes::new(text.to_vec())
    }

    /// 在自己的私有剪贴板上跑，不碰用户正在用的那一个。
    #[test]
    fn a_copied_secret_is_marked_and_cleared_unless_something_newer_was_copied() {
        let own = NSPasteboard::pasteboardWithUniqueName();
        let clipboard = SystemClipboard {
            board: Some(own.name().to_string()),
            clear_after: Duration::from_millis(300),
            ours: Arc::default(),
        };
        // SAFETY: 系统的常量。
        let plain = || {
            own.stringForType(unsafe { NSPasteboardTypeString })
                .map(|s| s.to_string())
        };
        let marked = || own.stringForType(&NSString::from_str(CONCEALED)).is_some();
        let mine = |text: &str| {
            own.clearContents();
            // SAFETY: 系统的常量。
            own.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
        };

        // 放不了的值不动剪贴板里原来的东西。
        assert!(mine("用户的"));
        assert!(!clipboard.put(&secret(b"a\0b")));
        assert!(!clipboard.put(&secret(&[0xff, 0xfe])));
        assert_eq!(plain().as_deref(), Some("用户的"));

        // 到点清空。
        assert!(clipboard.put(&secret("密钥-1".as_bytes())));
        assert_eq!((plain().as_deref(), marked()), (Some("密钥-1"), true));
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!((plain(), marked()), (None, false));

        // 之后用户复制了别的：到点不动它，退出时也不动。
        assert!(clipboard.put(&secret(b"second")));
        assert!(mine("用户后来复制的"));
        clipboard.clear_now();
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!(plain().as_deref(), Some("用户后来复制的"));

        // 没到点就退出：立刻清空。
        assert!(clipboard.put(&secret(b"third")));
        clipboard.clear_now();
        assert_eq!(plain(), None);
        // SAFETY: 没有参数、没有返回值；之后不再用它。
        let () = unsafe { objc2::msg_send![&*own, releaseGlobally] };
    }
}
