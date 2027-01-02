//! 复制到剪贴板（ADR-020 §3.6，规格 §6.12）：宿主直接写，不经 WebView 的剪贴板接口。
//!
//! 除了文字，同时写三种格式，让剪贴板监视程序、Windows 剪贴板历史与云剪贴板都不收这一份；任何一步失败就清空并报
//! 失败，不留下没带这几种格式的明文。写完记下序列号，`CLIPBOARD_CLEAR_S` 之后或宿主正常退出时，序列号没变才清空
//! ——之后用户复制了别的东西就不动它。这些格式挡不住同一用户的程序在这段时间里读剪贴板（ADR-020 不防 3）。

use crate::secret::SecretBytes;

/// 能放一份明文的剪贴板。值只借用，实现不得留存。
pub trait SecretClipboard: Send + Sync {
    /// 放上去；任何一步失败都返回 `false`，这时剪贴板里没有这份明文。
    #[must_use]
    fn put(&self, text: &SecretBytes) -> bool;
}

/// 剪贴板的文字以 NUL 结尾，带 NUL 的值放上去会被截断；不是 UTF-8 的也放不了。
pub fn copyable(value: &SecretBytes) -> bool {
    let bytes = value.expose_secret();
    !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
}

#[cfg(target_os = "macos")]
#[path = "clipboard_macos.rs"]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::SystemClipboard;
#[cfg(windows)]
pub use win::SystemClipboard;

#[cfg(windows)]
mod win {
    use super::{SecretClipboard, copyable};
    use crate::limits::CLIPBOARD_CLEAR_S;
    use crate::secret::SecretBytes;
    use std::ptr::{null, null_mut};
    use std::sync::{Arc, Mutex, PoisonError, mpsc};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{GlobalFree, HWND};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
        RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE,
    };
    use windows_sys::w;
    use zeroize::{DefaultIsZeroes, Zeroize, Zeroizing};

    const CF_UNICODETEXT: u32 = 13;
    /// 别的程序正开着剪贴板时等它放手：总共至多半秒。
    const OPEN_TRIES: u32 = 25;
    const OPEN_WAIT: Duration = Duration::from_millis(20);
    /// 到点清不掉时多久再试一次。
    const CLEAR_RETRY: Duration = Duration::from_secs(1);
    /// 退出时为清空至多多等多久。
    const QUIT_RETRY: Duration = Duration::from_secs(5);

    /// 打开着的剪贴板，离开作用域关上。打开时带一个自己的消息窗口：空句柄的两次打开互不排斥（实测两个线程能同时
    /// 打开），写到一半会被别人插进来。
    struct Open(HWND);

    impl Open {
        fn new() -> Option<Open> {
            // SAFETY: 系统自带的窗口类，只收消息、不显示；由 `Drop` 或下面的失败路径销毁（同一个线程）。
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
            if window.is_null() {
                return None;
            }
            for n in 0..OPEN_TRIES {
                // SAFETY: 窗口是本线程刚建的；成功后由 `Drop` 关上。
                if unsafe { OpenClipboard(window) } != 0 {
                    return Some(Open(window));
                }
                if n + 1 < OPEN_TRIES {
                    std::thread::sleep(OPEN_WAIT);
                }
            }
            // SAFETY: 本线程建的窗口。
            unsafe { DestroyWindow(window) };
            None
        }

        fn empty(&self) -> bool {
            // SAFETY: 剪贴板由 `self` 开着。
            unsafe { EmptyClipboard() != 0 }
        }

        /// 放一种格式；成功后那块内存归系统。失败时先抹掉再释放。
        fn set<T: DefaultIsZeroes>(&self, format: u32, data: &[T]) -> bool {
            let bytes = std::mem::size_of_val(data);
            // SAFETY: 分配 `bytes` 字节，锁住后只写这么多；所有权只在 `SetClipboardData` 成功时交出去。
            unsafe {
                let memory = GlobalAlloc(GMEM_MOVEABLE, bytes);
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
                if !SetClipboardData(format, memory).is_null() {
                    return true;
                }
                let target = GlobalLock(memory).cast::<T>();
                if !target.is_null() {
                    std::slice::from_raw_parts_mut(target, data.len()).zeroize();
                    GlobalUnlock(memory);
                }
                GlobalFree(memory);
                false
            }
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: 都由 `Open::new` 在这个线程上打开、建好。内容已经交给系统，窗口没了也还在。
            unsafe {
                CloseClipboard();
                DestroyWindow(self.0);
            }
        }
    }

    /// Windows 的系统剪贴板。
    pub struct SystemClipboard {
        clear_after: Duration,
        /// 最近一次放上去之后的序列号；清掉了（或者从没放过）为 `None`。
        ours: Arc<Mutex<Option<u32>>>,
    }

    impl Default for SystemClipboard {
        fn default() -> Self {
            Self::clearing_after(Duration::from_secs(u64::from(CLIPBOARD_CLEAR_S)))
        }
    }

    impl SystemClipboard {
        pub fn clearing_after(clear_after: Duration) -> Self {
            Self {
                clear_after,
                ours: Arc::default(),
            }
        }

        /// 宿主正常退出时：剪贴板里还是最近放上去的那一份就清空。别的程序正占着就多试几次，至多
        /// [`QUIT_RETRY`]：进程没了就没有人再来清（评审 r2 R2-1）。
        pub fn clear_now(&self) {
            let ours = *self.ours.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(sequence) = ours {
                let until = Instant::now() + QUIT_RETRY;
                while !clear_if(&self.ours, sequence) && Instant::now() < until {}
            }
        }
    }

    /// 序列号还是 `sequence` 才清空。打开之后再比：开着的时候别人改不了。清掉了或者已经是别人的，返回 `true`；
    /// 打不开、清不动是 `false`，`ours` 留着，之后再试（评审 r1 R1-2）。
    fn clear_if(ours: &Mutex<Option<u32>>, sequence: u32) -> bool {
        let Some(open) = Open::new() else {
            return false;
        };
        // SAFETY: 没有参数。
        if unsafe { GetClipboardSequenceNumber() } == sequence && !open.empty() {
            return false;
        }
        drop(open);
        let mut ours = ours.lock().unwrap_or_else(PoisonError::into_inner);
        if *ours == Some(sequence) {
            *ours = None;
        }
        true
    }

    fn write(text: &SecretBytes) -> bool {
        let Ok(text) = std::str::from_utf8(text.expose_secret()) else {
            return false;
        };
        // 一次分配到够大（UTF-16 的单元数不超过 UTF-8 的字节数），写的过程中不扩容、不留下旧缓冲。
        let mut units = Zeroizing::new(Vec::<u16>::with_capacity(text.len() + 1));
        units.extend(text.encode_utf16());
        units.push(0);
        // SAFETY: 常量的、以 NUL 结尾的格式名。
        let (exclude, history, cloud) = unsafe {
            (
                RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
                RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
                RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")),
            )
        };
        if exclude == 0 || history == 0 || cloud == 0 {
            return false;
        }
        let Some(open) = Open::new() else {
            return false;
        };
        let ok = open.empty()
            && open.set(exclude, &[0u8])
            && open.set(history, &[0u32])
            && open.set(cloud, &[0u32])
            && open.set(CF_UNICODETEXT, &units);
        if !ok {
            open.empty();
        }
        ok
    }

    impl SecretClipboard for SystemClipboard {
        fn put(&self, text: &SecretBytes) -> bool {
            if !copyable(text) {
                return false;
            }
            // 先起好到点清空的线程再写：起不来就不放上去，不会留下没人清的一份。
            let (ours, after) = (Arc::clone(&self.ours), self.clear_after);
            let (written, sequence) = mpsc::channel::<u32>();
            let timer = std::thread::Builder::new()
                .name("atm-clipboard-clear".into())
                .spawn(move || {
                    // 没写成：发送端直接丢掉，线程结束。
                    let Ok(sequence) = sequence.recv() else {
                        return;
                    };
                    std::thread::sleep(after);
                    // 别的程序正占着剪贴板：隔一会儿再来，直到清掉或者已经不是这一份。
                    while !clear_if(&ours, sequence) {
                        std::thread::sleep(CLEAR_RETRY);
                    }
                });
            if timer.is_err() || !write(text) {
                return false;
            }
            // SAFETY: 没有参数。
            let sequence = unsafe { GetClipboardSequenceNumber() };
            *self.ours.lock().unwrap_or_else(PoisonError::into_inner) = Some(sequence);
            let _ = written.send(sequence);
            true
        }
    }
}
