//! 给人看的文字：与 Windows 宿主共用的那一份，加上 Mac 菜单里的（叫法照系统自己的菜单）。

#[path = "../../host/src/i18n.rs"]
mod shared;

use atm_locale::Text;
pub use shared::*;

/// 关窗在 Mac 上本来就不退出，不用再强调「完全」。
pub const TRAY_QUIT: Text = Text::new("退出", "Quit");
pub const MENU_ABOUT: Text = Text::new("关于 AyanamiTaskManager", "About AyanamiTaskManager");
pub const MENU_HIDE: Text = Text::new("隐藏 AyanamiTaskManager", "Hide AyanamiTaskManager");
pub const MENU_HIDE_OTHERS: Text = Text::new("隐藏其他", "Hide Others");
pub const MENU_SHOW_ALL: Text = Text::new("全部显示", "Show All");
pub const MENU_QUIT: Text = Text::new("退出 AyanamiTaskManager", "Quit AyanamiTaskManager");
pub const MENU_EDIT: Text = Text::new("编辑", "Edit");
pub const MENU_UNDO: Text = Text::new("撤销", "Undo");
pub const MENU_REDO: Text = Text::new("重做", "Redo");
pub const MENU_CUT: Text = Text::new("剪切", "Cut");
pub const MENU_COPY: Text = Text::new("拷贝", "Copy");
pub const MENU_PASTE: Text = Text::new("粘贴", "Paste");
pub const MENU_SELECT_ALL: Text = Text::new("全选", "Select All");
pub const MENU_WINDOW: Text = Text::new("窗口", "Window");
pub const MENU_CLOSE: Text = Text::new("关闭窗口", "Close Window");
pub const MENU_MINIMIZE: Text = Text::new("最小化", "Minimize");
pub const MENU_ZOOM: Text = Text::new("缩放", "Zoom");
