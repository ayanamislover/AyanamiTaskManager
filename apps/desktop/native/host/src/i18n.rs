//! 宿主自己给人看的文字（ADR-018 第 5 节）：中英成对，用到时按 `atm_locale::current()` 取。
//!
//! 迁移期只放已经迁走的部分（托盘）。其余文件还在 `locale/tests/literal-pending.txt` 里，T-1235 逐个迁来。

use atm_locale::{Lang, Text};

pub const TRAY_DAMAGED: Text = Text::new(
    "数据库读不出，需要从备份恢复，点击查看",
    "The database can't be read and needs restoring from a backup. Click to see",
);
pub const TRAY_NEEDS_SOURCE: Text = Text::new(
    "需要选择数据来源，点击打开",
    "Choose which data to keep. Click to open",
);
pub const TRAY_OPEN: Text = Text::new("打开绫波任务管理器", "Open AyanamiTaskManager");
pub const TRAY_QUICK_TASK: Text = Text::new("新建临时任务", "New quick task");
pub const TRAY_SETTINGS: Text = Text::new("设置", "Settings");
pub const TRAY_QUIT: Text = Text::new("完全退出", "Quit");
pub const MODE_ALL: Text = Text::new("全部通知", "All notifications");
pub const MODE_CRITICAL: Text = Text::new("仅严重事件", "Critical only");
pub const MODE_OFF: Text = Text::new("不通知", "Off");

/// 「受阻 3 / 等待用户 1」。
pub fn tray_counts(lang: Lang, blocked: u64, waiting: u64) -> String {
    match lang {
        Lang::ZhCn => format!("{} {blocked} / {} {waiting}", "受阻", "等待用户"),
        Lang::En => format!("Blocked {blocked} / Waiting on you {waiting}"),
    }
}

/// 「3.3.1 已就绪，点击重启更新」。
pub fn tray_update_ready(lang: Lang, version: &str) -> String {
    match lang {
        Lang::ZhCn => format!("{version} {}", "已就绪，点击重启更新"),
        Lang::En => format!("{version} is ready. Click to restart and update"),
    }
}

/// 「系统通知 · 全部通知」。
pub fn tray_notifications(lang: Lang, mode: &str) -> String {
    match lang {
        Lang::ZhCn => format!("{} · {mode}", "系统通知"),
        Lang::En => format!("Notifications · {mode}"),
    }
}

pub const TOOLTIP_DAMAGED: Text = Text::new(
    "AyanamiTaskManager：数据库需要从备份恢复",
    "AyanamiTaskManager: the database needs restoring from a backup",
);
pub const TOOLTIP_NEEDS_SOURCE: Text = Text::new(
    "AyanamiTaskManager：需要选择数据来源",
    "AyanamiTaskManager: choose which data to keep",
);

#[cfg(test)]
mod tests {
    use super::*;
    use atm_locale::{has_cjk, scoped};

    /// 每个带参数的文字在两种语言下渲染一遍（有分支的给多组参数）；`literal_guard` 检查每个 `pub fn` 都在这里出现。
    fn samples() -> Vec<String> {
        let mut out = Vec::new();
        for lang in [Lang::ZhCn, Lang::En] {
            out.push(tray_counts(lang, 0, 3));
            out.push(tray_update_ready(lang, "3.3.1"));
            out.push(tray_notifications(lang, MODE_CRITICAL.pick(lang)));
        }
        out
    }

    #[test]
    fn every_text_renders_in_both_languages() {
        let rendered = samples();
        let (zh, en) = rendered.split_at(rendered.len() / 2);
        for text in zh {
            assert!(!text.trim().is_empty());
            assert!(has_cjk(text.as_bytes()), "{text}");
        }
        for text in en {
            assert!(!text.trim().is_empty());
            assert!(!has_cjk(text.as_bytes()), "{text}");
        }
        // 常量由 Text::new 在编译期检查；这里只确认取值跟着当前语言走。
        assert_eq!(scoped(Lang::En, || TRAY_QUIT.get()), "Quit");
        assert_eq!(scoped(Lang::ZhCn, || TRAY_QUIT.get()), "完全退出");
    }
}
