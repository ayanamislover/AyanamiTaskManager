//! 会话进程（2.x `process.ts`、`process-identity.ts`、`launch.ts` 的 `spawnSession`），都直接调系统。
//!
//! Windows：
//!
//! - **拉起**：`CreateProcessW`，`CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`、`SW_HIDE`：会话有自己的、没有窗口的
//!   控制台，它再起的控制台程序（`claude.cmd` 经 cmd 起的 node、git 等）都继承这个控制台、不弹窗。不用
//!   `DETACHED_PROCESS`：那样会话没有控制台，它的每个控制台子进程都会新开一个可见窗口（W8k）。能脱离宿主的作业就脱离，宿主退出后会话照常跑完。只继承三个句柄：stdin 管道的读端、
//!   两份日志（`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`），绝不把宿主别的管道带进一个常驻的子进程。
//! - **出生标识**：`win32:<FILETIME>`，即 `GetProcessTimes` 的创建时刻原值（100 ns 整数）。与 2.x 用 PowerShell 打印的
//!   `StartTime.ToFileTimeUtc()` 是同一个数，2.x 记下的标识照样能核对。
//! - **结束进程树**：`taskkill /PID <pid> /T /F`，退出码 128 是「进程不在」（文案随系统语言变，只认退出码；
//!   给人看的文案按 OEM 代码页解码）。按 PID 结束之前，调用方必须持有这个进程（本宿主起的 [`Child`]，或接管的会话
//!   经 [`Probe::hold`] 打开的 [`Held`]）：只要进程对象还有句柄，系统就不会把这个 PID 分给别的进程，核对身份与结束
//!   之间 PID 不会换主。
//!
//! macOS：
//!
//! - **拉起**：自成一个会话（`setsid`），宿主退出后照常跑完；继承来的信号屏蔽清空。
//! - **出生标识**：`macos:<刻度>`，系统记下的出生时刻（`atm_install_state::procs`）。
//! - **结束进程树**：按父子关系收齐再强制结束，跳过 ATM 自己。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::launch::LaunchCommand;

/// taskkill 找不到进程时的退出码。
pub const TASKKILL_NOT_FOUND_EXIT_CODE: i32 = 128;
#[cfg(windows)]
const TASKKILL_TIMEOUT: Duration = Duration::from_secs(15);

/// 结束进程树的结果：系统接受了强制结束；进程本来就不在；没结束掉（`reason` 给人看）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KillResult {
    Killed,
    Gone,
    Failed(String),
}

/// 进程相关的系统调用都走这里，用例注入替身（不向真实 PID 动手、不真查系统）。
pub trait Probe: Send + Sync {
    /// PID 还在（`process.kill(pid, 0)`：进程在但无权查询也算在）。
    fn is_alive(&self, pid: u32) -> bool;
    /// 出生标识；进程不在、无权查询是 `None`。
    fn identity(&self, pid: u32) -> Option<String>;
    /// 结束进程树。调用方要持有这个进程（见模块说明），否则 PID 可能已经换了主。
    fn kill_tree(&self, pid: u32) -> KillResult;
    /// 打开这个 PID 并持有：Windows 上返回值活着期间句柄不关，PID 不会被系统回收再分配；macOS 占不住 PID，每次用都重新
    /// 核对出生时刻。
    fn hold(&self, pid: u32) -> Hold<'_>;
}

/// [`Probe::hold`] 的结果。
pub enum Hold<'a> {
    /// 没有这个进程。
    Gone,
    /// 进程在，但打不开（无权查询）：身份无法确认。
    Denied,
    Held(Box<dyn Held + 'a>),
}

/// 持有着的进程：存活与出生标识都从同一个句柄读，读到的一定是这一个进程。
pub trait Held: Send {
    /// 还没退出。
    fn alive(&self) -> bool;
    /// 出生标识；读不到是 `None`。
    fn identity(&self) -> Option<String>;
}

/// 2.x `checkProcessIdentity` 的四种结论。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// PID 还活着，且出生标识与记录逐字相同。
    Same,
    /// PID 已经不在。
    Gone,
    /// PID 活着但出生标识不同：原进程已退出、PID 被复用。
    Different,
    /// PID 活着，但记录里没有标识或这次查不到：身份无法确认，不能接管也不能结束。
    Unknown,
}

/// 只凭 PID + 出生标识判断，精确相等，没有任何时间容差。不看日志（日志证明不了 PID 归属）。
pub fn check(probe: &dyn Probe, pid: u32, recorded: Option<&str>) -> Verdict {
    if !probe.is_alive(pid) {
        return Verdict::Gone;
    }
    let Some(recorded) = recorded.filter(|r| !r.is_empty()) else {
        return Verdict::Unknown;
    };
    match probe.identity(pid) {
        None if probe.is_alive(pid) => Verdict::Unknown,
        None => Verdict::Gone,
        Some(actual) if actual == recorded => Verdict::Same,
        Some(_) => Verdict::Different,
    }
}

/// [`check`] 的持有版：结论是 [`Verdict::Same`] 时连同持有着的进程一起交回，调用方在它活着期间结束进程树，
/// 核对与结束之间 PID 不会换主（只核对、不结束的地方用 [`check`] 就够了）。
pub fn check_held<'a>(
    probe: &'a dyn Probe,
    pid: u32,
    recorded: Option<&str>,
) -> (Verdict, Option<Box<dyn Held + 'a>>) {
    let held = match probe.hold(pid) {
        Hold::Gone => return (Verdict::Gone, None),
        Hold::Denied => return (Verdict::Unknown, None),
        Hold::Held(held) => held,
    };
    if !held.alive() {
        return (Verdict::Gone, None);
    }
    let Some(recorded) = recorded.filter(|r| !r.is_empty()) else {
        return (Verdict::Unknown, None);
    };
    match held.identity() {
        None if held.alive() => (Verdict::Unknown, None),
        None => (Verdict::Gone, None),
        Some(actual) if actual == recorded => (Verdict::Same, Some(held)),
        Some(_) => (Verdict::Different, None),
    }
}

/// 起一个会话需要的全部。
pub struct SpawnRequest<'a> {
    pub command: &'a LaunchCommand,
    pub cwd: &'a Path,
    pub env: &'a [(OsString, OsString)],
    pub stdout_log: &'a Path,
    pub stderr_log: &'a Path,
    /// 写进 stdin 后立刻关闭，会话读到 EOF 就开始工作。
    pub stdin: &'a [u8],
}

/// 起会话。只有本宿主起的会话才有句柄：句柄在，系统不会把这个 PID 分给别的进程。
pub trait Spawner: Send + Sync {
    fn spawn(&self, request: &SpawnRequest<'_>) -> std::io::Result<Box<dyn Child>>;
}

/// 本宿主起的会话进程。
pub trait Child: Send + Sync {
    fn pid(&self) -> u32;
    /// 起来时从自己的句柄读到的出生标识（句柄在，读到的一定是自己的进程）。
    fn identity(&self) -> Option<String>;
    /// 还没退出。
    fn running(&self) -> bool;
    /// 等它退出，至多 `timeout`；退出了返回退出码。
    fn wait(&self, timeout: Option<Duration>) -> Option<i64>;
    /// 让正在 [`Child::wait`] 的线程返回（派单器关闭时用：不结束进程，只是不再等它）。
    fn abandon(&self);
}

/// `%SystemRoot%\System32\<name>`。
pub fn system32(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    root.join("System32").join(name)
}

#[cfg(windows)]
fn clip(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::outcome::truncate(&flat, 200)
}

/// 会话的两份日志（stdout、stderr），目录不在就建。
fn open_logs(request: &SpawnRequest<'_>) -> std::io::Result<(std::fs::File, std::fs::File)> {
    if let Some(dir) = request.stdout_log.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let open = |path: &Path| {
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
    };
    Ok((open(request.stdout_log)?, open(request.stderr_log)?))
}

/// 本机的真实实现。
#[derive(Clone, Copy, Debug, Default)]
pub struct Native;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, FILETIME, GetLastError, HANDLE, HANDLE_FLAG_INHERIT,
        SetHandleInformation, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Globalization::{CP_OEMCP, MultiByteToWideChar};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
        CREATE_UNICODE_ENVIRONMENT, CreateEventW, CreateProcessW, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, GetProcessTimes, INFINITE,
        InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess,
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
        STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES, STARTUPINFOEXW, SetEvent,
        UpdateProcThreadAttribute, WaitForMultipleObjects,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    const STILL_ACTIVE: u32 = 259;
    /// stdin 管道的缓冲：提示词一次写完、不会因为会话还没开始读而卡住。
    const STDIN_BUFFER: u32 = 64 * 1024;

    struct Owned(HANDLE);
    // SAFETY: 内核句柄可以跨线程使用。
    unsafe impl Send for Owned {}
    unsafe impl Sync for Owned {}
    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: 句柄归这个值所有，只关一次。
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn creation(handle: HANDLE) -> Option<u64> {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: 句柄有效，四个输出都是本地变量。
        let ok =
            unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) };
        let value = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        (ok != 0 && value != 0).then_some(value)
    }

    fn exit_code(handle: HANDLE) -> Option<u32> {
        let mut code = 0u32;
        // SAFETY: 句柄有效。
        (unsafe { GetExitCodeProcess(handle, &mut code) } != 0).then_some(code)
    }

    pub(super) fn identity_of(handle: HANDLE) -> Option<String> {
        creation(handle).map(|ft| format!("win32:{ft}"))
    }

    /// 控制台程序（taskkill）的输出是 OEM 代码页，中文系统上按 UTF-8 解就成了乱码。
    pub(super) fn oem(bytes: &[u8]) -> String {
        let Ok(len) = i32::try_from(bytes.len()) else {
            return String::from_utf8_lossy(bytes).into_owned();
        };
        if len == 0 {
            return String::new();
        }
        // SAFETY: 输入切片有效；先问长度，再写进同样大小的缓冲。
        let need = unsafe {
            MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0)
        };
        if need <= 0 {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        let mut wide = vec![0u16; need as usize];
        // SAFETY: 缓冲大小就是上一步问到的长度。
        let wrote = unsafe {
            MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), need)
        };
        if wrote <= 0 {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        String::from_utf16_lossy(&wide[..wrote as usize])
    }

    /// 跑一次 taskkill（没有窗口，至多 [`TASKKILL_TIMEOUT`]）：退出码（超时或被结束是 `None`）与给人看的文案
    /// （先 stderr 后 stdout）。`CREATE_NO_WINDOW` 下它拿到一个新的控制台，用系统的 OEM 代码页写，按它解码。
    pub(super) fn taskkill(args: &[&str]) -> std::io::Result<(Option<i32>, String)> {
        let mut child = std::process::Command::new(system32("taskkill.exe"))
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        let deadline = std::time::Instant::now() + TASKKILL_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let text = child
            .wait_with_output()
            .ok()
            .map(|o| {
                let err = oem(&o.stderr).trim().to_owned();
                if err.is_empty() {
                    oem(&o.stdout).trim().to_owned()
                } else {
                    err
                }
            })
            .unwrap_or_default();
        Ok((status.and_then(|s| s.code()), text))
    }

    /// 打开着的进程句柄：活着期间这个 PID 不会被回收。
    struct NativeHeld(Owned);

    impl Held for NativeHeld {
        fn alive(&self) -> bool {
            exit_code(self.0.0) == Some(STILL_ACTIVE)
        }
        fn identity(&self) -> Option<String> {
            if !self.alive() {
                return None;
            }
            identity_of(self.0.0)
        }
    }

    /// 只读地打开进程：没有这个 PID 是 `Err(false)`，有但无权打开是 `Err(true)`。
    fn open(pid: u32) -> Result<Owned, bool> {
        if pid == 0 {
            return Err(false);
        }
        // SAFETY: 只查询。
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            // SAFETY: 紧接在失败的调用之后。
            return Err(unsafe { GetLastError() } == ERROR_ACCESS_DENIED);
        }
        Ok(Owned(handle))
    }

    impl Probe for Native {
        fn is_alive(&self, pid: u32) -> bool {
            match open(pid) {
                Ok(handle) => exit_code(handle.0) == Some(STILL_ACTIVE),
                Err(denied) => denied,
            }
        }

        fn identity(&self, pid: u32) -> Option<String> {
            NativeHeld(open(pid).ok()?).identity()
        }

        fn hold(&self, pid: u32) -> Hold<'_> {
            match open(pid) {
                Ok(handle) => Hold::Held(Box::new(NativeHeld(handle))),
                Err(true) => Hold::Denied,
                Err(false) => Hold::Gone,
            }
        }

        fn kill_tree(&self, pid: u32) -> KillResult {
            // 没有这个 PID 就不起 taskkill：「不在」不靠它的退出码（受限的令牌下它对不存在的 PID 也可能答 1）。
            if let Err(false) = open(pid) {
                return KillResult::Gone;
            }
            let (status, text) = match taskkill(&["/PID", &pid.to_string(), "/T", "/F"]) {
                Ok(done) => done,
                Err(e) => return KillResult::Failed(clip(&format!("taskkill 没有正常运行：{e}"))),
            };
            match status {
                Some(0) => KillResult::Killed,
                Some(TASKKILL_NOT_FOUND_EXIT_CODE) => KillResult::Gone,
                Some(code) => KillResult::Failed(clip(&format!("taskkill 退出码 {code}：{text}"))),
                None => KillResult::Failed(clip(&format!("taskkill 没有正常运行：{text}"))),
            }
        }
    }

    pub(super) struct NativeChild {
        process: Owned,
        /// 关闭事件：[`Child::abandon`] 置位，正在等的线程立刻返回。
        abandon: Owned,
        abandoned: AtomicBool,
        pid: u32,
        identity: Option<String>,
    }

    impl Child for NativeChild {
        fn pid(&self) -> u32 {
            self.pid
        }
        fn identity(&self) -> Option<String> {
            self.identity.clone()
        }
        fn running(&self) -> bool {
            exit_code(self.process.0) == Some(STILL_ACTIVE)
        }
        fn wait(&self, timeout: Option<Duration>) -> Option<i64> {
            if self.abandoned.load(Ordering::SeqCst) {
                return None;
            }
            let ms = timeout.map_or(INFINITE, |t| {
                u32::try_from(t.as_millis()).unwrap_or(INFINITE - 1)
            });
            let handles = [self.process.0, self.abandon.0];
            // SAFETY: 两个句柄都有效，归 self 所有。
            let r = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, ms) };
            if r != WAIT_OBJECT_0 {
                return None;
            }
            exit_code(self.process.0).map(i64::from)
        }
        fn abandon(&self) {
            self.abandoned.store(true, Ordering::SeqCst);
            // SAFETY: 事件句柄有效。
            unsafe { SetEvent(self.abandon.0) };
        }
    }

    fn env_block(env: &[(OsString, OsString)]) -> Vec<u16> {
        let mut block = Vec::new();
        for (k, v) in env {
            block.extend(k.encode_wide());
            block.push(u16::from(b'='));
            block.extend(v.encode_wide());
            block.push(0);
        }
        if block.is_empty() {
            block.push(0);
        }
        block.push(0);
        block
    }

    impl Spawner for Native {
        fn spawn(&self, request: &SpawnRequest<'_>) -> std::io::Result<Box<dyn Child>> {
            let (stdout, stderr) = open_logs(request)?;
            let (mut read, mut write): (HANDLE, HANDLE) =
                (std::ptr::null_mut(), std::ptr::null_mut());
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: std::ptr::null_mut(),
                bInheritHandle: 0,
            };
            // SAFETY: 输出指针指向本地变量。
            if unsafe { CreatePipe(&mut read, &mut write, &sa, STDIN_BUFFER) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let (read, write) = (Owned(read), Owned(write));
            let inherited = [
                read.0,
                stdout.as_raw_handle() as HANDLE,
                stderr.as_raw_handle() as HANDLE,
            ];
            for h in inherited {
                // SAFETY: 句柄有效；只给子进程用的这三个打开继承，并且只出现在下面的白名单里。
                if unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
            let mut size = 0usize;
            // SAFETY: 第一次调用只取大小。
            unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
            let mut buffer = vec![0u8; size];
            let list = buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
            // SAFETY: 缓冲区大小来自上一次调用。
            if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            struct List(LPPROC_THREAD_ATTRIBUTE_LIST);
            impl Drop for List {
                fn drop(&mut self) {
                    // SAFETY: 初始化成功过。
                    unsafe { DeleteProcThreadAttributeList(self.0) };
                }
            }
            let list = List(list);
            // SAFETY: `inherited` 活到 CreateProcessW 之后。
            if unsafe {
                UpdateProcThreadAttribute(
                    list.0,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    inherited.as_ptr().cast(),
                    std::mem::size_of_val(&inherited),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: 全零是 STARTUPINFOEXW 的合法初值。
            let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
            si.StartupInfo.wShowWindow = SW_HIDE as u16;
            si.StartupInfo.hStdInput = inherited[0];
            si.StartupInfo.hStdOutput = inherited[1];
            si.StartupInfo.hStdError = inherited[2];
            si.lpAttributeList = list.0;
            let program = wide(request.command.program.as_os_str());
            let cwd = wide(request.cwd.as_os_str());
            let mut env = env_block(request.env);
            let base = EXTENDED_STARTUPINFO_PRESENT
                | CREATE_UNICODE_ENVIRONMENT
                | CREATE_NO_WINDOW
                | CREATE_NEW_PROCESS_GROUP;
            let mut create = |flags: u32| -> Result<PROCESS_INFORMATION, std::io::Error> {
                let mut line: Vec<u16> = std::ffi::OsStr::new(&request.command.command_line())
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                // SAFETY: 全零是 PROCESS_INFORMATION 的合法初值。
                let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
                // SAFETY: 字符串都以 0 结尾、活到调用之后；命令行缓冲可写。
                let ok = unsafe {
                    CreateProcessW(
                        program.as_ptr(),
                        line.as_mut_ptr(),
                        std::ptr::null(),
                        std::ptr::null(),
                        1,
                        flags,
                        env.as_mut_ptr().cast(),
                        cwd.as_ptr(),
                        &si.StartupInfo,
                        &mut pi,
                    )
                };
                if ok == 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(pi)
                }
            };
            // 宿主所在的作业不许脱离时（CreateProcess 报拒绝访问），就留在作业里起。
            let pi = match create(base | CREATE_BREAKAWAY_FROM_JOB) {
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => create(base)?,
                other => other?,
            };
            drop(Owned(pi.hThread));
            let process = Owned(pi.hProcess);
            // 父进程这一份读端与日志起完即关；会话进程有自己的一份。
            drop(read);
            drop(stdout);
            drop(stderr);
            let identity = identity_of(process.0);
            let mut written = 0u32;
            let mut rest = request.stdin;
            while !rest.is_empty() {
                let chunk = u32::try_from(rest.len()).unwrap_or(u32::MAX);
                // SAFETY: 写端有效，缓冲区在 `rest` 里。
                if unsafe {
                    WriteFile(
                        write.0,
                        rest.as_ptr(),
                        chunk,
                        &mut written,
                        std::ptr::null_mut(),
                    )
                } == 0
                    || written == 0
                {
                    break; // 会话已经退出（管道断了）：退出码与日志会说明原因。
                }
                rest = &rest[written as usize..];
            }
            drop(write);
            // SAFETY: 无名的手动复位事件。
            let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if event.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Box::new(NativeChild {
                pid: pi.dwProcessId,
                process,
                abandon: Owned(event),
                abandoned: AtomicBool::new(false),
                identity,
            }))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    use atm_install_state::procs;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Command, Stdio};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    /// 多久看一次会话退出了没有。
    const WAIT_TICK: Duration = Duration::from_millis(100);
    /// 强制结束之后等它真的没了，至多多久。
    const KILL_WAIT: Duration = Duration::from_secs(5);

    fn mark(created: u64) -> String {
        format!("macos:{created}")
    }

    /// 某一刻的那个进程：PID 换了主，出生时刻就对不上。
    struct NativeHeld {
        pid: u32,
        created: u64,
    }

    impl Held for NativeHeld {
        fn alive(&self) -> bool {
            procs::find(self.pid).is_some_and(|p| p.created == self.created)
        }
        fn identity(&self) -> Option<String> {
            self.alive().then(|| mark(self.created))
        }
    }

    fn signal(pid: u32, signal: i32) {
        // 0 与负数是进程组，不是进程。
        if let Some(pid) = i32::try_from(pid).ok().filter(|pid| *pid > 0) {
            // SAFETY: 只是发信号。
            unsafe { libc::kill(pid, signal) };
        }
    }

    /// 是不是自己那个进程组的组长，而且本进程不在这个组里。
    fn leads_its_own_group(pid: u32) -> bool {
        let Ok(pid) = i32::try_from(pid) else {
            return false;
        };
        // SAFETY: 只查询。
        unsafe { libc::getpgid(pid) == pid && libc::getpgrp() != pid }
    }

    fn children(pid: u32) -> Vec<u32> {
        let Ok(pid) = i32::try_from(pid) else {
            return Vec::new();
        };
        let mut room = 256usize;
        loop {
            let mut pids = vec![0i32; room];
            let size = (room * std::mem::size_of::<i32>()) as i32;
            // SAFETY: 缓冲区长度如实给出；没写到的格子保持 0。
            unsafe { libc::proc_listchildpids(pid, pids.as_mut_ptr().cast(), size) };
            let found: Vec<u32> = pids
                .into_iter()
                .filter_map(|p| u32::try_from(p).ok().filter(|p| *p > 0))
                .collect();
            if found.len() < room {
                return found;
            }
            room *= 2;
        }
    }

    /// `root` 与它的全部子孙，从上往下；跳过 `own` 和它下面的。`visit` 交出一个进程的子进程。
    pub(super) fn tree(root: u32, own: u32, mut visit: impl FnMut(u32) -> Vec<u32>) -> Vec<u32> {
        let mut all = vec![root];
        let mut next = 0;
        while let Some(pid) = all.get(next).copied() {
            next += 1;
            for child in visit(pid) {
                if child != own && !all.contains(&child) {
                    all.push(child);
                }
            }
        }
        all
    }

    impl Probe for Native {
        /// 别的用户的进程查不到，算不在：会话都以本人身份跑，那个 PID 一定换了主。
        fn is_alive(&self, pid: u32) -> bool {
            procs::find(pid).is_some()
        }

        fn identity(&self, pid: u32) -> Option<String> {
            procs::find(pid).map(|p| mark(p.created))
        }

        /// 按父子关系收，不按进程组：会话里跑的命令自成一组。ATM 自己可能就在这棵树里（它退出过，又被会话里的
        /// atm-mcp 叫醒），要跳过。
        fn kill_tree(&self, pid: u32) -> KillResult {
            let Some(root) = procs::find(pid) else {
                return KillResult::Gone;
            };
            let whole_group = leads_its_own_group(pid);
            // 先停住再数它的子进程：停住的不会再生出新的来。父进程一死，子进程就改挂到 launchd 下，所以数完才结束。
            let all = tree(pid, std::process::id(), |pid| {
                signal(pid, libc::SIGSTOP);
                children(pid)
            });
            for pid in all {
                signal(pid, libc::SIGKILL);
            }
            if whole_group {
                // 父进程早已退出、仍在会话这一组里的。
                // SAFETY: 只是发信号；上面确认过这一组是会话自己的。
                unsafe { libc::killpg(pid as i32, libc::SIGKILL) };
            }
            let held = NativeHeld {
                pid,
                created: root.created,
            };
            let until = Instant::now() + KILL_WAIT;
            while held.alive() {
                if Instant::now() >= until {
                    return KillResult::Failed("发了强制结束，进程还在".into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            KillResult::Killed
        }

        /// macOS 占不住别人的 PID：返回值只记下此刻是哪一个，每次用都重新核对。核对与结束之间隔几微秒。
        fn hold(&self, pid: u32) -> Hold<'_> {
            procs::find(pid).map_or(Hold::Gone, |p| {
                Hold::Held(Box::new(NativeHeld {
                    pid,
                    created: p.created,
                }))
            })
        }
    }

    struct NativeChild {
        pid: u32,
        identity: Option<String>,
        process: Mutex<std::process::Child>,
        abandoned: AtomicBool,
    }

    impl NativeChild {
        /// 退出码；被信号结束的照 shell 的习惯是 128 加信号号。还在跑是 `None`。
        fn exited(&self) -> Option<i64> {
            let mut process = self.process.lock().unwrap_or_else(|e| e.into_inner());
            match process.try_wait() {
                Ok(None) => None,
                Ok(Some(status)) => Some(i64::from(
                    status
                        .code()
                        .or_else(|| status.signal().map(|signal| 128 + signal))
                        .unwrap_or(1),
                )),
                // 已经不归本进程等了：结局由日志判断。
                Err(_) => Some(1),
            }
        }
    }

    impl Child for NativeChild {
        fn pid(&self) -> u32 {
            self.pid
        }
        fn identity(&self) -> Option<String> {
            self.identity.clone()
        }
        fn running(&self) -> bool {
            self.exited().is_none()
        }
        fn wait(&self, timeout: Option<Duration>) -> Option<i64> {
            let until = timeout.map(|t| Instant::now() + t);
            loop {
                if self.abandoned.load(Ordering::SeqCst) {
                    return None;
                }
                if let Some(code) = self.exited() {
                    return Some(code);
                }
                if until.is_some_and(|until| Instant::now() >= until) {
                    return None;
                }
                std::thread::sleep(WAIT_TICK);
            }
        }
        fn abandon(&self) {
            self.abandoned.store(true, Ordering::SeqCst);
        }
    }

    impl Spawner for Native {
        fn spawn(&self, request: &SpawnRequest<'_>) -> std::io::Result<Box<dyn Child>> {
            let (stdout, stderr) = open_logs(request)?;
            let mut command = Command::new(&request.command.program);
            command
                .args(&request.command.args)
                .env_clear()
                .envs(request.env.iter().map(|(k, v)| (k, v)))
                .current_dir(request.cwd)
                .stdin(Stdio::piped())
                .stdout(stdout)
                .stderr(stderr);
            // 自成一个会话：宿主退出时 launchd 会收走宿主那一组里剩下的进程。
            // 放开信号：宿主屏蔽了 SIGTERM 等几个（改由一个线程收），子进程会继承，会话和它起的命令就收不到结束信号。
            // SAFETY: fork 之后、exec 之前只调这两个可以安全调用的系统函数，不分配内存、不碰锁。
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    let mut none: libc::sigset_t = std::mem::zeroed();
                    libc::sigemptyset(&mut none);
                    match libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut()) {
                        0 => Ok(()),
                        code => Err(std::io::Error::from_raw_os_error(code)),
                    }
                });
            }
            let mut process = command.spawn()?;
            let pid = process.id();
            let identity = procs::find(pid).map(|p| mark(p.created));
            if let Some(mut stdin) = process.stdin.take() {
                // 另起线程写：会话还没开始读时，写满管道会卡住派单器。写不进去说明会话已经退出，退出码与日志会说明原因。
                let prompt = request.stdin.to_vec();
                std::thread::spawn(move || {
                    let _ = std::io::Write::write_all(&mut stdin, &prompt);
                });
            }
            Ok(Box::new(NativeChild {
                pid,
                identity,
                process: Mutex::new(process),
                abandoned: AtomicBool::new(false),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        alive: bool,
        identity: Option<&'static str>,
    }
    impl Probe for Fake {
        fn is_alive(&self, _pid: u32) -> bool {
            self.alive
        }
        fn identity(&self, _pid: u32) -> Option<String> {
            self.identity.map(str::to_owned)
        }
        fn kill_tree(&self, _pid: u32) -> KillResult {
            KillResult::Gone
        }
        fn hold(&self, _pid: u32) -> Hold<'_> {
            if !self.alive {
                return Hold::Gone;
            }
            Hold::Held(Box::new(FakeHeld(self.identity)))
        }
    }

    struct FakeHeld(Option<&'static str>);
    impl Held for FakeHeld {
        fn alive(&self) -> bool {
            true
        }
        fn identity(&self) -> Option<String> {
            self.0.map(str::to_owned)
        }
    }

    #[test]
    fn identity_is_exact_or_unknown() {
        let same = Fake {
            alive: true,
            identity: Some("win32:134000000000000001"),
        };
        assert_eq!(
            check(&same, 7, Some("win32:134000000000000001")),
            Verdict::Same
        );
        // 只差 100 ns 也是另一个进程。
        assert_eq!(
            check(&same, 7, Some("win32:134000000000000000")),
            Verdict::Different
        );
        assert_eq!(check(&same, 7, None), Verdict::Unknown);
        assert_eq!(check(&same, 7, Some("")), Verdict::Unknown);
        let unreadable = Fake {
            alive: true,
            identity: None,
        };
        assert_eq!(check(&unreadable, 7, Some("win32:1")), Verdict::Unknown);
        let gone = Fake {
            alive: false,
            identity: None,
        };
        assert_eq!(check(&gone, 7, Some("win32:1")), Verdict::Gone);
    }

    /// taskkill 的文案是 OEM 代码页（中文系统 936）：按它解码，给人看的失败原因不是乱码。在 OEM 代码页就是
    /// UTF-8 的系统上，这条与按 UTF-8 解等价。
    #[cfg(windows)]
    #[test]
    fn taskkill_text_is_decoded_from_the_oem_code_page() {
        // 与结束进程树同一条路（没有窗口、新控制台）。`/?` 只打帮助；4 的倍数以外的 PID 不会分配，结束它只会报「找不到」。
        let (code, help) = imp::taskkill(&["/?"]).unwrap();
        assert_eq!(code, Some(0));
        assert!(help.contains("/PID"), "{help}");
        assert!(!help.contains(char::REPLACEMENT_CHARACTER), "{help}");
        let (code, missing) = imp::taskkill(&["/PID", "2147483645"]).unwrap();
        assert_eq!(code, Some(TASKKILL_NOT_FOUND_EXIT_CODE));
        assert!(missing.contains("2147483645"), "{missing}");
        assert!(!missing.contains(char::REPLACEMENT_CHARACTER), "{missing}");
        assert_eq!(imp::oem(b"ERROR: 128"), "ERROR: 128");
        assert_eq!(imp::oem(b""), "");
    }

    /// 用例起的会话：`/bin/sh -c <script>`，日志放在构建目录下。
    #[cfg(not(windows))]
    fn sh(name: &str, script: &str, stdin: &[u8]) -> (Box<dyn Child>, PathBuf) {
        let dir = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"))
            .join("dispatch-process-tests")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let args = ["-c", script, "sh", "带 空格 的参数", "$HOME"].map(str::to_owned);
        let command = crate::launch::launch_command(Path::new("/bin/sh"), &args, None).unwrap();
        let log = dir.join("logs").join("out.log");
        let child = Native
            .spawn(&SpawnRequest {
                command: &command,
                cwd: &dir,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                stdout_log: &log,
                stderr_log: &dir.join("logs").join("err.log"),
                stdin,
            })
            .unwrap();
        (child, log)
    }

    /// 会话写出来的那几个 PID。
    #[cfg(not(windows))]
    fn pids(log: &Path, count: usize) -> Vec<u32> {
        for _ in 0..250 {
            let text = std::fs::read_to_string(log).unwrap_or_default();
            let pids: Vec<u32> = text.lines().filter_map(|l| l.trim().parse().ok()).collect();
            if pids.len() == count && text.ends_with('\n') {
                return pids;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "the session wrote no pids: {:?}",
            std::fs::read_to_string(log)
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn a_session_gets_its_arguments_its_prompt_and_reports_its_exit_code() {
        // 比管道大得多，而且它先不读：派单器不能卡住。
        let prompt = "提示词".repeat(60_000);
        let started = std::time::Instant::now();
        let (child, log) = sh(
            "arguments",
            "sleep 0.3; printf '%s|%s|' \"$1\" \"$2\"; wc -c; exit 7",
            prompt.as_bytes(),
        );
        assert!(started.elapsed() < Duration::from_millis(250));
        assert!(child.running());
        assert_eq!(child.identity(), Native.identity(child.pid()));
        assert_eq!(child.wait(Some(Duration::from_millis(1))), None);
        assert_eq!(child.wait(Some(Duration::from_secs(20))), Some(7));
        assert!(!child.running());
        let out = std::fs::read_to_string(log).unwrap();
        let (text, read) = out.rsplit_once('|').unwrap();
        assert_eq!(text, "带 空格 的参数|$HOME");
        assert_eq!(read.trim(), prompt.len().to_string());
        assert_eq!(Native.identity(child.pid()), None);
        assert_eq!(Native.kill_tree(child.pid()), KillResult::Gone);
    }

    /// 宿主屏蔽着 SIGTERM（`host-mac/src/instance.rs`）：会话照样收得到，而且不在宿主那一组里。
    #[cfg(not(windows))]
    #[test]
    fn a_session_can_be_terminated_and_does_not_belong_to_the_host() {
        std::thread::spawn(|| {
            // SAFETY: 集合先初始化；只改这个线程的屏蔽。
            unsafe {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, libc::SIGTERM);
                libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            }
            let (child, _) = sh("signals", "exec sleep 30", b"");
            let pid = child.pid() as i32;
            // SAFETY: 只查询与发信号，对象是上面起的那一个。
            unsafe {
                assert_eq!((libc::getpgid(pid), libc::getsid(pid)), (pid, pid));
                libc::kill(pid, libc::SIGTERM);
            }
            let code = child.wait(Some(Duration::from_secs(5)));
            Native.kill_tree(child.pid());
            assert_eq!(code, Some(128 + i64::from(libc::SIGTERM)));
        })
        .join()
        .unwrap();
    }

    /// 会话里跑的命令自成一组（`set -m`），它的父进程也还在：一次取消全部结束，别的进程不受影响。
    #[cfg(not(windows))]
    #[test]
    fn cancelling_ends_commands_in_their_own_group_too() {
        let (other, _) = sh("bystander", "exec sleep 30", b"");
        let (child, log) = sh(
            "tree",
            "set -m; /bin/sh -c 'sleep 30 & echo $!; echo $$; wait' & wait",
            b"",
        );
        let below = pids(&log, 2);
        for pid in &below {
            // SAFETY: 只查询。
            let group = unsafe { libc::getpgid(*pid as i32) };
            assert_ne!(group, child.pid() as i32, "the command has its own group");
        }
        assert_eq!(Native.kill_tree(child.pid()), KillResult::Killed);
        assert_eq!(child.wait(Some(Duration::from_secs(5))), Some(128 + 9));
        for _ in 0..100 {
            if below.iter().all(|pid| !Native.is_alive(*pid)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(below.iter().all(|pid| !Native.is_alive(*pid)), "{below:?}");
        assert!(other.running());
        assert_eq!(Native.kill_tree(other.pid()), KillResult::Killed);
    }

    /// 会话把 ATM 叫醒过：ATM 是它的子孙，取消时不能连自己和自己起的别的会话一起结束。
    #[cfg(not(windows))]
    #[test]
    fn cancelling_skips_the_host_itself_and_everything_below_it() {
        let below = |pid| match pid {
            1 => vec![2, 3],
            2 => vec![4, 99],
            99 => vec![5],
            4 => vec![1, 6],
            _ => vec![],
        };
        assert_eq!(imp::tree(1, 99, below), [1, 2, 3, 4, 6]);
    }

    #[cfg(windows)]
    #[test]
    fn this_process_reads_the_same_filetime_twice_and_a_dead_pid_reads_nothing() {
        let me = std::process::id();
        let a = Native.identity(me).unwrap();
        let b = Native.identity(me).unwrap();
        assert_eq!(a, b);
        let digits = a.strip_prefix("win32:").unwrap();
        assert!(
            !digits.is_empty()
                && !digits.starts_with('0')
                && digits.bytes().all(|d| d.is_ascii_digit())
        );
        assert!(Native.is_alive(me));
        // 4 的倍数以外的 PID 在 Windows 上不会分配。
        assert!(!Native.is_alive(0x7fff_fffd));
        assert_eq!(Native.identity(0x7fff_fffd), None);
        assert_eq!(Native.kill_tree(0x7fff_fffd), KillResult::Gone);
    }

    /// 已经退出、句柄还在的进程（取消时持有着、它恰好自己结束了）：PID 打得开，taskkill 照样起，找不到进程退出
    /// 128，记为不在。只碰本用例自己起的 `cmd /c exit`。
    #[cfg(windows)]
    #[test]
    fn an_exited_process_that_is_still_held_is_gone_by_taskkill_128() {
        let mut child = std::process::Command::new(system32("cmd.exe"))
            .args(["/d", "/c", "exit 0"])
            .spawn()
            .unwrap();
        child.wait().unwrap();
        let pid = child.id();
        let Hold::Held(held) = Native.hold(pid) else {
            panic!("句柄还在，PID 应该打得开");
        };
        assert!(!held.alive());
        assert_eq!(Native.kill_tree(pid), KillResult::Gone);
        drop(held);
        drop(child);
    }
}
