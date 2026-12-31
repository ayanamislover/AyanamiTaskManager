//! 安装探测（方案 §6 PROBE、06 :345）：新版能不能打开这台机器上的数据。setup 在旧版还在服务时运行它，
//! 所以不改数据、不起服务。库经 [`crate::readonly`] 读，旧版正在写也读得到已提交的内容；有程序独占着它就拒绝
//! （`V3_BUSY`），让 setup 稍后重来。
//!
//! 查的是 `N` 里服务会打开的发布物：已应用的迁移都是这个构建认得的（[`crate::check_applied`]），不是更新的版本写的。
//! 结论里的 `startup` 是 [`crate::publication::decide`] 此刻的判定，报告给 setup 看。

use std::path::Path;

use crate::publication::{Layout, Startup, decide};
use crate::readonly;

/// 一个检查过的库：在哪一处（现在只有 `v3`）、已应用的最高迁移号。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub scope: &'static str,
    pub version: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub startup: &'static str,
    pub databases: Vec<Checked>,
}

/// 新版处理不了的数据：`code` 是给 setup 的错误码，`scope` 是哪一处，`detail` 给人看。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: &'static str,
    pub scope: &'static str,
    pub detail: String,
}

fn fail(code: &'static str, scope: &'static str, detail: impl Into<String>) -> Failure {
    Failure {
        code,
        scope,
        detail: detail.into(),
    }
}

fn startup_name(s: &Startup) -> &'static str {
    match s {
        Startup::FreshInstall => "FRESH_INSTALL",
        Startup::Restart { .. } => "RESTART",
        Startup::FinishPublishing { .. } => "FINISH_PUBLISHING",
        Startup::Damaged { .. } => "DAMAGED",
        Startup::Published(_) => "PUBLISHED",
    }
}

/// `n` 是数据根 `N`。
pub fn run(n: &Path) -> Result<Report, Failure> {
    let layout = Layout::new(n);
    let startup = decide(&layout);
    // 判定读不出 `N` 时按损坏放行、不查迁移（升级后由恢复页处理）。可读不出若只是有程序独占着，库并没有坏，
    // 不能就此跳过迁移检查：拒绝，让 setup 稍后重来。
    if let Startup::Damaged { reason, .. } = &startup
        && reason.starts_with(crate::publication::BUSY)
    {
        return Err(fail("V3_BUSY", "v3", reason.clone()));
    }
    let mut databases = Vec::new();

    // N：服务会打开的那份发布物。
    if matches!(
        startup,
        Startup::Published(_) | Startup::FinishPublishing { .. }
    ) {
        let db = layout.database();
        let applied = readonly::read(&db, crate::check_applied)
            .map_err(crate::StoreError::Sqlite)
            .and_then(|applied| applied)
            .map_err(|e| {
                let code = match &e {
                    crate::StoreError::MigrationMismatch(_) => "V3_SCHEMA_UNKNOWN",
                    crate::StoreError::Sqlite(e) if readonly::is_busy(e) => "V3_BUSY",
                    _ => "V3_UNREADABLE",
                };
                fail(code, "v3", format!("{}: {e}", db.display()))
            })?;
        databases.push(Checked {
            scope: "v3",
            version: applied.last().map(|a| a.0),
        });
    }

    Ok(Report {
        startup: startup_name(&startup),
        databases,
    })
}
