//! Tray icon and menu. Same items and wording as the Electron tray (window-host.ts);
//! the counts and modes come from the core's tray snapshot. The words follow
//! `atm_locale::current()` (ADR-018): the menu and tooltip are rebuilt when the user switches.

use crate::i18n;
use atm_locale::{Lang, Text};
use serde::Deserialize;
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub blocked: u64,
    pub waiting: u64,
    pub pending_update: Option<String>,
    pub notification_mode: String,
    /// 数据源冲突，等用户选（07 §7）。宿主自己设，不来自核心的快照。
    #[serde(skip)]
    pub needs_source: bool,
    /// 已发布的库读不出，等用户恢复（W8f-3）。宿主自己设。
    #[serde(skip)]
    pub damaged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    QuickTask,
    Settings,
    NotificationMode(&'static str),
    InstallUpdate,
    Quit,
}

pub const OPEN: &str = "atm.open";
pub const SOURCE: &str = "atm.source";
pub const QUICK: &str = "atm.quick";
pub const SETTINGS: &str = "atm.settings";
pub const UPDATE: &str = "atm.update";
pub const QUIT: &str = "atm.quit";
const MODES: [(&str, &str, Text); 3] = [
    ("ALL", "atm.mode.all", i18n::MODE_ALL),
    ("CRITICAL", "atm.mode.critical", i18n::MODE_CRITICAL),
    ("OFF", "atm.mode.off", i18n::MODE_OFF),
];

pub fn action(id: &MenuId) -> Option<Action> {
    Some(match id.as_ref() {
        OPEN | SOURCE => Action::Open,
        QUICK => Action::QuickTask,
        SETTINGS => Action::Settings,
        UPDATE => Action::InstallUpdate,
        QUIT => Action::Quit,
        other => {
            let (mode, _, _) = MODES.iter().find(|(_, menu_id, _)| *menu_id == other)?;
            Action::NotificationMode(mode)
        }
    })
}

fn mode_label(lang: Lang, mode: &str) -> &'static str {
    MODES
        .iter()
        .find(|(value, _, _)| *value == mode)
        .map(|(_, _, label)| *label)
        .unwrap_or(i18n::MODE_ALL)
        .pick(lang)
}

/// One menu entry, in order: `(id, text, enabled, checked)`. `checked` is `Some` for the
/// notification modes; the submenu holds the entries after its own line up to the next
/// separator. Split from [`menu`] so the words are testable without a message loop.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Item(Option<&'static str>, String, bool),
    Separator,
    Modes(String, Vec<(&'static str, String, bool)>),
}

fn lines(snapshot: &Snapshot, lang: Lang) -> Vec<Line> {
    let mut lines = Vec::new();
    if snapshot.damaged {
        lines.push(Line::Item(
            Some(SOURCE),
            i18n::TRAY_DAMAGED.pick(lang).into(),
            true,
        ));
        lines.push(Line::Separator);
    } else if snapshot.needs_source {
        lines.push(Line::Item(
            Some(SOURCE),
            i18n::TRAY_NEEDS_SOURCE.pick(lang).into(),
            true,
        ));
        lines.push(Line::Separator);
    }
    lines.push(Line::Item(
        Some(OPEN),
        i18n::TRAY_OPEN.pick(lang).into(),
        true,
    ));
    lines.push(Line::Item(
        Some(QUICK),
        i18n::TRAY_QUICK_TASK.pick(lang).into(),
        true,
    ));
    lines.push(Line::Item(
        None,
        i18n::tray_counts(lang, snapshot.blocked, snapshot.waiting),
        false,
    ));
    if let Some(version) = &snapshot.pending_update {
        lines.push(Line::Item(
            Some(UPDATE),
            i18n::tray_update_ready(lang, version),
            true,
        ));
    }
    lines.push(Line::Separator);
    lines.push(Line::Modes(
        i18n::tray_notifications(lang, mode_label(lang, &snapshot.notification_mode)),
        MODES
            .iter()
            .map(|(value, id, label)| {
                (
                    *id,
                    label.pick(lang).to_string(),
                    *value == snapshot.notification_mode,
                )
            })
            .collect(),
    ));
    lines.push(Line::Item(
        Some(SETTINGS),
        i18n::TRAY_SETTINGS.pick(lang).into(),
        true,
    ));
    lines.push(Line::Separator);
    lines.push(Line::Item(
        Some(QUIT),
        i18n::TRAY_QUIT.pick(lang).into(),
        true,
    ));
    lines
}

pub fn menu(snapshot: &Snapshot) -> Menu {
    let menu = Menu::new();
    for line in lines(snapshot, atm_locale::current()) {
        match line {
            Line::Item(Some(id), text, enabled) => {
                let _ = menu.append(&MenuItem::with_id(id, text, enabled, None));
            }
            Line::Item(None, text, enabled) => {
                let _ = menu.append(&MenuItem::new(text, enabled, None));
            }
            Line::Separator => {
                let _ = menu.append(&PredefinedMenuItem::separator());
            }
            Line::Modes(title, modes) => {
                let submenu = Submenu::new(title, true);
                for (id, label, checked) in modes {
                    let _ = submenu.append(&CheckMenuItem::with_id(id, label, true, checked, None));
                }
                let _ = menu.append(&submenu);
            }
        }
    }
    menu
}

/// Icon resource 1 is logo.ico, embedded by build.rs.
pub fn icon() -> Option<Icon> {
    Icon::from_resource(1, Some((20, 20))).ok()
}

/// 托盘提示：数据源冲突时直接说要做什么（07 §7）。
pub fn tooltip(snapshot: &Snapshot) -> String {
    let lang = atm_locale::current();
    if snapshot.damaged {
        i18n::TOOLTIP_DAMAGED.pick(lang).into()
    } else if snapshot.needs_source {
        i18n::TOOLTIP_NEEDS_SOURCE.pick(lang).into()
    } else {
        "AyanamiTaskManager".into()
    }
}

pub fn build(snapshot: &Snapshot) -> Result<TrayIcon, String> {
    let mut builder = TrayIconBuilder::new()
        .with_tooltip(tooltip(snapshot))
        .with_menu(Box::new(menu(snapshot)))
        .with_menu_on_left_click(false);
    if let Some(icon) = icon() {
        builder = builder.with_icon(icon);
    }
    builder.build().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_map_to_actions() {
        assert_eq!(action(&MenuId::new(OPEN)), Some(Action::Open));
        assert_eq!(action(&MenuId::new(UPDATE)), Some(Action::InstallUpdate));
        assert_eq!(action(&MenuId::new(SOURCE)), Some(Action::Open));
        assert_eq!(
            action(&MenuId::new("atm.mode.critical")),
            Some(Action::NotificationMode("CRITICAL"))
        );
        assert_eq!(action(&MenuId::new("atm.mode.bogus")), None);
        assert_eq!(mode_label(Lang::ZhCn, "OFF"), "不通知");
        assert_eq!(mode_label(Lang::En, "OFF"), "Off");
        assert_eq!(mode_label(Lang::En, "BOGUS"), "All notifications");
    }

    /// 库读不出时托盘先说要做什么（W8f-3），盖过数据源冲突的提示。
    #[test]
    fn a_damaged_database_is_named_first() {
        let damaged = Snapshot {
            damaged: true,
            needs_source: true,
            ..Snapshot::default()
        };
        assert_eq!(
            tooltip(&damaged),
            "AyanamiTaskManager：数据库需要从备份恢复"
        );
        assert_eq!(tooltip(&Snapshot::default()), "AyanamiTaskManager");
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .flat_map(|line| match line {
                Line::Item(_, text, _) => vec![text.clone()],
                Line::Separator => vec!["-".into()],
                Line::Modes(title, modes) => std::iter::once(title.clone())
                    .chain(modes.iter().map(|(_, label, checked)| {
                        format!("{}{label}", if *checked { "*" } else { "" })
                    }))
                    .collect(),
            })
            .collect()
    }

    /// ADR-018：同一份快照在两种语言下是同样的条目、同样的 id，只是文字不同（切换语言后重建菜单）。
    #[test]
    fn the_menu_reads_the_same_in_both_languages() {
        let snapshot = Snapshot {
            blocked: 2,
            waiting: 1,
            pending_update: Some("3.3.1".into()),
            notification_mode: "CRITICAL".into(),
            needs_source: true,
            damaged: false,
        };
        assert_eq!(
            texts(&lines(&snapshot, Lang::ZhCn)),
            [
                "需要选择数据来源，点击打开",
                "-",
                "打开绫波任务管理器",
                "新建临时任务",
                "受阻 2 / 等待用户 1",
                "3.3.1 已就绪，点击重启更新",
                "-",
                "系统通知 · 仅严重事件",
                "全部通知",
                "*仅严重事件",
                "不通知",
                "设置",
                "-",
                "完全退出",
            ]
        );
        assert_eq!(
            texts(&lines(&snapshot, Lang::En)),
            [
                "Choose which data to keep. Click to open",
                "-",
                "Open AyanamiTaskManager",
                "New quick task",
                "Blocked 2 / Waiting on you 1",
                "3.3.1 is ready. Click to restart and update",
                "-",
                "Notifications · Critical only",
                "All notifications",
                "*Critical only",
                "Off",
                "Settings",
                "-",
                "Quit",
            ]
        );
        let ids = |lang| -> Vec<Option<&'static str>> {
            lines(&snapshot, lang)
                .into_iter()
                .filter_map(|line| match line {
                    Line::Item(id, _, _) => Some(id),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(ids(Lang::ZhCn), ids(Lang::En));
        let english = atm_locale::scoped(Lang::En, || {
            tooltip(&Snapshot {
                damaged: true,
                ..Snapshot::default()
            })
        });
        assert_eq!(
            english,
            "AyanamiTaskManager: the database needs restoring from a backup"
        );
    }
}
