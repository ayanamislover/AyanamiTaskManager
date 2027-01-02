//! 带着密钥跑一条命令（`atm secret run`，ATM-D-805；规格 docs/secrets-vault.md §13）。
//!
//! - 命令在调用方自己的终端里跑：继承工作目录、环境与 stdin，只多出写明的几个变量；退出码原样带回。
//! - stdout 与 stderr 经遮罩原样转出：只替换出现的值（原文与常见编码），其余字节不动——不解码、不按行切，所以 GBK 输出、
//!   二进制、没换行的提示都照旧。短于 `MASK_MIN` 的值不遮（像 `1` 这样的值遮了会毁掉整段输出）。长值被程序按终端
//!   宽度折成几行时，每一段也遮（[`Patterns::build_wrapped`]）。
//! - 整棵进程树在一个关闭即结束的 Job 里：`atm` 被结束，命令也跟着结束，不留下带着密钥的进程。主进程退出后再等
//!   [`PIPE_GRACE`] 收尾输出，仍占着输出的后代随 Job 结束。
//! - macOS 没有 Job：命令留在调用方的进程组里，中断与挂断由终端或 Agent 照常送到；主进程退出后仍在后台的后代不结束，
//!   只是不再等它的输出。被信号结束的命令，退出码照 shell 的习惯是 128 加信号号。

use crate::fold::{FoldMasker, Values};
use crate::limits::{MASK_MIN, PIPE_GRACE_S};
use crate::plain::jcs_string;
use crate::program;
use crate::secret::SecretText;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const PIPE_GRACE: Duration = Duration::from_secs(PIPE_GRACE_S as u64);

/// 这个名字能当作放密钥的环境变量：合法，且不是会改变命令怎么跑的保留名（`PATH`、`TEMP` 等）。
pub fn variable_ok(name: &str) -> bool {
    program::env_name_ok(name)
        && !program::RESERVED_ENV
            .iter()
            .any(|r| r.eq_ignore_ascii_case(name))
}

/// 找要跑的程序：和在终端里敲一样，按 PATH 与 PATHEXT 找（`npm` 是 `npm.cmd`）。找不到时原样交给系统去报错。
fn locate(name: &str) -> PathBuf {
    let exts: Vec<String> = if Path::new(name).extension().is_some() {
        vec![String::new()]
    } else {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|e| e.starts_with('.'))
            .map(str::to_owned)
            .collect()
    };
    let dirs: Vec<PathBuf> = if name.contains(['\\', '/']) {
        vec![PathBuf::new()]
    } else {
        std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default()
    };
    for dir in dirs {
        for ext in &exts {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return std::path::absolute(&candidate).unwrap_or(candidate);
            }
        }
    }
    PathBuf::from(name)
}

/// 值与 [`crate::enc`] 之外、常用语言默认会打出来的写法：保留 `/` 的百分号编码（Python `quote`）、保留 `!'()*` 的
/// （JS `encodeURIComponent`）、JSON 字符串里的转义（`JSON.stringify(process.env)`，以及把非 ASCII 写成 `\uXXXX` 的 Python `json.dumps`）、本机
/// 代码页的字节（传统程序在中文 Windows 上打印的 GBK）。
fn spellings(value: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    let percent = |keep: &[u8]| {
        let mut out = Zeroizing::new(Vec::with_capacity(value.len() * 3));
        for b in value {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(b) || keep.contains(b) {
                out.push(*b);
            } else {
                out.extend_from_slice(format!("%{b:02X}").as_bytes());
            }
        }
        out
    };
    // 控制字符最多写成 6 个字节（`\u00XX`）；这种缓冲不许扩容。
    let mut json = Zeroizing::new(Vec::with_capacity(value.len() * 6 + 2));
    if let Ok(text) = std::str::from_utf8(value) {
        jcs_string(&mut *json, text);
        // 去掉两头的引号。
        json.pop();
        json.remove(0);
    }
    let mut out = vec![
        Zeroizing::new(value.to_vec()),
        percent(b"/"),
        percent(b"!'()*"),
    ];
    if value.iter().any(|b| *b >= 0x7f) {
        let mut ascii = Zeroizing::new(Vec::with_capacity(json.len() * 3));
        for c in std::str::from_utf8(&json).unwrap_or_default().chars() {
            if c < '\x7f' {
                ascii.push(c as u8);
            } else {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    ascii.extend_from_slice(format!("\\u{unit:04x}").as_bytes());
                }
            }
        }
        out.push(ascii);
        out.extend(code_pages(value));
    }
    out.push(json);
    out
}

/// 值在本机 ANSI 与 OEM 代码页里的字节。只收能原样还原的：表示不了的字会变成 `?`，拿去匹配会遮掉无关的输出（`git status`
/// 的 `??`）。
#[cfg(windows)]
fn code_pages(value: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    use windows_sys::Win32::Globalization::{
        CP_ACP, CP_OEMCP, MultiByteToWideChar, WideCharToMultiByte,
    };
    let text = std::str::from_utf8(value).unwrap_or_default();
    let wide: Zeroizing<Vec<u16>> = Zeroizing::new(text.encode_utf16().collect());
    [CP_ACP, CP_OEMCP]
        .into_iter()
        .filter_map(|page| {
            let mut out = Zeroizing::new(vec![0u8; wide.len() * 4]);
            // SAFETY: 两个缓冲的长度如实给出；默认字符按系统的来。
            let n = unsafe {
                WideCharToMultiByte(
                    page,
                    0,
                    wide.as_ptr(),
                    wide.len() as i32,
                    out.as_mut_ptr(),
                    out.len() as i32,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                )
            };
            out.truncate(usize::try_from(n).ok()?);
            let mut back = Zeroizing::new(vec![0u16; wide.len() + 1]);
            // SAFETY: 同上。
            let m = unsafe {
                MultiByteToWideChar(
                    page,
                    0,
                    out.as_ptr(),
                    n,
                    back.as_mut_ptr(),
                    back.len() as i32,
                )
            };
            back.truncate(usize::try_from(m).ok()?);
            (*back == *wide && out.len() >= MASK_MIN).then_some(out)
        })
        .collect()
}

#[cfg(not(windows))]
fn code_pages(_: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    Vec::new()
}

/// 命令跑完了。
#[derive(Debug)]
pub struct Finished {
    /// 命令的退出码。
    pub code: i32,
    /// 有输出没能写出去（例如重定向到的磁盘满了）：调用方拿到的输出不完整。读的人先走了（断管）不算。
    pub lost: Option<io::Error>,
}

/// 跑 `argv`，环境里多出 `vars`。`Err` 只表示命令没起来。
pub fn run(argv: &[OsString], vars: &[(String, SecretText)]) -> io::Result<Finished> {
    run_to(argv, vars, raw(io::stdout())?, raw(io::stderr())?)
}

/// 直接写句柄的输出，与命令自己写一样。`std::io::stdout` 写控制台时要求 UTF-8，GBK 输出会整段丢掉。
#[cfg(windows)]
fn raw(stream: impl std::os::windows::io::AsHandle) -> io::Result<std::fs::File> {
    Ok(stream.as_handle().try_clone_to_owned()?.into())
}

#[cfg(not(windows))]
fn raw(stream: impl std::os::fd::AsFd) -> io::Result<std::fs::File> {
    Ok(stream.as_fd().try_clone_to_owned()?.into())
}

/// 同 [`run`]，输出写到给定的地方（用例用）。
#[doc(hidden)]
pub fn run_to(
    argv: &[OsString],
    vars: &[(String, SecretText)],
    out: impl Write + Send + 'static,
    err: impl Write + Send + 'static,
) -> io::Result<Finished> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no command"))?;
    let spelled: Vec<Zeroizing<Vec<u8>>> = vars
        .iter()
        .map(|(_, v)| v.expose_secret().as_bytes())
        .filter(|v| v.len() >= MASK_MIN)
        .flat_map(spellings)
        .collect();
    let values: Vec<&[u8]> = spelled.iter().map(|v| v.as_slice()).collect();
    let values = Values::new(&values)?;
    drop(spelled);
    let mut command = Command::new(program.to_str().map_or_else(|| program.into(), locate));
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, value) in vars {
        command.env(name, value.expose_secret());
    }
    let job = crate::runner::Job::new()?;
    let mut child = command.spawn()?;
    // 命令对象里有值的副本，用完就丢。
    drop(command);
    if let Err(e) = job.adopt(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    let readers = [
        pump(
            child.stdout.take().expect("piped"),
            FoldMasker::new(values.clone()),
            out,
        ),
        pump(
            child.stderr.take().expect("piped"),
            FoldMasker::new(values),
            err,
        ),
    ];
    let status = child.wait()?;
    let until = Instant::now() + PIPE_GRACE;
    while !readers.iter().all(|r| r.is_finished()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    job.terminate();
    let mut lost = None;
    for reader in readers {
        // 没有 Job 可结束时，后台的后代还握着管道，读线程等不到头：不等它，它随进程一起走。
        if cfg!(not(windows)) && !reader.is_finished() {
            continue;
        }
        let failed = reader
            .join()
            .unwrap_or_else(|_| Some(io::Error::other("the output thread stopped")));
        lost = lost.or(failed);
    }
    Ok(Finished {
        code: exit_code(status),
        lost,
    })
}

#[cfg(windows)]
fn exit_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(1)
}

#[cfg(not(windows))]
fn exit_code(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .unwrap_or(1)
}

fn pump(
    mut from: impl Read + Send + 'static,
    mut masker: FoldMasker,
    mut to: impl Write + Send + 'static,
) -> std::thread::JoinHandle<Option<io::Error>> {
    std::thread::spawn(move || {
        let mut buf = Zeroizing::new(vec![0u8; 65_536]);
        // 第一次写失败就不再写，但仍把管道读空，命令才不会卡在写上。
        let mut failed: Option<io::Error> = None;
        let mut put = |bytes: &[u8]| {
            if failed.is_none() {
                failed = to.write_all(bytes).and_then(|()| to.flush()).err();
            }
        };
        let read = loop {
            match from.read(&mut buf) {
                Ok(0) => break None,
                Ok(n) => masker.feed(&buf[..n], &mut put),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break Some(e),
            }
        };
        masker.finish(&mut put);
        failed
            .or(read)
            .filter(|e| e.kind() != io::ErrorKind::BrokenPipe)
    })
}
