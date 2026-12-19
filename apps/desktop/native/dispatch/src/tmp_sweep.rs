//! 评审方留在 `%TEMP%` 根下的空 `.tmpXXXXXX` 目录的清理（ATM-T-1286；原型是 codex-peer 的 `cleanupTemp`）。
//!
//! codex exec 每跑一次都会在 `%TEMP%` 根下留几个空的 `.tmp` + 6 位字母数字目录。只删同时满足下面几条的：
//! 名字是这个形状、运行前的快照里没有、出生时间在本次运行的时间窗里（前后各放宽 2 秒）、是空目录、已经存在满
//! `grace`（同一时间别的 codex 可能刚建了它正要用）。删除用非递归的 `remove_dir`：目录里一旦有东西就失败，
//! 不会误删内容。还没满 `grace` 的留给稍后的第二遍（[`sweep_later`]）。

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// 别的 codex 可能还在用的新目录，至少等这么久再删。
pub const GRACE: Duration = Duration::from_secs(120);
const WINDOW_SLACK: Duration = Duration::from_secs(2);

/// `^\.tmp[A-Za-z0-9]{6}$`。
pub fn is_codex_tmp(name: &str) -> bool {
    name.strip_prefix(".tmp")
        .is_some_and(|rest| rest.len() == 6 && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// 运行前 `root` 下已有的 `.tmpXXXXXX` 名字。读不了目录时是空集（之后的清理也读不了，什么都不删）。
pub fn snapshot(root: &Path) -> HashSet<OsString> {
    std::fs::read_dir(root)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.file_name())
                .filter(|n| n.to_str().is_some_and(is_codex_tmp))
                .collect()
        })
        .unwrap_or_default()
}

/// 一遍清理的结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sweep {
    pub removed: usize,
    /// 符合条件、但还没满 `grace` 的。
    pub deferred: usize,
}

/// 本次运行的清理范围。
#[derive(Clone, Debug)]
pub struct Window {
    pub root: PathBuf,
    pub before: HashSet<OsString>,
    pub start: SystemTime,
    pub end: SystemTime,
}

impl Window {
    fn contains(&self, born: SystemTime) -> bool {
        let from = self.start.checked_sub(WINDOW_SLACK).unwrap_or(self.start);
        born >= from && born <= self.end + WINDOW_SLACK
    }
}

/// 清一遍：`now` 之前满 `grace` 的删掉，其余计入 `deferred`。
pub fn sweep(w: &Window, grace: Duration, now: SystemTime) -> Sweep {
    let mut out = Sweep::default();
    let Ok(entries) = std::fs::read_dir(&w.root) else {
        return out;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        if !name.to_str().is_some_and(is_codex_tmp) || w.before.contains(&name) {
            continue;
        }
        let path = entry.path();
        // 不跟随链接：链接本身不是目录。
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let Ok(born) = meta.created() else {
            continue;
        };
        if !w.contains(born) {
            continue;
        }
        let empty = std::fs::read_dir(&path).is_ok_and(|mut d| d.next().is_none());
        if !empty {
            continue;
        }
        if now.duration_since(born).unwrap_or_default() < grace {
            out.deferred += 1;
            continue;
        }
        if std::fs::remove_dir(&path).is_ok() {
            out.removed += 1;
        }
    }
    out
}

/// 第一遍留下的，等满 `grace` 再清一遍（后台线程；宿主先退出就留给系统的存储感知）。
pub fn sweep_later(w: Window, grace: Duration) {
    let _ = std::thread::Builder::new()
        .name("atm-review-tmp-sweep".into())
        .spawn(move || {
            std::thread::sleep(grace + Duration::from_secs(1));
            sweep(&w, grace, SystemTime::now());
        });
}

/// 子进程环境里的临时目录（`TEMP`，其次 `TMP`，名字不分大小写）；都没有时用本进程的。
pub fn temp_root(env: &[(OsString, OsString)]) -> PathBuf {
    for wanted in ["TEMP", "TMP"] {
        if let Some((_, v)) = env
            .iter()
            .find(|(k, v)| k.to_string_lossy().eq_ignore_ascii_case(wanted) && !v.is_empty())
        {
            return PathBuf::from(v);
        }
    }
    std::env::temp_dir()
}
