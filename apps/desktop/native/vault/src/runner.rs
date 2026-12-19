//! 运行器的操作系统部分（规格 §6.7 第 3～9 步、§6.11 的工作目录钉住；ADR-020 §3.4）。只在 Windows 上实现；
//! 其他平台的每个入口都报 `Unsupported`（产品只在 Windows 上发布）。
//!
//! - **创建即入 Job**：先建带 `KILL_ON_JOB_CLOSE` 的 Job（不设 `BREAKAWAY_OK`），属性列表放两个属性：
//!   `PROC_THREAD_ATTRIBUTE_JOB_LIST = [job]` 与 `PROC_THREAD_ATTRIBUTE_HANDLE_LIST = [stdin(NUL), stdout 写端,
//!   stderr 写端]`，以挂起状态创建。没有「进程已创建、还没入 Job」的窗口；任何一步失败都不退回先建进程再
//!   `AssignProcessToJobObject` 的做法。持有 Job 句柄的宿主一旦退出（含被杀），系统结束 Job 里的全部进程。
//! - **出生标识**：进程创建时间（`GetProcessTimes`），写法同派单 `native/dispatch/src/process.rs`：`win32:<FILETIME>`。
//! - **工作目录钉住**：从绑定路径起逐段不跟随链接地打开（`FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT`，
//!   共享方式不含删除），任何一段是重解析点就拒绝；句柄持有到 `CreateProcessW` 返回。
//! - **私有目录**：`<数据目录>/vault/run/<运行 ID>/` 排他新建、设受保护 ACL（仅当前用户 + SYSTEM，同 keyring），
//!   文件逐个排他新建、写入、`FlushFileBuffers`、关闭。

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::mask::{Masker, Patterns};

/// 测试注入的故障（生产里恒为 `None`）：让对应的系统调用真实失败或跳过，验证「失败即拒绝、不退回」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fault {
    #[default]
    None,
    /// `UpdateProcThreadAttribute(JOB_LIST)` 以错误的长度调用（系统真实拒绝）。
    JobList,
    /// `CreateProcessW` 前把应用程序路径换成不存在的文件（系统真实拒绝）。
    CreateProcess,
}

/// 子进程的环境（§6.11）：后设的同名（不分大小写）变量覆盖先设的；按名字不分大小写排序后成块（`CreateProcessW`
/// 的要求）。值以 UTF-16 存放，离开作用域清零（绑定的值是明文）。
#[derive(Default)]
pub struct EnvBlock {
    /// 大写名字 → (原样的名字, 值)。
    vars: std::collections::BTreeMap<String, (Vec<u16>, Zeroizing<Vec<u16>>)>,
}

impl EnvBlock {
    /// 普通变量（宿主环境、授权的 `env_json`、文件绑定的路径）。
    pub fn set(&mut self, name: &OsStr, value: &OsStr) {
        self.vars.insert(
            name.to_string_lossy().to_uppercase(),
            (wide_os(name), Zeroizing::new(wide_os(value))),
        );
    }

    /// 绑定的明文值（`as = env`）：直接编码进会清零的缓冲区，不经 `OsString`。
    pub fn set_secret(&mut self, name: &str, value: &str) {
        self.vars.insert(
            name.to_uppercase(),
            (
                name.encode_utf16().collect(),
                Zeroizing::new(value.encode_utf16().collect()),
            ),
        );
    }

    /// 名字（不分大小写）在不在。
    pub fn contains(&self, name: &str) -> bool {
        self.vars.contains_key(&name.to_uppercase())
    }

    /// `名=值\0…\0\0`（空环境是两个 0）。
    pub fn block(&self) -> Zeroizing<Vec<u16>> {
        let mut block = Zeroizing::new(Vec::new());
        for (name, value) in self.vars.values() {
            block.extend_from_slice(name);
            block.push(u16::from(b'='));
            block.extend_from_slice(value);
            block.push(0);
        }
        if block.is_empty() {
            block.push(0);
        }
        block.push(0);
        block
    }
}

fn wide_os(s: &OsStr) -> Vec<u16> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().collect()
    }
    #[cfg(not(windows))]
    {
        s.to_string_lossy().encode_utf16().collect()
    }
}

/// 起一个进程需要的全部（命令行与环境已经按 §6.11 组好）。
pub struct Launch<'a> {
    /// `lpApplicationName`：批处理时是解释器，直接启动时是程序。
    pub application: &'a Path,
    pub command_line: &'a str,
    pub env: &'a EnvBlock,
    /// 钉住的工作目录。
    pub cwd: &'a Pinned,
    pub fault: Fault,
}

/// 起进程失败在哪一步（§5.4 的 `fail_reason`）：建 Job 与把它放进属性列表是 `JOB`，其余是 `CREATE_PROCESS`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Job,
    CreateProcess,
}

impl Stage {
    pub const fn reason(self) -> &'static str {
        match self {
            Stage::Job => "JOB",
            Stage::CreateProcess => "CREATE_PROCESS",
        }
    }
}

/// 起进程的错误。
#[derive(Debug)]
pub struct SpawnError {
    pub stage: Stage,
    pub error: io::Error,
}

/// 等待的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waited {
    Exited(u32),
    TimedOut,
    Cancelled,
}

/// 从绑定路径起逐段钉住的工作目录：句柄活着期间，每一段都不能改名、删除。
pub struct Pinned {
    path: PathBuf,
    #[allow(dead_code)]
    handles: Vec<File>,
}

impl Pinned {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// 钉住失败：某一段是重解析点、不是目录或打不开。
#[derive(Debug)]
pub struct PinError;

/// 排他新建私有目录并设受保护 ACL。目录已存在就失败（不复用）。返回 `Err((是否 ACL 那一步, 错误))`。
pub fn create_private_dir(dir: &Path) -> Result<(), (bool, io::Error)> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent).map_err(|e| (false, e))?;
    }
    std::fs::create_dir(dir).map_err(|e| (false, e))?;
    crate::acl::protect_dir(dir).map_err(|e| (true, e))
}

/// 在私有目录里排他新建一个文件写入，刷盘、关闭。
pub fn write_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// 删除私有目录（含其中的文件）。不存在算成功。
pub fn remove_private_dir(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// 私有文件的名字：条目名本身是安全的文件名时用它（工具常按扩展名认文件），否则用条目 ID。
pub fn private_file_name(item_id: &str, item_name: &str) -> String {
    const DEVICES: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
        "COM8", "COM9", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8",
        "LPT9",
    ];
    let stem = item_name
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    let safe = !item_name.is_empty()
        && !item_name.ends_with('.')
        && item_name.chars().any(|c| c != '.')
        && item_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        && !DEVICES.contains(&stem.as_str());
    if safe {
        item_name.to_owned()
    } else {
        item_id.to_owned()
    }
}

/// 第 8 步的时限。
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// 授权的 `timeout_s`。
    pub timeout: Duration,
    /// 主进程退出后等后代释放管道（`PIPE_GRACE`）。
    pub grace: Duration,
}

/// 读线程在 Job 结束之后还没返回时，再等多久就让它的同步读返回（Job 以外的进程意外握着写端）。
const READER_STUCK: Duration = Duration::from_secs(2);

/// §6.7 第 8 步（调用方已恢复主线程）：两条管道各一个读线程，经各自的遮罩器把放出的文本交给 `sink`；等主进程
/// 退出、超时或 `cancel`。超时与取消立刻结束整个 Job；主进程自己退出后至多再等 `grace` 让后代释放管道，然后结束
/// 整个 Job。读线程仍卡在同步读上（Job 以外的进程握着写端）时让它返回。返回时两个读线程都已收尾（遮罩器已在 EOF
/// 上定案放出），Job 里没有活着的进程。
pub fn supervise(
    spawned: Spawned,
    patterns: &Arc<Patterns>,
    limits: Limits,
    cancel: &Event,
    sink: Arc<dyn Fn(&str) + Send + Sync>,
) -> Waited {
    let Spawned {
        job,
        process,
        stdout,
        stderr,
        ..
    } = spawned;
    let readers: Vec<std::thread::JoinHandle<()>> = [stdout, stderr]
        .into_iter()
        .filter_map(|pipe| {
            let masker = Masker::new(patterns.clone());
            let sink = sink.clone();
            std::thread::Builder::new()
                .name("atm-vault-run-pipe".into())
                .spawn(move || read_pipe(pipe, masker, &*sink))
                .ok()
        })
        .collect();
    let waited = process.wait(Some(limits.timeout), cancel);
    if !matches!(waited, Waited::Exited(_)) {
        job.terminate();
    }
    let all_done = |rs: &[std::thread::JoinHandle<()>]| rs.iter().all(|h| h.is_finished());
    let until = Instant::now() + limits.grace;
    while !all_done(&readers) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    job.terminate();
    let until = Instant::now() + READER_STUCK;
    while !all_done(&readers) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    // 取消只对「正在读」的那一刻有效：没赶上就再发，有限次数。仍不返回的读线程不再等（不让运行卡在终态之前）。
    for _ in 0..100 {
        if all_done(&readers) {
            break;
        }
        for h in readers.iter().filter(|h| !h.is_finished()) {
            cancel_blocking_read(h);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    for h in readers {
        if h.is_finished() {
            let _ = h.join();
        }
    }
    waited
}

/// 读一条管道直到 EOF（或读失败），经遮罩器放出。读缓冲里是原始输出（可能含值），离开作用域清零。
fn read_pipe(mut pipe: File, mut masker: Masker, sink: &(dyn Fn(&str) + Send + Sync)) {
    use std::io::Read;
    let mut buf = Zeroizing::new(vec![0u8; 65_536]);
    loop {
        let n = match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        masker.feed(&buf[..n], &mut |s| sink(s));
    }
    masker.finish(&mut |s| sink(s));
}

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{
        FILETIME, GENERIC_READ, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
        SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::CancelSynchronousIo;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateEventW,
        CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
        GetExitCodeProcess, GetProcessTimes, InitializeProcThreadAttributeList,
        LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
        STARTUPINFOEXW, SetEvent, UpdateProcThreadAttribute, WaitForMultipleObjects,
    };

    fn owned(h: HANDLE) -> io::Result<OwnedHandle> {
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 句柄刚由系统返回、有效，归调用方所有。
        Ok(unsafe { OwnedHandle::from_raw_handle(h as _) })
    }

    fn raw(h: &impl AsRawHandle) -> HANDLE {
        h.as_raw_handle() as HANDLE
    }

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    /// `GetSystemDirectoryW()`。
    pub fn system_dir() -> io::Result<PathBuf> {
        let mut buf = vec![0u16; 1024];
        // SAFETY: 缓冲大小如实给出。
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 || n >= buf.len() {
            return Err(io::Error::last_os_error());
        }
        Ok(PathBuf::from(String::from_utf16_lossy(&buf[..n])))
    }

    /// 手动复位的事件：取消运行时置位，正在等的线程立刻返回。
    pub struct Event(OwnedHandle);

    impl Event {
        pub fn new() -> io::Result<Self> {
            // SAFETY: 无名的手动复位事件。
            owned(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) }).map(Self)
        }
        pub fn set(&self) {
            // SAFETY: 事件句柄有效。
            unsafe { SetEvent(raw(&self.0)) };
        }
    }

    /// Job（`KILL_ON_JOB_CLOSE`）：句柄关闭时系统结束其中全部进程。
    pub struct Job(OwnedHandle);

    impl Job {
        pub fn new() -> io::Result<Self> {
            // SAFETY: 无名 Job。
            let job = Self(owned(unsafe {
                CreateJobObjectW(std::ptr::null(), std::ptr::null())
            })?);
            // SAFETY: 全零是这个结构的合法初值。
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: 结构与长度一致。
            let ok = unsafe {
                SetInformationJobObject(
                    raw(&job.0),
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        /// 把刚起的子进程放进来（`inject`）。
        pub fn adopt(&self, child: &std::process::Child) -> io::Result<()> {
            // SAFETY: 两个句柄都有效。
            if unsafe { AssignProcessToJobObject(raw(&self.0), raw(child)) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        /// 结束 Job 里的全部进程（整棵树）。
        pub fn terminate(&self) {
            // SAFETY: Job 句柄有效。
            unsafe { TerminateJobObject(raw(&self.0), 1) };
        }
    }

    /// 本运行起的进程：句柄在，PID 不会被回收再分配。
    pub struct Process {
        handle: OwnedHandle,
        pub pid: u32,
    }

    impl Process {
        /// 出生标识 `win32:<创建时间 FILETIME>`（写法同派单）。
        pub fn birth(&self) -> Option<String> {
            let zero = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
            // SAFETY: 句柄有效，输出都是本地变量。
            let ok = unsafe { GetProcessTimes(raw(&self.handle), &mut c, &mut e, &mut k, &mut u) };
            let value = (u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime);
            (ok != 0 && value != 0).then(|| format!("win32:{value}"))
        }

        /// 等主进程退出，至多 `timeout`，`cancel` 置位时立刻返回。
        pub fn wait(&self, timeout: Option<Duration>, cancel: &Event) -> Waited {
            let ms = timeout.map_or(u32::MAX, |t| {
                u32::try_from(t.as_millis()).unwrap_or(u32::MAX - 1)
            });
            let handles = [raw(&self.handle), raw(&cancel.0)];
            // SAFETY: 两个句柄都有效。
            let r = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, ms) };
            if r == WAIT_OBJECT_0 {
                Waited::Exited(self.exit_code().unwrap_or(1))
            } else if r == WAIT_OBJECT_0 + 1 {
                Waited::Cancelled
            } else if r == WAIT_TIMEOUT {
                Waited::TimedOut
            } else {
                Waited::Exited(self.exit_code().unwrap_or(1))
            }
        }

        pub fn exit_code(&self) -> Option<u32> {
            let mut code = 0u32;
            // SAFETY: 句柄有效。
            (unsafe { GetExitCodeProcess(raw(&self.handle), &mut code) } != 0).then_some(code)
        }

        /// 还没退出。
        pub fn running(&self) -> bool {
            self.exit_code() == Some(259)
        }
    }

    /// 挂起创建好的进程，连同它的 Job 与两条输出管道的读端。
    pub struct Spawned {
        pub job: Job,
        pub process: Process,
        thread: OwnedHandle,
        pub stdout: File,
        pub stderr: File,
    }

    impl Spawned {
        /// 恢复主线程（§6.7 第 7 步）。
        pub fn resume(&self) -> io::Result<()> {
            // SAFETY: 线程句柄有效。
            if unsafe { ResumeThread(raw(&self.thread)) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
        let (mut r, mut w): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: 0,
        };
        // SAFETY: 输出指针指向本地变量。
        if unsafe { CreatePipe(&mut r, &mut w, &sa, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((owned(r)?, owned(w)?))
    }

    fn nul() -> io::Result<OwnedHandle> {
        let name = wide(std::ffi::OsStr::new("NUL"));
        // SAFETY: 名字以 0 结尾。
        owned(unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        })
    }

    struct AttrList(LPPROC_THREAD_ATTRIBUTE_LIST, #[allow(dead_code)] Vec<u8>);
    impl Drop for AttrList {
        fn drop(&mut self) {
            // SAFETY: 初始化成功过。
            unsafe { DeleteProcThreadAttributeList(self.0) };
        }
    }

    /// §6.7 第 5 步：建 Job、两个属性、挂起创建。任何一步失败都返回错误（Job 随之关闭），不退回别的做法。
    pub fn spawn_suspended(launch: &Launch<'_>) -> Result<Spawned, SpawnError> {
        let job_err = |error| SpawnError {
            stage: Stage::Job,
            error,
        };
        let proc_err = |error| SpawnError {
            stage: Stage::CreateProcess,
            error,
        };
        let last = io::Error::last_os_error;
        let job = Job::new().map_err(job_err)?;
        let (out_r, out_w) = pipe().map_err(proc_err)?;
        let (err_r, err_w) = pipe().map_err(proc_err)?;
        let stdin = nul().map_err(proc_err)?;
        let inherited = [raw(&stdin), raw(&out_w), raw(&err_w)];
        for h in inherited {
            // SAFETY: 句柄有效；只在下面的白名单里继承。
            if unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
                return Err(proc_err(last()));
            }
        }
        let mut size = 0usize;
        // SAFETY: 第一次调用只取大小。
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut size) };
        let mut buffer = vec![0u8; size];
        let list_ptr = buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        // SAFETY: 缓冲区大小来自上一次调用。
        if unsafe { InitializeProcThreadAttributeList(list_ptr, 2, 0, &mut size) } == 0 {
            return Err(job_err(last()));
        }
        let list = AttrList(list_ptr, buffer);
        let jobs = [raw(&job.0)];
        let job_size = if launch.fault == Fault::JobList {
            1 // 长度不对：系统拒绝（测试注入）。
        } else {
            std::mem::size_of_val(&jobs)
        };
        // SAFETY: `jobs` 活到 CreateProcessW 之后。
        if unsafe {
            UpdateProcThreadAttribute(
                list.0,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                jobs.as_ptr().cast(),
                job_size,
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        } == 0
        {
            return Err(job_err(last()));
        }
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
            return Err(proc_err(last()));
        }
        // SAFETY: 全零是 STARTUPINFOEXW 的合法初值。
        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = inherited[0];
        si.StartupInfo.hStdOutput = inherited[1];
        si.StartupInfo.hStdError = inherited[2];
        si.lpAttributeList = list.0;
        let application = if launch.fault == Fault::CreateProcess {
            wide(
                launch
                    .application
                    .with_extension("missing-for-test")
                    .as_os_str(),
            )
        } else {
            wide(launch.application.as_os_str())
        };
        let cwd = wide(launch.cwd.path().as_os_str());
        let mut line = wide(std::ffi::OsStr::new(launch.command_line));
        let mut env = launch.env.block();
        // SAFETY: 全零是 PROCESS_INFORMATION 的合法初值。
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: 字符串都以 0 结尾、活到调用之后；命令行缓冲可写。
        let ok = unsafe {
            CreateProcessW(
                application.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                CREATE_SUSPENDED
                    | CREATE_NO_WINDOW
                    | EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_UNICODE_ENVIRONMENT,
                env.as_mut_ptr().cast(),
                cwd.as_ptr(),
                &si.StartupInfo,
                &mut pi,
            )
        };
        let created = if ok == 0 { Err(last()) } else { Ok(()) };
        drop(list);
        created.map_err(proc_err)?;
        let process = Process {
            handle: owned(pi.hProcess).map_err(proc_err)?,
            pid: pi.dwProcessId,
        };
        let thread = owned(pi.hThread).map_err(proc_err)?;
        // 父进程这一份写端与 NUL 起完即关：子进程（与它的后代）关掉之后，读端读到 EOF。
        drop((out_w, err_w, stdin));
        Ok(Spawned {
            job,
            process,
            thread,
            stdout: File::from(out_r),
            stderr: File::from(err_r),
        })
    }

    /// 让卡在同步读上的线程返回（后代以外的进程意外握着写端时用）。
    pub fn cancel_blocking_read(thread: &std::thread::JoinHandle<()>) {
        use std::os::windows::io::AsRawHandle as _;
        // SAFETY: 线程句柄在 JoinHandle 活着期间有效。
        unsafe { CancelSynchronousIo(thread.as_raw_handle() as HANDLE) };
    }

    /// §6.11 的工作目录钉住：`root` 与 `segments` 的每一段都不跟随链接地打开；是重解析点或不是目录就拒绝。
    pub fn pin(root: &Path, segments: &[&str]) -> Result<Pinned, PinError> {
        let open = |p: &Path| -> Result<File, PinError> {
            let file = std::fs::OpenOptions::new()
                // 要有数据访问（列目录）：只有 FILE_READ_ATTRIBUTES 的句柄不参与共享检查，钉不住改名。
                .access_mode(FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(p)
                .map_err(|_| PinError)?;
            let attrs = file.metadata().map_err(|_| PinError)?.file_attributes();
            if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 || attrs & FILE_ATTRIBUTE_DIRECTORY == 0 {
                return Err(PinError);
            }
            Ok(file)
        };
        let mut path = root.to_path_buf();
        let mut handles = vec![open(&path)?];
        for s in segments {
            path.push(s);
            handles.push(open(&path)?);
        }
        Ok(Pinned { path, handles })
    }
}

#[cfg(not(windows))]
pub use other::*;

#[cfg(not(windows))]
mod other {
    use super::*;

    fn unsupported<T>() -> io::Result<T> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the runner is Windows-only",
        ))
    }

    pub fn system_dir() -> io::Result<PathBuf> {
        unsupported()
    }

    pub struct Event;
    impl Event {
        pub fn new() -> io::Result<Self> {
            Ok(Self)
        }
        pub fn set(&self) {}
    }

    pub struct Job;
    impl Job {
        pub fn new() -> io::Result<Self> {
            Ok(Self)
        }
        pub fn adopt(&self, _: &std::process::Child) -> io::Result<()> {
            Ok(())
        }
        pub fn terminate(&self) {}
    }

    pub struct Process {
        pub pid: u32,
    }
    impl Process {
        pub fn birth(&self) -> Option<String> {
            None
        }
        pub fn wait(&self, _: Option<Duration>, _: &Event) -> Waited {
            Waited::Exited(1)
        }
        pub fn exit_code(&self) -> Option<u32> {
            None
        }
        pub fn running(&self) -> bool {
            false
        }
    }

    pub struct Spawned {
        pub job: Job,
        pub process: Process,
        pub stdout: File,
        pub stderr: File,
    }
    impl Spawned {
        pub fn resume(&self) -> io::Result<()> {
            unsupported()
        }
    }

    pub fn spawn_suspended(_: &Launch<'_>) -> Result<Spawned, SpawnError> {
        unsupported().map_err(|error| SpawnError {
            stage: Stage::Job,
            error,
        })
    }

    pub fn cancel_blocking_read(_: &std::thread::JoinHandle<()>) {}

    pub fn pin(root: &Path, segments: &[&str]) -> Result<Pinned, PinError> {
        let mut path = root.to_path_buf();
        for s in segments {
            path.push(s);
        }
        Ok(Pinned {
            path,
            handles: Vec::new(),
        })
    }
}
