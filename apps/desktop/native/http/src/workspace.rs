//! begin 在服务之外要做的文件系统与 git 工作（W4d；04 L-009、L-010、C-L03；2.x
//! `registry-workspace.ts` 的 `identifyProject`、`engineering-metrics/git-context.ts`）。
//!
//! - cwd → realpath（去掉 Windows 的 verbatim 前缀，与 2.x `realpathSync.native` 同形）→ `path_key`；
//! - `.ayanami-task/project.json` marker 里的 project_id；
//! - `git rev-parse --git-common-dir`（同一仓库的其他 worktree 归同一个项目）与 begin 的 git 上下文；
//! - 建项目之后在用户目录写 marker 与 git `info/exclude`（不能放进写事务，失败如实报告）。
//!
//! git 只以固定参数直接启动（不经 shell），有时限，并关掉 `core.fsmonitor`：仓库配置里的 fsmonitor
//! 钩子会被 `git status` 执行，Agent 给的 cwd 不可信（2.x 没有这道防护）。

use atm_service::session::{GitContext, ProjectSelector};
use atm_service::work::GitFacts;
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 单个 git 命令的时限（2.x：1.5 s）。
const GIT_TIMEOUT: Duration = Duration::from_millis(1500);
/// git 输出的上限：超出的部分丢弃（工作区很大时 `status --porcelain` 可能很长，这里只关心有没有）。
const GIT_OUTPUT_MAX: usize = 64 * 1024;

/// 去掉 `\\?\` / `\\?\UNC\` 前缀，得到 2.x 那样的普通路径。
pub fn display_path(p: &Path) -> String {
    let s = p.display().to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        s
    }
}

/// realpath；不存在时返回 None。
pub fn canonical(cwd: &str) -> Option<String> {
    std::fs::canonicalize(cwd).ok().map(|p| display_path(&p))
}

/// begin 的项目选择器：显式代码之外，按 cwd 算路径键、读 marker、问 git common dir。
/// cwd 不存在时只给 canonical_path（原样），由服务按「没有匹配」处理。
pub fn selector(code: Option<String>, cwd: Option<&str>) -> ProjectSelector {
    let mut s = ProjectSelector {
        code,
        ..ProjectSelector::default()
    };
    let Some(cwd) = cwd.map(str::trim).filter(|c| !c.is_empty()) else {
        return s;
    };
    let Some(real) = canonical(cwd) else {
        s.canonical_path = Some(cwd.to_owned());
        return s;
    };
    s.path_key = Some(atm_store::paths::path_key(&real));
    s.marker_project_id = marker(Path::new(&real));
    s.git_common_dir = git(Path::new(&real), &["rev-parse", "--git-common-dir"])
        .ok()
        .and_then(|out| absolute(Path::new(&real), &out));
    s.canonical_path = Some(real);
    s
}

/// 目录所在仓库的 git common dir（同一仓库的其他 worktree 归同一个项目）。不在仓库里是 `None`。
pub fn git_common_dir(dir: &str) -> Option<String> {
    let dir = Path::new(dir);
    git(dir, &["rev-parse", "--git-common-dir"])
        .ok()
        .and_then(|out| absolute(dir, &out))
}

/// `.ayanami-task/project.json` 里的 project_id（L-010）。读不出、不是 JSON、没有 id 都当没有 marker。
fn marker(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(".ayanami-task").join("project.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v["project_id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// git 输出的路径相对 cwd；规范化后返回（不存在就用拼接后的原样）。
fn absolute(cwd: &Path, out: &str) -> Option<String> {
    let t = out.trim();
    if t.is_empty() {
        return None;
    }
    let p = cwd.join(t);
    Some(std::fs::canonicalize(&p).map_or_else(|_| display_path(&p), |r| display_path(&r)))
}

/// git 失败的原因（与 2.x `GitContextError` 同名）。
#[derive(Debug, PartialEq, Eq)]
pub enum GitError {
    NotGit,
    Timeout,
    Failed,
}

/// 以固定参数跑一次 git，返回 stdout。没有 shell、没有输入、有时限；超时就结束这个子进程（它是我们起的）。
pub fn git(cwd: &Path, args: &[&str]) -> Result<String, GitError> {
    #[cfg(test)]
    tests::RUNS.with(|runs| runs.set(runs.get() + 1));
    let mut cmd = Command::new("git");
    cmd.args(["-c", "core.fsmonitor=false", "-c", "core.quotepath=false"])
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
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
    let mut child = cmd.spawn().map_err(|_| GitError::Failed)?;
    // 先把两路输出读走，免得子进程写满管道卡住。
    let mut stdout = child.stdout.take().ok_or(GitError::Failed)?;
    let mut stderr = child.stderr.take().ok_or(GitError::Failed)?;
    let out = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut stdout)
            .take(GIT_OUTPUT_MAX as u64)
            .read_to_end(&mut buf);
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
        buf
    });
    let err = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut stderr)
            .take(GIT_OUTPUT_MAX as u64)
            .read_to_end(&mut buf);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        buf
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < GIT_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(5))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(GitError::Timeout);
            }
        }
    };
    let out = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    if status.success() {
        Ok(out)
    } else if format!("{err}\n{out}")
        .to_lowercase()
        .contains("not a git repository")
    {
        Err(GitError::NotGit)
    } else {
        Err(GitError::Failed)
    }
}

/// begin 的 git 上下文（2.x `inspectGitContext`）。
///
/// 每次开工、写进度、完成、收尾都要取一次，而每起一个 git 进程在 Windows 上要几十毫秒，所以能一次问完的就
/// 一次问：主工作区两个进程，链接工作区三个（以前是七到八个，中位 420 ms，ATM-T-1323）。
pub fn git_context(cwd: &str) -> GitContext {
    let unavailable = |error: &str| GitContext {
        available: false,
        branch: None,
        head: None,
        repo_root: None,
        worktree_root: None,
        common_dir: None,
        is_linked_worktree: None,
        detached: None,
        dirty: None,
        error: Some(error.to_owned()),
    };
    let Some(real) = canonical(cwd) else {
        return unavailable("WORKTREE_MISSING");
    };
    let dir = PathBuf::from(&real);
    let places = match git(
        &dir,
        &[
            "rev-parse",
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-common-dir",
        ],
    ) {
        Ok(out) => out,
        Err(GitError::NotGit) => return unavailable("NOT_GIT"),
        Err(GitError::Timeout) => return unavailable("COMMAND_TIMEOUT"),
        Err(GitError::Failed) => return unavailable("COMMAND_FAILED"),
    };
    let mut places = places.lines().map(|line| absolute(&dir, line));
    let Some(worktree_root) = places.next().flatten() else {
        return unavailable("COMMAND_FAILED");
    };
    let (git_dir, common_dir) = (places.next().flatten(), places.next().flatten());
    let is_linked_worktree = match (&git_dir, &common_dir) {
        (Some(g), Some(c)) => Some(g.to_lowercase() != c.to_lowercase()),
        _ => None,
    };
    let run = |args: &[&str]| git(&dir, args).ok();
    // 仓库太大、扫不完工作区时只丢「有没有改动」这一项，提交与分支照取。
    let (head, branch, dirty) = run(&[
        "status",
        "--porcelain=v2",
        "--branch",
        "--no-ahead-behind",
        "--untracked-files=normal",
    ])
    .map(|out| {
        let (head, branch, dirty) = parse_status(&out);
        (head, branch, Some(dirty))
    })
    .unwrap_or_else(|| {
        let one = |args: &[&str]| {
            run(args)
                .map(|o| o.trim().to_owned())
                .filter(|s| !s.is_empty())
        };
        (
            one(&["rev-parse", "HEAD"]),
            one(&["branch", "--show-current"]),
            None,
        )
    });
    // 只有链接工作区的主仓库在别处，才要问它在哪。
    let repo_root = (is_linked_worktree != Some(false))
        .then(|| run(&["worktree", "list", "--porcelain"]))
        .flatten()
        .and_then(|o| {
            o.lines()
                .find_map(|l| l.strip_prefix("worktree "))
                .and_then(|p| absolute(&dir, p))
        })
        .unwrap_or_else(|| worktree_root.clone());
    GitContext {
        available: true,
        detached: head.as_ref().map(|_| branch.is_none()),
        branch,
        head,
        repo_root: Some(repo_root),
        worktree_root: Some(worktree_root),
        common_dir,
        is_linked_worktree,
        dirty,
        error: None,
    }
}

/// 交给另一台电脑那一刻的代码状态（ADR-021）：分支、提交、几处没提交、有没有没推送的。两个 git 进程，各有时限；
/// 不在仓库里、或没查出来是 `None`。
pub fn git_facts(cwd: &str) -> Option<GitFacts> {
    let dir = PathBuf::from(canonical(cwd)?);
    let status = git(
        &dir,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--no-ahead-behind",
            "--untracked-files=normal",
        ],
    )
    .ok()?;
    let (head, branch, _) = parse_status(&status);
    // 哪个远端分支上都没有的提交，一个就够说明问题；从来没推过的分支、没有远端的仓库也认得出。
    let unpushed = head.as_ref().and_then(|_| {
        git(
            &dir,
            &["rev-list", "--max-count=1", "HEAD", "--not", "--remotes"],
        )
        .ok()
        .map(|out| !out.trim().is_empty())
    });
    Some(GitFacts {
        branch,
        head,
        uncommitted: changed(&status).count(),
        unpushed,
    })
}

/// 状态输出里每处改动一行。
fn changed(status: &str) -> impl Iterator<Item = &str> {
    status
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// `git status --porcelain=v2 --branch` 的 `(提交, 分支, 有没有改动)`。还没有提交时提交是 `None`，
/// 游离时分支是 `None`。
fn parse_status(out: &str) -> (Option<String>, Option<String>, bool) {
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

/// 建项目之后写 marker 与 git exclude（C-L03）。`marker` 是回执里的 `marker` 对象；返回是否写成。
pub fn write_marker(marker: &Value) -> bool {
    let (Some(dir), Some(file)) = (marker["directory"].as_str(), marker["file"].as_str()) else {
        return false;
    };
    let dir = Path::new(dir);
    let path = dir.join(file);
    let Some(parent) = path.parent() else {
        return false;
    };
    let text = match serde_json::to_string_pretty(&marker["content"]) {
        Ok(t) => t + "\n",
        Err(_) => return false,
    };
    if std::fs::create_dir_all(parent).is_err() || std::fs::write(&path, text).is_err() {
        return false;
    }
    // git exclude 只是锦上添花：不在仓库里、或写不进去，都不影响 marker 已经写成。
    if let Some(pattern) = marker["gitExclude"].as_str()
        && let Ok(out) = git(dir, &["rev-parse", "--git-path", "info/exclude"])
        && let Some(exclude) = absolute(dir, &out)
    {
        let exclude = PathBuf::from(exclude);
        let existing = std::fs::read_to_string(&exclude).unwrap_or_default();
        if !existing.lines().any(|l| l.trim_end() == pattern) {
            let sep = if existing.is_empty() || existing.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            if let Some(p) = exclude.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            let _ = std::fs::write(&exclude, format!("{existing}{sep}{pattern}\n"));
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        /// 这个线程起过几个 git 进程。
        pub(super) static RUNS: Cell<usize> = const { Cell::new(0) };
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/http-tests")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // git 不认 `\\?\` 开头的路径。
        PathBuf::from(display_path(&std::fs::canonicalize(&dir).unwrap()))
    }

    fn sh(dir: &Path, args: &[&str]) -> String {
        let identity = [
            "-c",
            "user.name=atm",
            "-c",
            "user.email=atm@example.invalid",
        ];
        git(dir, &[&identity[..], args].concat()).unwrap()
    }

    /// 取一次上下文，连同它起了几个 git 进程。
    fn context(dir: &Path) -> (GitContext, usize) {
        let before = RUNS.with(Cell::get);
        let got = git_context(&display_path(dir));
        (got, RUNS.with(Cell::get) - before)
    }

    #[test]
    fn a_context_costs_two_git_processes_and_three_in_a_linked_worktree() {
        let root = scratch("git-context");
        let main = root.join("main");
        std::fs::create_dir_all(main.join("sub")).unwrap();
        sh(&main, &["init", "-q", "-b", "trunk"]);

        // 还没有提交：分支有名字，没有提交，也说不上游离。
        let (unborn, _) = context(&main);
        assert_eq!(unborn.branch.as_deref(), Some("trunk"));
        assert_eq!((unborn.head, unborn.detached), (None, None));

        std::fs::write(main.join("a.txt"), "1").unwrap();
        sh(&main, &["add", "."]);
        sh(&main, &["commit", "-q", "-m", "one"]);
        let head = sh(&main, &["rev-parse", "HEAD"]).trim().to_owned();
        let here = display_path(&main);

        // 从子目录看也是同一个仓库；干净。
        let (clean, runs) = context(&main.join("sub"));
        assert_eq!(runs, 2);
        assert_eq!(clean.head.as_deref(), Some(head.as_str()));
        assert_eq!(clean.branch.as_deref(), Some("trunk"));
        assert_eq!(clean.worktree_root.as_deref(), Some(here.as_str()));
        assert_eq!(clean.repo_root.as_deref(), Some(here.as_str()));
        assert_eq!(
            (clean.is_linked_worktree, clean.detached, clean.dirty),
            (Some(false), Some(false), Some(false))
        );

        // 没跟踪的文件、改过的文件都算有改动。
        std::fs::write(main.join("new.txt"), "x").unwrap();
        assert_eq!(context(&main).0.dirty, Some(true));
        std::fs::remove_file(main.join("new.txt")).unwrap();
        std::fs::write(main.join("a.txt"), "changed").unwrap();
        assert_eq!(context(&main).0.dirty, Some(true));
        std::fs::write(main.join("a.txt"), "1").unwrap();

        // 链接工作区：主仓库在别处；游离时没有分支名。
        let linked = root.join("linked");
        sh(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                linked.to_str().unwrap(),
            ],
        );
        let (link, runs) = context(&linked);
        assert_eq!(runs, 3);
        assert_eq!(link.repo_root.as_deref(), Some(here.as_str()));
        assert_eq!(
            link.worktree_root.as_deref(),
            Some(display_path(&linked).as_str())
        );
        assert_eq!(link.common_dir, clean.common_dir);
        assert_eq!(
            (link.is_linked_worktree, link.detached, link.branch),
            (Some(true), Some(true), None)
        );
        assert_eq!(link.head.as_deref(), Some(head.as_str()));

        // 盘的根不在任何仓库里：说得出来，不当成命令失败。
        let top = display_path(root.ancestors().last().unwrap());
        assert_eq!(git_context(&top).error.as_deref(), Some("NOT_GIT"));
        assert_eq!(
            git_context(&display_path(&root.join("missing")))
                .error
                .as_deref(),
            Some("WORKTREE_MISSING")
        );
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
