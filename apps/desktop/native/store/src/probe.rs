//! 安装探测（方案 §6 PROBE、06 :345）：新版能不能打开这台机器上的数据。setup 在旧版还在服务时运行它，
//! 所以全程只读——不写 `N` 与 `L`，不起服务。库经 [`crate::detached`] 读：先按 SQLite 的锁协议冻结源库
//! （旧版这时可能正在写），再按 `immutable` 读，或在安装根下的暂存目录里读副本（只读连接对 WAL 库并不只读，会建、改
//! `-shm` 与 `-wal`，W8 关口 peer r1 P1-01；不冻结会读到没提交的内容，r2 P1-02）。旧版一直在写、冻结不了就拒绝
//! （`V3_BUSY`），让 setup 稍后重来。
//!
//! - `N` 里服务会打开的发布物：已应用的迁移都是这个构建认得的（[`crate::check_applied`]），不是更新的 3.x 写的；
//! - 只有没转换过的 2.x 数据（[`Startup::LegacyOnly`]）时拒绝（`LEGACY_DATA_ONLY`）：这个版本不带转换（ATM-D-806）。
//!   续做完没做完的隔离就会变成这样的，同样拒绝；
//! - 3.x 的发布物对不上清单、旁边还有 2.x 数据（[`Startup::Untrusted`]）时拒绝（`V3_DATA_UNTRUSTED`）：切换过去也服务不了。
//!
//! 结论里的 `startup` 是 [`crate::publication::decide`] 此刻的判定（同样只读），报告给 setup 看。

use std::path::Path;

use crate::detached;
use crate::publication::{Layout, Startup, decide_reading};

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
        Startup::ResumeSeal => "RESUME_SEAL",
        Startup::FreshInstall => "FRESH_INSTALL",
        Startup::LegacyOnly { .. } => "LEGACY_ONLY",
        Startup::Restart { .. } => "RESTART",
        Startup::FinishPublishing { .. } => "FINISH_PUBLISHING",
        Startup::Quarantine { .. } => "QUARANTINE",
        Startup::Untrusted { .. } => "UNTRUSTED",
        Startup::Damaged { .. } => "DAMAGED",
        Startup::Published(_) => "PUBLISHED",
    }
}

/// `n` 是新根 `N`，`legacy` 是旧根 `L`；`scratch` 是放副本的暂存目录（不在 `N`、`L` 里，读完即删）。
pub fn run(n: &Path, legacy: &Path, scratch: &Path) -> Result<Report, Failure> {
    let layout = Layout::new(n);
    // 读不了 `L` 就当它在：不能当成没有数据。
    let legacy_exists = crate::publication::legacy_present(legacy).unwrap_or(true);
    let startup = decide_reading(&layout, legacy_exists, scratch);
    // 判定读不出 `N` 时按损坏放行、不查迁移（升级后由恢复页处理）。可读不出若只是旧版一直在写，库并没有坏，
    // 不能就此跳过迁移检查：拒绝，让 setup 稍后重来。
    if let Startup::Damaged { reason, .. } = &startup
        && reason.starts_with(crate::publication::BUSY)
    {
        return Err(fail("V3_BUSY", "v3", reason.clone()));
    }
    match &startup {
        Startup::LegacyOnly { reason } => {
            return Err(fail("LEGACY_DATA_ONLY", "legacy", reason.clone()));
        }
        Startup::ResumeSeal if legacy_exists => {
            return Err(fail(
                "LEGACY_DATA_ONLY",
                "legacy",
                "setting aside the 3.x data was interrupted; only the 2.x data is left once it completes",
            ));
        }
        Startup::Untrusted { generation, reason } => {
            return Err(fail(
                "V3_DATA_UNTRUSTED",
                "v3",
                format!("generation {generation}: {reason}"),
            ));
        }
        _ => {}
    }
    let mut databases = Vec::new();

    // N：服务会打开的那份发布物。隔离、重做的发布物不会被打开，不查。
    if matches!(
        startup,
        Startup::Published(_) | Startup::FinishPublishing { .. }
    ) {
        let db = layout.database();
        let applied = detached::read(&db, scratch, crate::check_applied).map_err(|e| match e {
            detached::Error::Open(e) => {
                fail("V3_UNREADABLE", "v3", format!("{}: {e}", db.display()))
            }
            detached::Error::Busy(e) => fail("V3_BUSY", "v3", e),
            detached::Error::Read(e) => {
                let code = match e {
                    crate::StoreError::MigrationMismatch(_) => "V3_SCHEMA_UNKNOWN",
                    _ => "V3_UNREADABLE",
                };
                fail(code, "v3", format!("{}: {e}", db.display()))
            }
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
