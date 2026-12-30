//! 同 `location.rs`，macOS 的：没有盘符与 UNC。「在数据根下」先按打开时的写法比；写法不同（经别的链接，或在不分大小写的
//! APFS 上换了大小写）时，看路径上有没有哪一级就是钉住的那个目录（设备号 + inode）。

use std::path::{Path, PathBuf};

use crate::pin::Dir;

/// 绝对路径，照字面：不解开链接，`..` 原样留着（经过链接时它不能按字面消去）。
#[derive(Clone, Debug)]
pub(crate) struct Location(Option<PathBuf>);

impl Location {
    pub(crate) fn of(p: &Path) -> Location {
        Location(std::path::absolute(p).ok())
    }

    pub(crate) fn supported(&self) -> bool {
        self.0.is_some()
    }
}

/// [`crate::Store::rebase`]：`literal` 在数据根之下时，换算到它的真实位置之下；不在就原样返回。
pub(crate) fn rebase(
    literal: &Path,
    literal_root: &Location,
    root: &Dir,
) -> std::io::Result<PathBuf> {
    let full = Location::of(literal)
        .0
        .ok_or_else(|| unsupported_spelling(literal))?;
    let spelled = literal_root.0.as_deref();
    let below = spelled
        .into_iter()
        .chain(full.ancestors().filter(|at| root.is(at)))
        .find_map(|at| full.strip_prefix(at).ok());
    Ok(match below {
        Some(rest) if rest.as_os_str().is_empty() => root.path().to_path_buf(),
        Some(rest) => root.path().join(rest),
        None => literal.to_path_buf(),
    })
}

pub(crate) fn unsupported_spelling(p: &Path) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        format!("{:?} is not a usable path", p.display().to_string()),
    )
}

/// 只有 Windows 的 UNC 写法能绕回本机。
pub(crate) fn refuse_loopback(_spelled: &Path, _volume: u32) -> std::io::Result<()> {
    Ok(())
}
