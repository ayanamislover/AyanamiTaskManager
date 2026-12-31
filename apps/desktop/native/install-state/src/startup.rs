//! 数据根 `N` 的位置，以及 setup、启动器、宿主共用的时间写法。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// [`crate::app_data`] 下数据根的目录名（07 §1）。
pub const V3_DIR_NAME: &str = "AyanamiTaskManager3";

/// 数据根 `N`：`ATM3_DATA_DIR` 覆盖（演练、测试），否则 `%LOCALAPPDATA%\AyanamiTaskManager3`
/// （macOS：`~/Library/Application Support/AyanamiTaskManager3`）。
pub fn v3_root() -> Result<PathBuf, String> {
    if let Some(value) = std::env::var_os("ATM3_DATA_DIR").filter(|value| !value.is_empty()) {
        return std::path::absolute(PathBuf::from(value)).map_err(|error| error.to_string());
    }
    Ok(crate::app_data()?.join(V3_DIR_NAME))
}

/// 建出 `N`。它里面有明文令牌（daemon.json）与密钥：Windows 上由用户目录的权限挡住别的用户，macOS 上建成 0700。
/// 已经在的不改。
pub fn create_root(n: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(n)
    }
    #[cfg(not(unix))]
    fs::create_dir_all(n)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Unix 毫秒 → `2026-10-07T01:02:03.004Z`（与 `toISOString` 同形）。
pub fn iso_utc(ms: u64) -> String {
    let (secs, millis) = (ms / 1000, ms % 1000);
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    // Howard Hinnant 的 civil_from_days。
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 数据根只有本人能进；已经在的目录照旧。
    #[test]
    #[cfg(unix)]
    fn the_data_root_is_created_for_the_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/install-state-tests/data-root");
        let _ = fs::remove_dir_all(&base);
        let n = base.join("N");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        create_root(&n).unwrap();
        assert_eq!(mode(&n), 0o700);
        fs::set_permissions(&n, fs::Permissions::from_mode(0o755)).unwrap();
        create_root(&n).unwrap();
        assert_eq!(mode(&n), 0o755);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn the_default_roots_are_siblings_in_application_support() {
        let base = crate::app_data().unwrap();
        assert!(base.is_absolute());
        assert!(
            base.ends_with("Library/Application Support"),
            "{}",
            base.display()
        );
    }

    #[test]
    fn iso_times_match_to_iso_string() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_utc(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(iso_utc(1_790_000_000_004), "2026-09-21T14:13:20.004Z");
    }
}
