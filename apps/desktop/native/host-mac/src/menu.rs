//! 菜单：窗口在前台时屏幕顶上的那一条，和菜单栏图标点开的那一个。
//!
//! 「编辑」不能省：WKWebView 里的 Cmd+C / V / X / A / Z 是靠这些菜单项送到页面的。

use atm_locale::Text;
use tray_icon::menu::accelerator::{Accelerator, CMD_OR_CTRL, Code};
use tray_icon::menu::{
    AboutMetadata, IsMenuItem, Menu, MenuId, MenuItem, MenuItemKind, PredefinedMenuItem as System,
    Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::i18n;

const OPEN: &str = "atm.open";
const QUIT: &str = "atm.quit";
/// logo.png 缩小、切成圆角。
const ICON: &[u8] = include_bytes!("../assets/menu-bar.png");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Quit,
}

pub fn action(id: &MenuId) -> Option<Action> {
    match id.as_ref() {
        OPEN => Some(Action::Open),
        QUIT => Some(Action::Quit),
        _ => None,
    }
}

type Made<T> = Result<T, Box<dyn std::error::Error>>;

fn group(title: &Text, items: &[&dyn IsMenuItem]) -> Made<Submenu> {
    Ok(Submenu::with_items(title.get(), true, items)?)
}

/// 整条菜单，和其中的「窗口」（系统会把打开的窗口列在它下面）。
pub fn main(version: &str) -> Made<(Menu, Submenu)> {
    let text = |text: &'static Text| Some(text.get());
    let about = AboutMetadata {
        name: Some("AyanamiTaskManager".into()),
        version: Some(version.into()),
        ..AboutMetadata::default()
    };
    let quit = MenuItem::with_id(
        QUIT,
        i18n::MENU_QUIT.get(),
        true,
        Some(Accelerator::new(Some(CMD_OR_CTRL), Code::KeyQ)),
    );
    // 第一个菜单的标题由系统换成程序名。
    let app = Submenu::with_items(
        "AyanamiTaskManager",
        true,
        &[
            &System::about(text(&i18n::MENU_ABOUT), Some(about)),
            &System::separator(),
            &System::hide(text(&i18n::MENU_HIDE)),
            &System::hide_others(text(&i18n::MENU_HIDE_OTHERS)),
            &System::show_all(text(&i18n::MENU_SHOW_ALL)),
            &System::separator(),
            &quit,
        ],
    )?;
    let edit = group(
        &i18n::MENU_EDIT,
        &[
            &System::undo(text(&i18n::MENU_UNDO)),
            &System::redo(text(&i18n::MENU_REDO)),
            &System::separator(),
            &System::cut(text(&i18n::MENU_CUT)),
            &System::copy(text(&i18n::MENU_COPY)),
            &System::paste(text(&i18n::MENU_PASTE)),
            &System::select_all(text(&i18n::MENU_SELECT_ALL)),
        ],
    )?;
    let window = group(
        &i18n::MENU_WINDOW,
        &[
            &System::close_window(text(&i18n::MENU_CLOSE)),
            &System::minimize(text(&i18n::MENU_MINIMIZE)),
            &System::maximize(text(&i18n::MENU_ZOOM)),
        ],
    )?;
    let menu = Menu::with_items(&[&app, &edit, &window])?;
    Ok((menu, window))
}

/// 换语言：把 `wanted` 的文字照搬到正在用的那一条上。整条换掉的话，屏幕顶上的标题要等程序切出去再切回来才重画。
pub fn retitle(shown: &[MenuItemKind], wanted: &[MenuItemKind]) {
    for pair in shown.iter().zip(wanted) {
        match pair {
            (MenuItemKind::Submenu(shown), MenuItemKind::Submenu(wanted)) => {
                shown.set_text(wanted.text());
                retitle(&shown.items(), &wanted.items());
            }
            (MenuItemKind::MenuItem(shown), MenuItemKind::MenuItem(wanted)) => {
                shown.set_text(wanted.text());
            }
            (MenuItemKind::Predefined(shown), MenuItemKind::Predefined(wanted)) => {
                shown.set_text(wanted.text());
            }
            _ => {}
        }
    }
}

/// 菜单栏图标点开的菜单。
pub fn tray_menu() -> Made<Menu> {
    Ok(Menu::with_items(&[
        &MenuItem::with_id(OPEN, i18n::TRAY_OPEN.get(), true, None),
        &System::separator(),
        &MenuItem::with_id(QUIT, i18n::TRAY_QUIT.get(), true, None),
    ])?)
}

pub fn tray() -> Made<TrayIcon> {
    Ok(TrayIconBuilder::new()
        .with_tooltip("AyanamiTaskManager")
        .with_icon(icon()?)
        .with_menu(Box::new(tray_menu()?))
        .build()?)
}

/// 图标旁的数字：有几个任务在等用户。0 个就只有图标。
pub fn set_waiting(tray: &TrayIcon, waiting: u64) {
    let title = match waiting {
        0 => String::new(),
        some => some.to_string(),
    };
    tray.set_title(Some(title));
}

fn icon() -> Made<Icon> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(ICON)).read_info()?;
    let mut rgba = vec![0; reader.output_buffer_size().ok_or("the icon is too large")?];
    let info = reader.next_frame(&mut rgba)?;
    rgba.truncate(info.buffer_size());
    Ok(Icon::from_rgba(rgba, info.width, info.height)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_icon_decodes() {
        icon().unwrap();
    }

    #[test]
    fn menu_ids_map_to_actions() {
        assert_eq!(action(&MenuId::new(OPEN)), Some(Action::Open));
        assert_eq!(action(&MenuId::new(QUIT)), Some(Action::Quit));
        assert_eq!(action(&MenuId::new("42")), None);
    }
}
