//! AyanamiTaskManager 的 macOS 程序（ADR-021 第 5 节）：WKWebView 窗口、菜单栏图标，ATM 3 的服务在同一个进程里。
//!
//! 界面桥、渲染文件、文字、日志和 Windows 宿主用的是同一份源文件；这里只写 Mac 自己的部分。别的系统上编译成
//! 空程序，免得工作区的检查要分平台。

#[cfg(target_os = "macos")]
mod agents;
#[cfg(target_os = "macos")]
#[path = "../../host/src/agents_call.rs"]
mod agents_call;
#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../../host/src/assets.rs"]
mod assets;
#[cfg(target_os = "macos")]
#[path = "../../host/src/bridge.rs"]
mod bridge;
#[cfg(target_os = "macos")]
mod clipboard;
#[cfg(target_os = "macos")]
mod frame;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
mod i18n;
#[cfg(target_os = "macos")]
mod instance;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../../host/src/language.rs"]
mod language;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../../host/src/lifecycle.rs"]
mod lifecycle;
#[cfg(target_os = "macos")]
mod login_item;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod menu;
#[cfg(target_os = "macos")]
mod notify;
#[cfg(target_os = "macos")]
mod paths;
#[cfg(target_os = "macos")]
mod start;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../../host/src/status.rs"]
mod status;
#[cfg(target_os = "macos")]
#[path = "../../host/src/ui_api.rs"]
mod ui_api;

#[cfg(target_os = "macos")]
use lifecycle::log;

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(start::run(std::env::args().skip(1).collect()));
}

#[cfg(not(target_os = "macos"))]
fn main() {}
