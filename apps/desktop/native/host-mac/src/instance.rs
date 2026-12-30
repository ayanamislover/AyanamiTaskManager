//! 一个数据根只有一个实例。锁由系统管，进程没了自动放开；要主实例开窗口就给它发 SIGUSR1。
//!
//! 不能只靠 LaunchServices：它只拦 `open` 与双击，登录项和 Agent 唤醒是直接起可执行文件的。

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::time::Duration;

use atm_install_state::procs;
use libc::{SIGHUP, SIGINT, SIGTERM, SIGUSR1, c_int};

/// 持有到进程结束。
pub struct Primary(#[allow(dead_code)] File);

pub enum Started {
    Primary(Primary),
    /// 已经有一个在跑，这是它的进程号。
    Running(i32),
}

pub fn start(root: &Path) -> io::Result<Started> {
    let dir = root.join("runtime");
    std::fs::create_dir_all(&dir)?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("host.lock"))?;
    // 锁刚被抢走、进程号还没换成它的时，隔一会儿再看。
    for _ in 0..40 {
        match file.try_lock() {
            Ok(()) => {
                file.set_len(0)?;
                file.rewind()?;
                write!(file, "{}", std::process::id())?;
                return Ok(Started::Primary(Primary(file)));
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
        let mut text = String::new();
        file.rewind()?;
        file.read_to_string(&mut text)?;
        if let Some(pid) = text.parse().ok().filter(|pid| is_this_program(*pid)) {
            return Ok(Started::Running(pid));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(io::Error::other("host.lock is held but names no process"))
}

/// 文件里可能还是上一个实例的进程号，早被别的程序用上了：给它发 SIGUSR1 会让它退出。
fn is_this_program(pid: i32) -> bool {
    let Some(found) = u32::try_from(pid).ok().and_then(procs::find) else {
        return false;
    };
    let own = std::env::current_exe().unwrap_or_default();
    found
        .image
        .is_none_or(|image| image.file_name() == own.file_name())
}

pub fn ask_for_window(pid: i32) {
    // SAFETY: 只是发信号；`pid` 是此刻握着锁的那个进程。
    unsafe { libc::kill(pid, SIGUSR1) };
}

fn watched() -> libc::sigset_t {
    // SAFETY: `sigemptyset` 把整个集合初始化好。
    unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [SIGTERM, SIGINT, SIGHUP, SIGUSR1] {
            libc::sigaddset(&mut set, signal);
        }
        set
    }
}

/// 这几个信号改由 [`watch_signals`] 收。要在起任何线程之前调：新线程继承这份屏蔽。
pub fn block_signals() {
    // SAFETY: 集合已初始化；不要旧的屏蔽。
    unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &watched(), std::ptr::null_mut()) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    ShowWindow,
    Quit,
}

pub fn watch_signals(on: impl Fn(Signal) + Send + 'static) {
    std::thread::spawn(move || {
        let set = watched();
        let mut signal: c_int = 0;
        // SAFETY: 两个指针在调用期间都有效。
        while unsafe { libc::sigwait(&set, &mut signal) } == 0 {
            on(if signal == SIGUSR1 {
                Signal::ShowWindow
            } else {
                Signal::Quit
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 第二次启动认出在跑的那个；它没了以后，下一次启动就是主实例。
    #[test]
    fn the_second_start_finds_the_first() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/host-mac-unit/instance");
        let _ = std::fs::remove_dir_all(&root);
        let Started::Primary(first) = start(&root).unwrap() else {
            panic!("the first start is the primary one")
        };
        let Started::Running(pid) = start(&root).unwrap() else {
            panic!("two primaries for one data root")
        };
        assert_eq!(pid, std::process::id() as i32);
        drop(first);
        assert!(matches!(start(&root).unwrap(), Started::Primary(_)));
        assert!(!is_this_program(1), "launchd is not this program");
    }
}
