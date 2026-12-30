//! 起 git：固定参数、不经 shell、没有终端，一个 [`Git`] 上的命令共用一个截止时间。
//!
//! 关掉 `core.fsmonitor` 与仓库自己的钩子：目录是 Agent 给的，仓库配置不可信，查一次状态、做一次快照都不该让里面的程序
//! 跑起来。

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// stderr 最多留这么多，只用来说明失败的原因。
const ERR_MAX: u64 = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum GitError {
    NotGit,
    Timeout,
    /// git 说的第一行错误；没起来、没说时是空串。
    Failed(String),
}

#[derive(Clone)]
pub struct Git {
    dir: PathBuf,
    deadline: Instant,
    env: Vec<(&'static str, OsString)>,
}

pub struct Output {
    pub bytes: Vec<u8>,
    /// 到了上限：只有前面一段，后面的没有读，命令也停掉了。
    pub cut: bool,
}

impl Output {
    pub fn text(self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
}

impl Git {
    pub fn new(dir: &Path, limit: Duration) -> Git {
        Git {
            dir: dir.to_path_buf(),
            deadline: Instant::now() + limit,
            env: Vec::new(),
        }
    }

    /// 换一个目录，截止时间不变。
    pub fn at(&self, dir: &Path) -> Git {
        Git {
            dir: dir.to_path_buf(),
            ..self.clone()
        }
    }

    pub fn env(mut self, name: &'static str, value: impl Into<OsString>) -> Git {
        self.env.push((name, value.into()));
        self
    }

    /// 跑一次，返回 stdout，最多 `max` 字节。`input` 喂给 stdin。
    pub fn run(&self, args: &[&str], input: &[u8], max: usize) -> Result<Output, GitError> {
        let failed = |_| GitError::Failed(String::new());
        let mut cmd = Command::new("git");
        cmd.args(["-c", "core.fsmonitor=false", "-c", "core.quotepath=false"])
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(args)
            .current_dir(&self.dir)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            // 只看 `dir`：宿主自己是从某个 git 命令里起来的时，别跟着它的仓库走。
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .envs(self.env.iter().map(|(n, v)| (n, v)))
            .stdin(match input {
                [] => Stdio::null(),
                _ => Stdio::piped(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // 下面靠英文原文认「不在仓库里」。
        #[cfg(unix)]
        cmd.env("LC_ALL", "C");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(failed)?;
        // 三路各有各的线程，免得哪一头写满管道卡住。stdout 读过上限就关上，git 自己也就写不下去、退出了。
        if let Some(mut stdin) = child.stdin.take() {
            let input = input.to_vec();
            std::thread::spawn(move || stdin.write_all(&input));
        }
        let read = |pipe: Option<Box<dyn Read + Send>>, max: u64| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                if let Some(pipe) = pipe {
                    let _ = pipe.take(max).read_to_end(&mut bytes);
                }
                bytes
            })
        };
        let out = read(
            child.stdout.take().map(|p| Box::new(p) as _),
            max as u64 + 1,
        );
        let err = read(child.stderr.take().map(|p| Box::new(p) as _), ERR_MAX);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < self.deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => {
                    // 是我们起的，到时间就结束它。
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(GitError::Timeout);
                }
            }
        };
        let mut bytes = out.join().unwrap_or_default();
        let cut = bytes.len() > max;
        if cut || status.success() {
            bytes.truncate(max);
            return Ok(Output { bytes, cut });
        }
        let said = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
        // 后一句是 git 2.56 起对「`.git` 文件指的地方没有了」的说法，以前也说前一句。
        let none = [
            "not a git repository",
            "gitfile does not point to a valid repository",
        ];
        if none.iter().any(|s| said.to_lowercase().contains(s)) {
            return Err(GitError::NotGit);
        }
        let line = said.lines().find(|l| !l.starts_with("warning:"));
        Err(GitError::Failed(line.unwrap_or_default().trim().to_owned()))
    }

    /// 没有输入、输出不大的命令，去掉首尾空白。
    pub fn line(&self, args: &[&str]) -> Result<String, GitError> {
        Ok(self.run(args, b"", 64 * 1024)?.text().trim().to_owned())
    }
}

/// `git status --porcelain=v2 --branch` 的参数。
pub const STATUS: [&str; 5] = [
    "status",
    "--porcelain=v2",
    "--branch",
    "--no-ahead-behind",
    "--untracked-files=normal",
];

/// 状态输出里每处改动一行。
pub fn changed(status: &str) -> impl Iterator<Item = &str> {
    status
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// [`STATUS`] 输出里的 `(提交, 分支, 有没有改动)`。还没有提交时提交是 `None`，游离时分支是 `None`。
pub fn parse_status(out: &str) -> (Option<String>, Option<String>, bool) {
    let header = |name: &str, none: &str| {
        out.lines()
            .find_map(|line| line.strip_prefix(name))
            .map(str::trim)
            .filter(|value| !value.is_empty() && *value != none)
            .map(str::to_owned)
    };
    (
        header("# branch.oid ", "(initial)"),
        header("# branch.head ", "(detached)"),
        changed(out).next().is_some(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_ends_at_the_deadline_and_a_long_output_is_cut() {
        let git = Git::new(Path::new("."), Duration::ZERO);
        // 在等输入，不会自己结束。
        let input = vec![b'a'; 1 << 20];
        let slow = git.run(&["hash-object", "--stdin"], &input, 100);
        assert_eq!(slow.err(), Some(GitError::Timeout));
        let git = Git::new(Path::new("."), Duration::from_secs(20));
        let cut = git.run(&["help", "-a"], b"", 100).unwrap();
        assert_eq!((cut.bytes.len(), cut.cut), (100, true));
        let whole = git.run(&["version"], b"", 100).unwrap();
        assert!(!whole.cut && whole.text().starts_with("git version "));
    }

    #[test]
    fn a_status_is_read_from_its_headers_and_entries() {
        assert_eq!(
            parse_status("# branch.oid abc\n# branch.head topic/x\n"),
            (Some("abc".into()), Some("topic/x".into()), false)
        );
        assert_eq!(
            parse_status("# branch.oid (initial)\n# branch.head (detached)\n? new.txt\n"),
            (None, None, true)
        );
    }
}
