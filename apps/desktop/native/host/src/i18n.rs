//! 宿主自己给人看的文字（ADR-018 第 5 节）：中英成对，用到时按 `atm_locale::current()` 取。
//!
//! 托盘（T-1233）、启动被拒时的对话框、系统通知、以及宿主桥直接回的错误句子（界面按错误码取自己的目录文字，
//! 这里的句子是兜底与日志）。准入阶段还没写偏好文件，`main` 先只读地解析一次语言。

use atm_locale::{Lang, Text, current};

// ---------- 启动与准入（对话框，或无界面入口的 stderr） ----------

pub fn cannot_start_current(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("无法启动当前版本：{error}"),
        Lang::En => format!("Couldn't start the current version: {error}"),
    }
}

pub const INSTALLING: Text = Text::new(
    "正在安装或更新 AyanamiTaskManager，请稍后再打开。",
    "AyanamiTaskManager is being installed or updated. Open it again in a moment.",
);

/// `entry` 是开始菜单里修复入口的名字（以实际存在的为准）。
pub fn install_state_incomplete(entry: &str) -> String {
    match current() {
        Lang::ZhCn => format!("安装状态不完整，请运行开始菜单里的「{entry}」。"),
        Lang::En => {
            format!("The install state is incomplete. Run \"{entry}\" from the Start menu.")
        }
    }
}

pub fn install_unfinished(entry: &str) -> String {
    match current() {
        Lang::ZhCn => format!("安装未完成，请运行开始菜单里的「{entry}」。"),
        Lang::En => format!("The install didn't finish. Run \"{entry}\" from the Start menu."),
    }
}

// ---------- 系统通知 ----------

pub const KEEPALIVE_RESET_TITLE: Text = Text::new(
    "AyanamiTaskManager 曾停止自动恢复",
    "AyanamiTaskManager had stopped restarting itself",
);

pub fn keepalive_reset_body(exits: usize) -> String {
    match current() {
        Lang::ZhCn => format!(
            "30 分钟内异常退出了 {exits} 次，所以没有再自动拉起。这次由你启动，自动恢复已重新打开；如果还反复退出，请按排障指南查看日志。"
        ),
        Lang::En => {
            let times = if exits == 1 {
                "once".to_owned()
            } else {
                format!("{exits} times")
            };
            format!(
                "It exited unexpectedly {times} within 30 minutes, so it wasn't restarted automatically. You started it this time, and automatic restart is back on. If it keeps exiting, check the logs as the troubleshooting guide describes."
            )
        }
    }
}

pub const UPDATE_TOAST_TITLE: Text = Text::new(
    "AyanamiTaskManager 有新版本",
    "A new version of AyanamiTaskManager is available",
);

pub fn update_toast_body(version: &str) -> String {
    match current() {
        Lang::ZhCn => format!("{version} 已就绪，在托盘或设置里点「立即更新」。"),
        Lang::En => format!(
            "{version} is ready. Update from the tray menu, or choose \"Update now\" in Settings."
        ),
    }
}

// ---------- 宿主桥的错误句子（界面按码渲染） ----------

pub const BRIDGE_SOURCE_CONFLICT: Text = Text::new(
    "数据源冲突，需要先选择数据源",
    "The data sources conflict. Choose a data source first",
);
pub const BRIDGE_SERVICE_UNAVAILABLE: Text =
    Text::new("服务暂时不可用", "The service isn't available right now");
pub const BRIDGE_DATABASE_DAMAGED: Text = Text::new(
    "数据库读不出，需要先从备份恢复",
    "The database can't be read. Restore it from a backup first",
);
pub const BRIDGE_UPDATES_NOT_STARTED: Text =
    Text::new("更新协调还没有启动", "Updates haven't started yet");
pub const BRIDGE_SERVICE_NOT_READY: Text = Text::new("服务尚未就绪", "The service isn't ready yet");
pub const BRIDGE_TOO_MANY_REQUESTS: Text = Text::new(
    "界面请求太多，稍后再试",
    "Too many requests from the window. Try again in a moment",
);
pub const BRIDGE_BAD_REQUEST: Text =
    Text::new("界面请求不合格", "The window sent an invalid request");
pub const BRIDGE_CHOICE_RUNNING: Text = Text::new(
    "正在按上一次的选择启动",
    "Starting with your previous choice",
);
pub const BRIDGE_NOT_IN_CONFLICT: Text = Text::new(
    "现在没有需要选择的数据来源",
    "There's no data source to choose right now",
);
pub const BRIDGE_RUNTIME_NOT_READY: Text = Text::new(
    "RUNTIME_NOT_READY: 服务入口还没开",
    "RUNTIME_NOT_READY: the service entry isn't open yet",
);

pub fn bridge_unknown_method(method: &str) -> String {
    match current() {
        Lang::ZhCn => format!("没有这个方法：{method}"),
        Lang::En => format!("No such method: {method}"),
    }
}

// ---------- 托盘 ----------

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
            out.extend(scoped(lang, || {
                vec![
                    cannot_start_current("os error 2"),
                    install_state_incomplete("ATM Repair"),
                    install_unfinished("ATM Repair"),
                    keepalive_reset_body(1),
                    keepalive_reset_body(3),
                    update_toast_body("3.3.1"),
                    bridge_unknown_method("nope"),
                ]
            }));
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
