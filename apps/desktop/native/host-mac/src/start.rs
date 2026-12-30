//! 命令行与启动的顺序：先定数据根、收好信号、抢到单实例锁，再写任何东西。

use atm_install_state::startup;

use crate::instance::{self, Started};
use crate::paths::Layout;
use crate::{app, language, lifecycle, login_item};

// 正式程序永远不带 e2e 的界面来源（与 Windows 宿主同一条守卫）。
const _: () = assert!(
    !atm_domain::principal::E2E_SURFACE,
    "atm-host-mac must never be built with atm-domain/e2e"
);

pub const VERSION: &str = env!("ATM_PRODUCT_VERSION");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Args {
    /// 只起服务，不开窗口：登录时启动、Agent 唤醒。
    pub background: bool,
    pub agent_wake: bool,
    /// `--login-item on|off`：安装脚本用，写好登录项就退出。
    pub login_item: Option<bool>,
}

pub fn parse(argv: &[String]) -> Result<Args, String> {
    let mut args = Args::default();
    let mut iter = argv.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--background" => args.background = true,
            "--agent-wake" => args.agent_wake = true,
            "--login-item" => {
                args.login_item = match iter.next().map(String::as_str) {
                    Some("on") => Some(true),
                    Some("off") => Some(false),
                    _ => return Err("LOGIN_ITEM_INVALID: expected --login-item on|off".into()),
                }
            }
            other => return Err(format!("ARGUMENT_UNKNOWN: {other}")),
        }
    }
    Ok(args)
}

/// 返回退出码。
pub fn run(argv: Vec<String>) -> i32 {
    let started = parse(&argv).and_then(|args| Layout::resolve().map(|layout| (args, layout)));
    let (args, layout) = match started {
        Ok(started) => started,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    if let Some(on) = args.login_item {
        return match login_item::set(&layout.exe, on) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("LOGIN_ITEM_FAILED: {error}");
                1
            }
        };
    }
    // 先收信号再抢锁：抢到锁之后，别的实例随时会发信号来要窗口，那时还没收的信号会直接结束进程。
    instance::block_signals();
    let root = &layout.v3_root;
    let primary = match startup::create_root(root).and_then(|()| instance::start(root)) {
        Ok(Started::Primary(primary)) => primary,
        Ok(Started::Running(pid)) => {
            if !args.background {
                instance::ask_for_window(pid);
            }
            return 0;
        }
        Err(error) => {
            eprintln!("DATA_ROOT_UNAVAILABLE: {}: {error}", root.display());
            return 1;
        }
    };
    let language = language::start(root);
    let lifecycle = lifecycle::install(root.join("logs"), VERSION);
    lifecycle::install_panic_hook(root.clone());
    lifecycle.start(args.background, args.agent_wake);
    app::run(layout, args, primary, language)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_arguments_are_errors_not_guesses() {
        let of = |argv: &[&str]| parse(&argv.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(of(&[]), Ok(Args::default()));
        assert_eq!(
            of(&["--background", "--agent-wake"]),
            Ok(Args {
                background: true,
                agent_wake: true,
                login_item: None
            })
        );
        assert_eq!(
            of(&["--login-item", "off"]).unwrap().login_item,
            Some(false)
        );
        for bad in [&["--login-item"][..], &["--login-item", "x"], &["--show"]] {
            assert!(of(bad).is_err(), "{bad:?}");
        }
    }
}
