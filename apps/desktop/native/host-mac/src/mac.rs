//! 只有 macOS 才有的调用：Dock 与焦点、App Nap、剪贴板、系统的小命令。

use std::process::{Command, Stdio};

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
use tao::event_loop::{EventLoop, EventLoopWindowTarget};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS, EventLoopWindowTargetExtMacOS};
use tray_icon::menu::{Menu, Submenu};
use wry::{WebViewBuilder, WebViewBuilderExtDarwin};

use crate::app::UserEvent;

/// 后台启动不进 Dock，也不抢焦点。
pub fn prepare(event_loop: &mut EventLoop<UserEvent>, background: bool) {
    event_loop.set_activation_policy(policy(!background));
    event_loop.set_activate_ignoring_other_apps(!background);
}

/// 有窗口时在 Dock 里、有菜单栏；关了窗口只剩菜单栏图标。
pub fn show_in_dock(target: &EventLoopWindowTarget<UserEvent>, shown: bool) {
    target.set_activation_policy_at_runtime(policy(shown));
}

fn policy(in_dock: bool) -> ActivationPolicy {
    if in_dock {
        ActivationPolicy::Regular
    } else {
        ActivationPolicy::Accessory
    }
}

/// 没有窗口时系统会让程序打盹（App Nap），另一台电脑和 Agent 就等不到回答。活动一直持有到进程结束；
/// 电脑自己该睡还是睡。
pub fn stay_responsive() {
    let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        &NSString::from_str("ATM service"),
    );
    std::mem::forget(activity);
}

pub fn copy_text(text: &str) -> bool {
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    // SAFETY: 系统的常量。
    board.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
}

pub fn install_menu(menu: &Menu, window: &Submenu) {
    menu.init_for_nsapp();
    window.set_as_windows_menu_for_nsapp();
}

/// 页面进程被系统收走（内存紧张时）就只剩一片空白：交给 `gone` 重新加载。
pub fn on_page_gone(builder: WebViewBuilder<'_>, gone: impl Fn() + 'static) -> WebViewBuilder<'_> {
    builder.with_on_web_content_process_terminate_handler(gone)
}

/// 网页链接交给默认浏览器；别的协议一律不开。
pub fn open_link(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    let mut open = Command::new("/usr/bin/open");
    open.arg(url).stdin(Stdio::null());
    std::thread::spawn(move || open.status());
}

/// 「关于本机」里的电脑名：名册里、「交给 <电脑名>」里显示的就是它。
pub fn computer_name() -> Option<String> {
    let out = Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()?;
    let name = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!name.is_empty()).then_some(name)
}
