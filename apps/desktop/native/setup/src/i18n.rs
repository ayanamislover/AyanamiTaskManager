//! 安装器给人看的文字（ADR-018 第 5 节）：对话框、写进 setup.log 的提示与错误句子。
//!
//! 语言在 `main` 里按 `atm_locale::resolve(N)` 解析一次（只读，不写偏好文件）。错误句子开头的错误码
//! （`REPAIR_UNINSTALLING:` 之类）是脚本与日志检索的依据，两种语言里一字不变，只翻译冒号后面的句子。

use atm_locale::{Lang, Text, current};

pub const DIALOG_TITLE: Text = Text::new("AyanamiTaskManager 安装", "AyanamiTaskManager Setup");

pub const NO_MANIFEST: Text = Text::new(
    "没有找到安装包清单（atm-x.y.z-win-x64.json）。",
    "No installer manifest (atm-x.y.z-win-x64.json) was found.",
);

pub fn package_invalid(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("安装包无效：{error}"),
        Lang::En => format!("The installer package is invalid: {error}"),
    }
}

pub fn cannot_start(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("无法开始安装：{error}"),
        Lang::En => format!("Setup couldn't start: {error}"),
    }
}

pub fn installed(version: &str) -> String {
    match current() {
        Lang::ZhCn => format!("AyanamiTaskManager {version} 已安装。"),
        Lang::En => format!("AyanamiTaskManager {version} is installed."),
    }
}

pub fn already_installed(version: &str) -> String {
    match current() {
        Lang::ZhCn => format!("AyanamiTaskManager {version} 已经安装，无需重复安装。"),
        Lang::En => format!("AyanamiTaskManager {version} is already installed."),
    }
}

pub fn install_failed(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!("安装没有完成，原来的版本保持不变。\n\n{error}"),
        Lang::En => format!("Setup didn't finish. The previous version is unchanged.\n\n{error}"),
    }
}

/// 安装记录（事务日志、`app.json`）读不出来：坏了，或者是别的版本写的、这个版本不认识。
pub fn state_unreadable(error: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "STATE_UNREADABLE: 安装记录读不出来（{error}）。它可能是别的版本的安装程序写的：请用最后一次安装时的那个安装程序修复。没有改动任何文件"
        ),
        Lang::En => format!(
            "STATE_UNREADABLE: the install record can't be read ({error}). Another version's installer may have written it: repair with the installer you used last. Nothing was changed"
        ),
    }
}

pub fn roots_overlap(root: &str, install_root: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "DATA_DIR_OVERLAPS_INSTALL_ROOT: 目录 {root} 与安装目录 {install_root} 互相包含；请先把它移到别处"
        ),
        Lang::En => format!(
            "DATA_DIR_OVERLAPS_INSTALL_ROOT: the folder {root} and the install folder {install_root} contain one another. Move it somewhere else first"
        ),
    }
}

pub const REPAIR_UNINSTALLING: Text = Text::new(
    "REPAIR_UNINSTALLING: 卸载没有完成，请从系统「应用」里再卸载一次",
    "REPAIR_UNINSTALLING: uninstall didn't finish. Uninstall it again from Settings > Apps",
);

pub const REPAIR_RECOVERY_FAILED: Text = Text::new(
    "REPAIR_RECOVERY_FAILED: 撤销仍然没有完成，原因见安装目录的 state\\setup.log",
    "REPAIR_RECOVERY_FAILED: the undo still didn't finish. See state\\setup.log in the install folder for why",
);

/// `state` 与 `outcome` 是事务日志里的枚举（调用方用 `{:?}` 格式化好）。
pub fn repair_barrier(txn: &str, state: &str, outcome: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "REPAIR_BARRIER_REMAINS: 安装记录 {txn} 仍是 {state}/{outcome}，没有修复；原因见安装目录的 state\\setup.log"
        ),
        Lang::En => format!(
            "REPAIR_BARRIER_REMAINS: install record {txn} is still {state}/{outcome} and was not repaired. See state\\setup.log in the install folder for why"
        ),
    }
}

pub const REPAIR_NOT_INSTALLED: Text = Text::new(
    "REPAIR_NOT_INSTALLED: 没有找到已安装的版本，请重新运行安装包",
    "REPAIR_NOT_INSTALLED: no installed version was found. Run the installer again",
);

pub fn repair_version_missing(version: &str) -> String {
    match current() {
        Lang::ZhCn => format!("REPAIR_VERSION_MISSING: app-{version} 不完整"),
        Lang::En => format!("REPAIR_VERSION_MISSING: app-{version} is incomplete"),
    }
}

pub fn confirm_uninstall(data_root: &str) -> String {
    match current() {
        Lang::ZhCn => format!("卸载 AyanamiTaskManager？\n\n你的任务数据会保留在：\n{data_root}"),
        Lang::En => {
            format!("Uninstall AyanamiTaskManager?\n\nYour task data stays in:\n{data_root}")
        }
    }
}

pub fn uninstall_incomplete(count: usize, first: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "UNINSTALL_INCOMPLETE: {count} 个文件仍被占用（{first}）。关闭使用它们的程序后，从系统「应用」里再卸载一次即可继续。"
        ),
        Lang::En => {
            let files = if count == 1 {
                "1 file is".to_owned()
            } else {
                format!("{count} files are")
            };
            format!(
                "UNINSTALL_INCOMPLETE: {files} still in use ({first}). Close the programs using them, then uninstall again from Settings > Apps to continue."
            )
        }
    }
}

pub const UNINSTALL_IN_PROGRESS: Text = Text::new(
    "UNINSTALL_IN_PROGRESS: 卸载没有完成，请从系统「应用」里再卸载一次",
    "UNINSTALL_IN_PROGRESS: uninstall didn't finish. Uninstall it again from Settings > Apps",
);

/// 修复入口快捷方式的说明：跟随快捷方式自己的名字（中文名配中文说明），不跟随这次运行的语言。
pub const REPAIR_SHORTCUT_DESCRIPTION: Text = Text::new(
    "修复 AyanamiTaskManager 的安装",
    "Repair the AyanamiTaskManager installation",
);

/// `entry` 是开始菜单项的名字（「ATM 修复」或「ATM Repair」，以实际存在的为准）。
pub fn recovery_failed_run_repair(entry: &str) -> String {
    match current() {
        Lang::ZhCn => {
            format!("RECOVERY_FAILED: 上一次安装没能撤销干净，请先运行开始菜单里的「{entry}」")
        }
        Lang::En => format!(
            "RECOVERY_FAILED: the last install wasn't fully undone. Run \"{entry}\" from the Start menu first"
        ),
    }
}

pub fn unfinished_not_undone(entry: &str) -> String {
    match current() {
        Lang::ZhCn => format!("RECOVERY_FAILED: 未完成的事务没能撤销，请运行「{entry}」"),
        Lang::En => format!(
            "RECOVERY_FAILED: an unfinished transaction couldn't be undone. Run \"{entry}\" from the Start menu"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use atm_locale::{has_cjk, scoped};

    /// 每个带参数的文字在两种语言下渲染一遍（有分支的给多组参数）；`literal_guard` 检查每个 `pub fn` 都在这里出现。
    fn samples() -> Vec<String> {
        let mut out = Vec::new();
        for lang in [Lang::ZhCn, Lang::En] {
            out.extend(scoped(lang, || {
                vec![
                    package_invalid("bad hash"),
                    cannot_start("INSTALL_LOCK_BUSY"),
                    installed("3.3.0"),
                    already_installed("3.3.0"),
                    install_failed("SEAL_FAILED"),
                    state_unreadable("invalid install.json"),
                    roots_overlap(r"C:\d", r"C:\d\i"),
                    repair_barrier("t1", "Seal", "None"),
                    repair_version_missing("3.3.0"),
                    confirm_uninstall(r"C:\d"),
                    uninstall_incomplete(1, r"C:\i\a.exe"),
                    uninstall_incomplete(3, r"C:\i\a.exe"),
                    recovery_failed_run_repair("ATM Repair"),
                    unfinished_not_undone("ATM Repair"),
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
    }

    #[test]
    fn english_plurals_and_error_codes() {
        scoped(Lang::En, || {
            assert!(uninstall_incomplete(1, "f").contains("1 file is still"));
            assert!(uninstall_incomplete(2, "f").contains("2 files are still"));
        });
        for lang in [Lang::ZhCn, Lang::En] {
            scoped(lang, || {
                for (text, code) in [
                    (REPAIR_UNINSTALLING.get().to_owned(), "REPAIR_UNINSTALLING:"),
                    (repair_version_missing("1"), "REPAIR_VERSION_MISSING:"),
                    (uninstall_incomplete(1, "f"), "UNINSTALL_INCOMPLETE:"),
                    (unfinished_not_undone("e"), "RECOVERY_FAILED:"),
                    (state_unreadable("e"), "STATE_UNREADABLE:"),
                ] {
                    assert!(text.starts_with(code), "{text}");
                }
            });
        }
    }
}
