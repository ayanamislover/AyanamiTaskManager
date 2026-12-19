//! 带着密钥跑一条命令（`atm secret run`，ATM-D-805；规格 docs/secrets-vault.md §13）。
//!
//! - 命令在调用方自己的终端里跑：继承工作目录、环境与 stdin，只多出写明的几个变量；退出码原样带回。
//! - stdout 与 stderr 经遮罩原样转出：只替换出现的值（原文与常见编码），其余字节不动——不解码、不按行切，所以 GBK 输出、
//!   二进制、没换行的提示都照旧。短于 `MASK_MIN` 的值不遮（像 `1` 这样的值遮了会毁掉整段输出）。
//! - 整棵进程树在一个关闭即结束的 Job 里：`atm` 被结束，命令也跟着结束，不留下带着密钥的进程。主进程退出后再等
//!   [`PIPE_GRACE`] 收尾输出，仍占着输出的后代随 Job 结束。

use crate::limits::{MASK_MIN, PIPE_GRACE_S};
use crate::mask::{ByteMasker, Patterns};
use crate::plain::jcs_string;
use crate::program;
use crate::secret::SecretText;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
/// （JS `encodeURIComponent`）、JSON 字符串里的转义（`JSON.stringify(process.env)`）。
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
    vec![
        Zeroizing::new(value.to_vec()),
        percent(b"/"),
        percent(b"!'()*"),
        json,
    ]
}

/// 跑 `argv`，环境里多出 `vars`。返回命令的退出码。
pub fn run(argv: &[OsString], vars: &[(String, SecretText)]) -> io::Result<i32> {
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
) -> io::Result<i32> {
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
    let patterns = Patterns::build(&values)?;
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
            ByteMasker::new(patterns.clone()),
            out,
        ),
        pump(
            child.stderr.take().expect("piped"),
            ByteMasker::new(patterns),
            err,
        ),
    ];
    let status = child.wait()?;
    let until = Instant::now() + PIPE_GRACE;
    while !readers.iter().all(|r| r.is_finished()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    job.terminate();
    for reader in readers {
        let _ = reader.join();
    }
    Ok(status.code().unwrap_or(1))
}

fn pump(
    mut from: impl Read + Send + 'static,
    mut masker: ByteMasker,
    mut to: impl Write + Send + 'static,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = Zeroizing::new(vec![0u8; 65_536]);
        // 写不出去（读的人走了）也要把管道读空，命令才不会卡在写上。
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                break;
            }
            masker.feed(&buf[..n], &mut |bytes| {
                let _ = to.write_all(bytes);
            });
            let _ = to.flush();
        }
        masker.finish(&mut |bytes| {
            let _ = to.write_all(bytes);
        });
        let _ = to.flush();
    })
}
