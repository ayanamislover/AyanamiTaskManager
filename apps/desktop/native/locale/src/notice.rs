//! 首次升级提示的两步判定与用户操作（ADR-018 第 2 节「升级的老用户」）。
//!
//! - 第一步 [`first_run`]：宿主在启动 runtime 之前调用。没有偏好文件时，立即原子写下
//!   `{"language": "system", "languageNotice": "undecided", "hadData": <bool>}`；`hadData` 由调用方给
//!   （`atm_store::publication::had_data` 的三态口径），本 crate 不依赖存储层。
//! - 第二步 [`settle_notice`]：第一次进入 `Serving` 时，把 `undecided` 定成 `pending` 或 `none` 并写回。
//! - 用户操作 [`acknowledge_notice`]：点关闭或切换语言之后记成 `done`。挂载、显示都不写。
//!
//! 偏好文件读不懂时三者都不写：不覆盖，也不提示（等用户下次在设置里选择语言时再重写）。

use crate::prefs::{LanguageNotice, Prefs, PrefsRead, read_prefs, write_prefs};
use crate::{Lang, Preference, Resolved, Source};
use std::io;
use std::path::Path;

/// [`first_run`] 做了什么（给日志）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstRun {
    /// 这次写下了偏好文件，`hadData` 是这个值。
    Written { had_data: bool },
    /// 已经有偏好文件：什么都不改（`hadData` 在第一次写下之后固定）。
    Existing,
    /// 偏好文件读不懂：不覆盖。
    Unreadable,
}

/// 第一步：首次运行、启动 runtime 之前。`had_data` 只在没有偏好文件时才调用。
pub fn first_run(n: &Path, had_data: impl FnOnce() -> bool) -> io::Result<FirstRun> {
    match read_prefs(n) {
        PrefsRead::Present(_) => Ok(FirstRun::Existing),
        PrefsRead::Corrupt(_) => Ok(FirstRun::Unreadable),
        PrefsRead::Missing => {
            let had_data = had_data();
            let mut prefs = Prefs::default();
            prefs.set_preference(Preference::System);
            prefs.set_notice(LanguageNotice::Undecided);
            prefs.set_had_data(had_data);
            write_prefs(n, &prefs)?;
            Ok(FirstRun::Written { had_data })
        }
    }
}

/// `pending` 的条件：生效语言来自系统且是英文，并且有过数据或数据是从 2.x 转换来的。
/// `hadData` 缺失（文件被手工改过）按有过数据处理。
pub fn eligible(resolved: Resolved, had_data: Option<bool>, converted: bool) -> bool {
    resolved.source == Source::System
        && resolved.lang == Lang::En
        && (had_data.unwrap_or(true) || converted)
}

/// 第二步：第一次进入 `Serving` 时。`converted` 是当前清单的 `source_root` 不为空（只有 2.x 转换会写它）。
/// 返回定下来的（或早已定下的）记录；偏好文件不在或读不懂时返回 `None`，什么都不写。
pub fn settle_notice(
    n: &Path,
    resolved: Resolved,
    converted: bool,
) -> io::Result<Option<LanguageNotice>> {
    let PrefsRead::Present(mut prefs) = read_prefs(n) else {
        return Ok(None);
    };
    match prefs.notice() {
        Some(LanguageNotice::Undecided) => {}
        // 已经定过，或文件里没有这一项（用户在文件读不懂时选过语言，重写的文件不带它）：不改。
        other => return Ok(other),
    }
    let notice = if eligible(resolved, prefs.had_data(), converted) {
        LanguageNotice::Pending
    } else {
        LanguageNotice::None
    };
    prefs.set_notice(notice);
    write_prefs(n, &prefs)?;
    Ok(Some(notice))
}

/// 用户点了关闭或「切换为简体中文」：记成 `done`。偏好文件不在或读不懂时不写（那时本来就不会提示）。
pub fn acknowledge_notice(n: &Path) -> io::Result<Option<LanguageNotice>> {
    let PrefsRead::Present(mut prefs) = read_prefs(n) else {
        return Ok(None);
    };
    if prefs.notice() != Some(LanguageNotice::Done) {
        prefs.set_notice(LanguageNotice::Done);
        write_prefs(n, &prefs)?;
    }
    Ok(Some(LanguageNotice::Done))
}

/// 偏好文件里现在的记录（读不懂、不在时为 `None`）。
pub fn current_notice(n: &Path) -> Option<LanguageNotice> {
    match read_prefs(n) {
        PrefsRead::Present(prefs) => prefs.notice(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::PREFERENCES_FILE;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"))
            .join("locale-unit")
            .join("notice")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const SYSTEM_EN: Resolved = Resolved {
        preference: Preference::System,
        lang: Lang::En,
        source: Source::System,
    };

    #[test]
    fn the_first_run_writes_once_and_had_data_is_fixed_afterwards() {
        let n = scratch("first-run");
        assert_eq!(
            first_run(&n, || true).unwrap(),
            FirstRun::Written { had_data: true }
        );
        let text = std::fs::read_to_string(n.join(PREFERENCES_FILE)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value,
            serde_json::json!({ "language": "system", "languageNotice": "undecided", "hadData": true })
        );
        // 之后无论数据怎样变化，第一步都不再改它；had_data 也不再被调用。
        assert_eq!(
            first_run(&n, || panic!("not asked again")).unwrap(),
            FirstRun::Existing
        );
    }

    #[test]
    fn an_unreadable_file_is_neither_overwritten_nor_prompted() {
        let n = scratch("corrupt");
        std::fs::write(n.join(PREFERENCES_FILE), "{ not json").unwrap();
        assert_eq!(first_run(&n, || true).unwrap(), FirstRun::Unreadable);
        assert_eq!(settle_notice(&n, SYSTEM_EN, true).unwrap(), None);
        assert_eq!(acknowledge_notice(&n).unwrap(), None);
        assert_eq!(
            std::fs::read_to_string(n.join(PREFERENCES_FILE)).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn eligibility_needs_an_english_system_language_and_earlier_data() {
        let zh = Resolved {
            lang: Lang::ZhCn,
            ..SYSTEM_EN
        };
        let pinned = Resolved {
            source: Source::Env,
            ..SYSTEM_EN
        };
        let chosen = Resolved {
            preference: Preference::Fixed(Lang::En),
            source: Source::Preference,
            ..SYSTEM_EN
        };
        assert!(eligible(SYSTEM_EN, Some(true), false));
        assert!(eligible(SYSTEM_EN, Some(false), true), "converted from 2.x");
        assert!(eligible(SYSTEM_EN, None, false), "unknown counts as data");
        assert!(!eligible(SYSTEM_EN, Some(false), false), "a fresh install");
        assert!(!eligible(zh, Some(true), true), "a Chinese system");
        assert!(!eligible(pinned, Some(true), true), "ATM_LANG pinned");
        assert!(!eligible(chosen, Some(true), true), "an explicit choice");
    }

    #[test]
    fn the_notice_is_decided_once_and_only_the_user_finishes_it() {
        let n = scratch("settle");
        first_run(&n, || true).unwrap();
        assert_eq!(
            current_notice(&n),
            Some(LanguageNotice::Undecided),
            "nothing decided before serving"
        );
        assert_eq!(
            settle_notice(&n, SYSTEM_EN, false).unwrap(),
            Some(LanguageNotice::Pending)
        );
        // 再次进入 Serving（重启）不改：处理之前一直是 pending。
        let zh = Resolved {
            lang: Lang::ZhCn,
            ..SYSTEM_EN
        };
        assert_eq!(
            settle_notice(&n, zh, false).unwrap(),
            Some(LanguageNotice::Pending)
        );
        assert_eq!(acknowledge_notice(&n).unwrap(), Some(LanguageNotice::Done));
        assert_eq!(
            settle_notice(&n, SYSTEM_EN, true).unwrap(),
            Some(LanguageNotice::Done)
        );
        // 偏好与 hadData 原样保留。
        let PrefsRead::Present(prefs) = read_prefs(&n) else {
            panic!()
        };
        assert_eq!(
            (prefs.preference(), prefs.had_data()),
            (Preference::System, Some(true))
        );
    }

    #[test]
    fn a_fresh_english_install_is_settled_as_none() {
        let n = scratch("fresh");
        first_run(&n, || false).unwrap();
        assert_eq!(
            settle_notice(&n, SYSTEM_EN, false).unwrap(),
            Some(LanguageNotice::None)
        );
        assert_eq!(current_notice(&n), Some(LanguageNotice::None));
    }
}
