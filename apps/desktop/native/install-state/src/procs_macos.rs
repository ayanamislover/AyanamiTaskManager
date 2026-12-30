//! macOS 上按 pid 查进程（libproc）。atm-mcp 桥在另一个工作区，用 `#[path]` 编译这同一个文件：服务拿桥报来的
//! 出生时间逐刻度比（`atm_jobs::liveness`），差一刻就把活着的会话当成已退出，所以来源与换算只能有这一份。

/// 1601 年到 1970 年的 100 ns 刻度数。
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
/// 每微秒的刻度数。
const TICKS_PER_US: u64 = 10;

pub struct Raw {
    pub parent: u32,
    /// 可执行文件的名字，没有目录；登录 shell 也是 `zsh`，不是 `-zsh`。只有桥用（跳过 shell）。
    #[allow(dead_code)]
    pub name: String,
    /// 出生时间，FILETIME 刻度。
    pub created: u64,
}

/// 系统给的出生时间精确到微秒。
fn ticks(seconds: u64, micros: u64) -> u64 {
    UNIX_EPOCH_TICKS + (seconds * 1_000_000 + micros) * TICKS_PER_US
}

/// 没有这个进程、已经退出，或者是别的用户的进程：`None`。
pub fn look(pid: u32) -> Option<Raw> {
    let id = i32::try_from(pid).ok().filter(|id| *id > 0)?;
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: 全零是合法的初值。
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    // SAFETY: 缓冲区就是这个结构，长度如实给出。
    let got =
        unsafe { libc::proc_pidinfo(id, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    if got != size || info.pbi_status == libc::SZOMB {
        return None;
    }
    let text = |raw: &[libc::c_char]| {
        let bytes: Vec<u8> = raw
            .iter()
            .map(|c| *c as u8)
            .take_while(|b| *b != 0)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    // `pbi_name` 比 `pbi_comm` 长一倍；有的进程没有它。
    let name = Some(text(&info.pbi_name))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| text(&info.pbi_comm));
    Some(Raw {
        parent: info.pbi_ppid,
        name,
        created: ticks(info.pbi_start_tvsec, info.pbi_start_tvusec),
    })
}

/// 可执行文件的路径。桥不用。
#[allow(dead_code)]
pub fn image(pid: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let id = i32::try_from(pid).ok()?;
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: 缓冲区长度如实给出；返回写进去的字节数。
    let n = unsafe { libc::proc_pidpath(id, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    buffer.truncate(usize::try_from(n).ok().filter(|n| *n > 0)?);
    Some(std::ffi::OsString::from_vec(buffer).into())
}

/// `kill(pid, 0)`；没有权限也说明它在。
pub fn pid_alive(pid: u32) -> bool {
    // 负数与 0 是进程组，不是进程。
    let Some(id) = i32::try_from(pid).ok().filter(|id| *id > 0) else {
        return false;
    };
    // SAFETY: 信号 0 只检查，不发送。
    let sent = unsafe { libc::kill(id, 0) } == 0;
    sent || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 与 Windows 的 FILETIME 同一把尺：2026-01-01T00:00:00.000001Z。
    #[test]
    fn a_birth_time_is_in_filetime_ticks() {
        assert_eq!(ticks(0, 0), 116_444_736_000_000_000);
        assert_eq!(ticks(1_767_225_600, 1), 134_116_992_000_000_010);
    }

    #[test]
    fn this_process_and_its_parent_are_found() {
        let me = look(std::process::id()).unwrap();
        assert_eq!(me.parent, std::os::unix::process::parent_id());
        assert!(!me.name.is_empty() && !me.name.contains('/'), "{}", me.name);
        assert_eq!(look(std::process::id()).unwrap().created, me.created);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros() as u64;
        assert!(me.created <= UNIX_EPOCH_TICKS + now * TICKS_PER_US);
        let parent = look(me.parent).unwrap();
        assert!(parent.created <= me.created);
    }

    /// 出生时间是系统记下的，不是查的那一刻：起一个子进程，隔一会儿再查仍是同一个数，落在起它的前后之间。
    #[test]
    fn a_child_keeps_the_birth_time_it_was_started_at() {
        let clock = || {
            UNIX_EPOCH_TICKS
                + std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_micros() as u64
                    * TICKS_PER_US
        };
        let before = clock();
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let after = clock();
        let born = look(child.id()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(look(child.id()).unwrap().created, born.created);
        // 两个时钟接口的取整可能差一点：放宽 1 ms。
        let near = before - 10_000..=after + 10_000;
        assert!(near.contains(&born.created), "{near:?} {}", born.created);
        assert_eq!(born.parent, std::process::id());
        assert!(pid_alive(child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(look(child.id()).is_none());
        assert!(!pid_alive(child.id()));
    }

    #[test]
    fn a_pid_that_is_a_process_group_to_kill_is_not_alive() {
        assert!(pid_alive(std::process::id()));
        // 当成 i32 是 -15：`kill(-15, 0)` 问的是进程组。
        for pid in [0, 0xFFFF_FFF1, u32::MAX] {
            assert!(!pid_alive(pid), "{pid}");
            assert!(look(pid).is_none(), "{pid}");
        }
    }
}
