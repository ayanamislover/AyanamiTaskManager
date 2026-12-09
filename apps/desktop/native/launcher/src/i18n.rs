//! 根启动器给人看的文字（ADR-018 第 5 节）：拒绝启动时的对话框与 stderr 句子。
//!
//! 语言在 `main` 里按 `atm_locale::resolve(N)` 解析一次（只读）。`entry` 是开始菜单里修复入口的名字，
//! 由 `atm_install_state::repair::repair_entry_label()` 按实际存在的文件现查——读不了安装记录时也照样给得出。

use atm_locale::{Lang, Text, current};

pub fn state_unreadable(error: &str, entry: &str) -> String {
    match current() {
        Lang::ZhCn => format!("安装状态无法读取（{error}），请运行开始菜单里的「{entry}」。"),
        Lang::En => format!(
            "The install state can't be read ({error}). Run \"{entry}\" from the Start menu."
        ),
    }
}

pub fn last_install_unfinished(entry: &str) -> String {
    match current() {
        Lang::ZhCn => format!("上次安装没有完成，请运行开始菜单里的「{entry}」。"),
        Lang::En => {
            format!("The last install didn't finish. Run \"{entry}\" from the Start menu.")
        }
    }
}

pub const INSTALLING: Text = Text::new(
    "正在安装或更新 AyanamiTaskManager，请稍后再打开。",
    "AyanamiTaskManager is being installed or updated. Open it again in a moment.",
);

pub fn install_unfinished(entry: &str) -> String {
    match current() {
        Lang::ZhCn => format!("安装没有完成，请运行开始菜单里的「{entry}」。"),
        Lang::En => format!("The install didn't finish. Run \"{entry}\" from the Start menu."),
    }
}

pub fn no_installed_version(entry: &str) -> String {
    match current() {
        Lang::ZhCn => format!("没有找到已安装的版本，请运行开始菜单里的「{entry}」。"),
        Lang::En => {
            format!("No installed version was found. Run \"{entry}\" from the Start menu.")
        }
    }
}

pub const RESTORED_LEGACY: Text = Text::new(
    "恢复把 ATM 装回了旧版（1.x），请从旧版的开始菜单项启动。",
    "Recovery put the old version of ATM (1.x) back. Start it from the old version's Start menu entry.",
);

pub fn files_incomplete(entry: &str) -> String {
    match current() {
        Lang::ZhCn => format!("当前版本的文件不完整，请运行开始菜单里的「{entry}」。"),
        Lang::En => format!(
            "The current version's files are incomplete. Run \"{entry}\" from the Start menu."
        ),
    }
}

pub fn cannot_start(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("无法启动 AyanamiTaskManager：{error}"),
        Lang::En => format!("Couldn't start AyanamiTaskManager: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use atm_locale::{has_cjk, scoped};

    /// 每个带参数的文字在两种语言下渲染一遍；`literal_guard` 检查每个 `pub fn` 都在这里出现。
    fn samples() -> Vec<String> {
        let mut out = Vec::new();
        for lang in [Lang::ZhCn, Lang::En] {
            out.extend(scoped(lang, || {
                vec![
                    state_unreadable("os error 5", "ATM Repair"),
                    last_install_unfinished("ATM Repair"),
                    install_unfinished("ATM Repair"),
                    no_installed_version("ATM Repair"),
                    files_incomplete("ATM Repair"),
                    cannot_start("os error 2"),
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
        // 英文界面配中文名的快捷方式：提示指向真实存在的那一个。
        assert_eq!(
            scoped(Lang::En, || install_unfinished("ATM 修复")),
            "The install didn't finish. Run \"ATM 修复\" from the Start menu."
        );
        assert_eq!(
            scoped(Lang::ZhCn, || install_unfinished("ATM 修复")),
            "安装没有完成，请运行开始菜单里的「ATM 修复」。"
        );
    }
}
