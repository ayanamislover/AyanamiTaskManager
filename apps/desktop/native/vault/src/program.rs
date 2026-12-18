//! 授权命令的程序、参数、环境变量名与工作目录规则（规格 §6.11；ADR-020 §3.2）。纯函数，加上保存授权时的程序解析
//! （只读文件系统）。运行时不再解析程序。
//!
//! 拒绝理由（`reason`）都是 §7.1 `SECRET_COMMAND_INVALID` 的枚举值：`INVALID_PROGRAM`、`UNSUPPORTED_EXTENSION`、
//! `CWD`、`BATCH_ARG`、`BATCH_PATH`。
//!
//! **特殊路径的支持边界**（批处理路径单项复核 P2-02；保存时就定，运行时不改写、不重新搜索）：
//!
//! | 路径 | 处置 |
//! |---|---|
//! | 盘符开头的普通绝对路径（`C:\…`） | 支持 |
//! | 尾随的 `.` 与空格 | 规范化后支持：`GetFullPathNameW`（Rust 的 `std::path::absolute`）去掉它们，保存与摘要用去掉之后的值 |
//! | 8.3 短名 | 直接启动（`.exe` `.com`）照存；批处理拒绝（`BATCH_PATH`）：保存的字符串须等于 `GetLongPathNameW` 的结果，`%~f0` 与保存值才能逐字比较 |
//! | UNC（`\\server\share\…`） | 拒绝（`INVALID_PROGRAM`）：网络位置的文件随时可被别人替换，也不在本机验收范围内 |
//! | 设备命名空间与扩展路径（`\\?\`、`\\.\`） | 拒绝（`INVALID_PROGRAM`）：`GetFullPathNameW`、文件存在检查与 cmd 加载批处理不是同一套语义 |
//! | 备用数据流（盘符之后再出现 `:`） | 拒绝（`INVALID_PROGRAM`）：不是支持的程序对象 |
//!
//! `%~f0` 的口径：受控验收脚本打印的 `%~f0` 与保存的程序路径逐字相等，只证明 cmd 用的是保存的那条路径、没有按 PATH
//! 重新搜索、引号边界没有截断；**不**证明文件身份（内容可以被同路径替换，ADR-020 不防 2）。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::limits::{ARG_BYTES_MAX, ENV_NAME_MAX, EXTRA_ARGS_MAX};

/// 程序解析的结果：存进授权、计入 `def_digest`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// 绝对路径。
    pub program: String,
    /// `.cmd` / `.bat` 时是系统目录下 `cmd.exe` 的绝对路径；直接启动时为 `None`。
    pub interpreter: Option<String>,
}

impl Resolved {
    pub fn is_batch(&self) -> bool {
        self.interpreter.is_some()
    }
}

/// 批处理路径里不允许的字符（控制字符另判）。`"` `%` `!` 与引号、展开直接相关，是必要限制；其余（`^` `&` `|`
/// `<` `>` `,` `;` `=`）在正确配对的引号里本来无害，按既有保守策略继续拒绝（复核 P3-02）。
pub const BATCH_PATH_FORBIDDEN: &[char] = &['"', '%', '!', '^', '&', '|', '<', '>', ',', ';', '='];

/// 批处理程序路径（`GetFullPathNameW` 之后的绝对路径）逐个 UTF-16 码元检查（§6.11）。空格与括号允许。
pub fn batch_path_ok(path: &str) -> bool {
    !path.is_empty()
        && path.encode_utf16().all(|u| {
            !(u < 0x20 || u == 0x7f)
                && !BATCH_PATH_FORBIDDEN
                    .iter()
                    .any(|&c| u32::from(u) == c as u32)
        })
}

/// 批处理的固定参数：非空，只含 `A-Z a-z 0-9 _ - . : / \ @ +`（裸参数，§6.11）。
pub fn bare_arg_ok(arg: &str) -> bool {
    !arg.is_empty()
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'_' | b'-' | b'.' | b':' | b'/' | b'\\' | b'@' | b'+')
        })
}

/// 一项参数（固定或追加）：不超过 `ARG_BYTES_MAX` 字节，不含 NUL。
pub fn arg_ok(arg: &str) -> bool {
    arg.len() <= ARG_BYTES_MAX && !arg.contains('\0')
}

/// 追加参数：只对直接启动；至多 `EXTRA_ARGS_MAX` 项，每项 [`arg_ok`]。
pub fn extra_args_ok(args: &[String]) -> bool {
    args.len() <= EXTRA_ARGS_MAX && args.iter().all(|a| arg_ok(a))
}

/// C 运行库的一个参数（与派单 `native/dispatch/src/launch.rs` 的 `crt_quote` 同一规则：libuv `quote_cmd_arg`）。
pub fn crt_quote(arg: &str) -> String {
    if !arg.is_empty()
        && !arg
            .chars()
            .any(|c| matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '"'))
    {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    let mut slashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(slashes));
                slashes = 0;
                out.push(c);
            }
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

/// 命令行（§6.11）。直接启动：`crt_quote(program)` 加每个参数的 `crt_quote`；批处理：
/// `cmd.exe /d /s /c ""<program>" <参数…>"`（`lpApplicationName` 是解释器）。
///
/// `/s` 必须有：它让 cmd 统一按「去掉 `/c` 之后字符串的第一个与最后一个 `"`」处理，剩下的 `"<program>" <参数…>`
/// 照普通命令解析，程序路径是第一个带引号的记号。不带 `/s` 时 cmd 按旧的启发式决定是否保留引号（条件之一是
/// 整个字符串恰好两个引号、引号之间至少有一个空白），这里的格式本来就有四个引号，不满足那些条件；所以要的不是
/// 「避开启发式」，而是始终采用同一条剥离规则（复核 P3-01）。
pub fn command_line(resolved: &Resolved, argv: &[String], extra: &[String]) -> String {
    if resolved.is_batch() {
        let mut inner = format!("\"{}\"", resolved.program);
        for a in argv {
            inner.push(' ');
            inner.push_str(a);
        }
        return format!("cmd.exe /d /s /c \"{inner}\"");
    }
    let mut line = crt_quote(&resolved.program);
    for a in argv.iter().chain(extra) {
        line.push(' ');
        line.push_str(&crt_quote(a));
    }
    line
}

/// 环境变量名：`[A-Za-z_][A-Za-z0-9_]{0,127}`（§2.4 `ENV_NAME`）。
pub fn env_name_ok(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_alphabetic() || b == b'_')
        && name.len() <= ENV_NAME_MAX
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// 不能被授权设置或绑定的环境变量名（§6.11，不分大小写）。派单清理清单里的名字由调用方另外传入（同一份清单）。
pub const RESERVED_ENV: &[&str] = &[
    "PATH",
    "PATHEXT",
    "COMSPEC",
    "SYSTEMROOT",
    "WINDIR",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "HOMEDRIVE",
    "HOMEPATH",
];

/// 工作目录 `cwd_rel`（§6.11）：相对路径；按 `\` 与 `/` 切段；不得有空段、`.`（整个值为 `.` 除外）、`..`、含 `:`
/// 的段。返回切好的段（`.` 时为空）。
pub fn cwd_segments(cwd_rel: &str) -> Option<Vec<&str>> {
    if cwd_rel == "." {
        return Some(Vec::new());
    }
    let segments: Vec<&str> = cwd_rel.split(['\\', '/']).collect();
    segments
        .iter()
        .all(|s| !s.is_empty() && *s != "." && *s != ".." && !s.contains(':') && !s.contains('\0'))
        .then_some(segments)
}

/// 程序解析的拒绝理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    InvalidProgram,
    UnsupportedExtension,
    BatchPath,
}

impl Invalid {
    pub const fn reason(self) -> &'static str {
        match self {
            Invalid::InvalidProgram => "INVALID_PROGRAM",
            Invalid::UnsupportedExtension => "UNSUPPORTED_EXTENSION",
            Invalid::BatchPath => "BATCH_PATH",
        }
    }
}

/// 解析时用到的宿主环境（保存授权的那一刻）。
pub struct Lookup<'a> {
    pub path: Option<&'a OsStr>,
    pub pathext: Option<&'a OsStr>,
    /// `GetSystemDirectoryW()`。
    pub system_dir: &'a Path,
}

/// 程序解析（§6.11，保存授权时）：含 `\` 或 `/` 的输入取绝对路径（文件必须存在）；否则按 PATH 依次找，没有扩展名时
/// 依次试 PATHEXT；按扩展名决定直接启动还是固定 `cmd.exe` 解释器。
pub fn resolve(input: &str, lookup: &Lookup<'_>) -> Result<Resolved, Invalid> {
    if input.is_empty() || input.contains('\0') {
        return Err(Invalid::InvalidProgram);
    }
    let found = if input.contains(['\\', '/']) {
        let abs = std::path::absolute(input).map_err(|_| Invalid::InvalidProgram)?;
        abs.is_file().then_some(abs)
    } else {
        search(input, lookup)
    }
    .ok_or(Invalid::InvalidProgram)?;
    let program = found.to_str().ok_or(Invalid::InvalidProgram)?.to_owned();
    if !plain_drive_path(&program) {
        return Err(Invalid::InvalidProgram);
    }
    let extension = Path::new(&program)
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("exe" | "com") => Ok(Resolved {
            program,
            interpreter: None,
        }),
        Some("cmd" | "bat") => {
            if !batch_path_ok(&program) || !long_form(&program) {
                return Err(Invalid::BatchPath);
            }
            let cmd = lookup.system_dir.join("cmd.exe");
            if !cmd.is_file() {
                return Err(Invalid::InvalidProgram);
            }
            Ok(Resolved {
                program,
                interpreter: Some(cmd.to_str().ok_or(Invalid::InvalidProgram)?.to_owned()),
            })
        }
        _ => Err(Invalid::UnsupportedExtension),
    }
}

/// 盘符开头的普通绝对路径：`X:\` 之后不再有 `:`（备用数据流），不是 UNC、`\\?\`、`\\.\`。
pub fn plain_drive_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() > 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && b[2] == b'\\'
        && !path[2..].contains(':')
}

fn search(name: &str, lookup: &Lookup<'_>) -> Option<PathBuf> {
    let has_extension = Path::new(name).extension().is_some();
    let exts: Vec<String> = if has_extension {
        vec![String::new()]
    } else {
        lookup
            .pathext
            .and_then(OsStr::to_str)
            .unwrap_or(".COM;.EXE;.BAT;.CMD")
            .split(';')
            .filter(|e| !e.is_empty())
            // 保存的路径用小写扩展名（PATHEXT 习惯大写，文件系统不分大小写；文件名通常是小写）。
            .map(str::to_ascii_lowercase)
            .collect()
    };
    for dir in std::env::split_paths(lookup.path?) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for ext in &exts {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return std::path::absolute(candidate).ok();
            }
        }
    }
    None
}

/// 保存的字符串就是长名形式（不含 8.3 短名）。非 Windows 平台没有短名，恒为真。
#[cfg(windows)]
pub fn long_form(path: &str) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;
    let wide: Vec<u16> = OsStr::new(path).encode_wide().chain(Some(0)).collect();
    let mut buf = vec![0u16; 32_768];
    // SAFETY: 输入以 0 结尾；输出缓冲大小如实给出。
    let n = unsafe { GetLongPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 || n as usize >= buf.len() {
        return false;
    }
    String::from_utf16(&buf[..n as usize]).is_ok_and(|long| long == path)
}

#[cfg(not(windows))]
pub fn long_form(_: &str) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_paths_allow_spaces_and_parentheses_only() {
        for ok in [
            r"C:\Program Files\nodejs\pnpm.cmd",
            r"C:\Program Files (x86)\a b\x.cmd",
            r"C:\paren(x)\echoargs.cmd",
            r"C:\with space\a.bat",
        ] {
            assert!(batch_path_ok(ok), "{ok}");
        }
        for bad in [
            r"C:\100%\x.cmd",
            r"C:\a&b\x.cmd",
            r"C:\a) & calc (b\x.cmd",
            "C:\\a\"b\\x.cmd",
            r"C:\a!b\x.cmd",
            r"C:\a^b\x.cmd",
            r"C:\a|b\x.cmd",
            r"C:\a<b\x.cmd",
            r"C:\a>b\x.cmd",
            r"C:\a,b\x.cmd",
            r"C:\a;b\x.cmd",
            r"C:\a=b\x.cmd",
            "C:\\a\nb\\x.cmd",
            "C:\\a\tb\\x.cmd",
            "C:\\a\0b\\x.cmd",
            "C:\\a\u{7f}b\\x.cmd",
            "C:\\a\u{1f}b\\x.cmd",
            "",
        ] {
            assert!(!batch_path_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn bare_args_are_a_closed_set() {
        assert!(bare_arg_ok("AZaz09_-.:/\\@+"));
        for bad in [
            "", "a b", "a\"", "%x%", "!x", "a^", "a&b", "a|b", "<", ">", "(", ")", ",", ";", "=",
            "é", "\t",
        ] {
            assert!(!bare_arg_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn command_lines_follow_the_two_formats() {
        let direct = Resolved {
            program: r"C:\Tools\a b.exe".into(),
            interpreter: None,
        };
        assert_eq!(
            command_line(
                &direct,
                &["x".into(), "y z".into()],
                &["q\\\"".into(), String::new()]
            ),
            r#""C:\Tools\a b.exe" x "y z" "q\\\"" """#
        );
        let batch = Resolved {
            program: r"C:\Program Files (x86)\a b\x.cmd".into(),
            interpreter: Some(r"C:\Windows\System32\cmd.exe".into()),
        };
        assert_eq!(
            command_line(&batch, &["deploy".into(), "--prod".into()], &[]),
            r#"cmd.exe /d /s /c ""C:\Program Files (x86)\a b\x.cmd" deploy --prod""#
        );
        assert_eq!(
            command_line(&batch, &[], &[]),
            r#"cmd.exe /d /s /c ""C:\Program Files (x86)\a b\x.cmd"""#
        );
    }

    #[test]
    fn env_names_and_cwd_segments() {
        assert!(
            env_name_ok("A") && env_name_ok("_x9") && env_name_ok(&format!("A{}", "b".repeat(127)))
        );
        for bad in [
            "",
            "9A",
            "A-B",
            "A B",
            "é",
            &format!("A{}", "b".repeat(128)),
        ] {
            assert!(!env_name_ok(bad), "{bad}");
        }
        assert_eq!(cwd_segments("."), Some(vec![]));
        assert_eq!(cwd_segments(r"a\b/c"), Some(vec!["a", "b", "c"]));
        for bad in [
            "", "a\\\\b", "./a", "a/./b", "a/..", "C:", "a/b:c", "a/", "/a",
        ] {
            assert_eq!(cwd_segments(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_plain_drive_paths_are_programs() {
        assert!(plain_drive_path(r"C:\x\a.exe"));
        for bad in [
            r"\\server\share\a.exe",
            r"\\?\C:\a.exe",
            r"\\.\C:\a.exe",
            r"C:\a.exe:stream",
            "C:a.exe",
            r"C:\",
        ] {
            assert!(!plain_drive_path(bad), "{bad}");
        }
    }
}
