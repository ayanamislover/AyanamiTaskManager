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

pub fn roots_overlap(data_dir: &str, install_root: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "DATA_DIR_OVERLAPS_INSTALL_ROOT: 数据目录 {data_dir} 与安装目录 {install_root} 互相包含；请先把数据目录移到别处"
        ),
        Lang::En => format!(
            "DATA_DIR_OVERLAPS_INSTALL_ROOT: the data folder {data_dir} and the install folder {install_root} contain one another. Move the data folder somewhere else first"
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

pub const MANUAL_NO_STEP: Text = Text::new(
    "没有记录失败在哪一步",
    "it doesn't record which step failed",
);
pub const MANUAL_NO_SNAPSHOT: Text = Text::new(
    "撤销所需的快照不完整或已丢失",
    "the snapshot the undo needs is incomplete or missing",
);
pub const MANUAL_NEXT_LEGACY: Text = Text::new(
    "安装目录里同时有旧版（Electron）文件，卸载也会拒绝处理：请保持安装目录原样，按日志里最后失败的那一步人工核对后再处理。",
    "The install folder also holds old (Electron) files, so uninstall would refuse too. Leave the install folder as it is and check it by hand against the last failed step in the log.",
);
pub const MANUAL_NEXT_UNINSTALL: Text = Text::new(
    "请从系统「应用」里卸载 AyanamiTaskManager（任务数据会保留），再重新运行安装包。",
    "Uninstall AyanamiTaskManager from Settings > Apps (your task data is kept), then run the installer again.",
);

/// `missing` 与 `next` 是上面的 `MANUAL_*` 之一（同一种语言）。
pub fn manual_repair(
    from: &str,
    to: &str,
    txn: &str,
    missing: &str,
    next: &str,
    log: &str,
) -> String {
    match current() {
        Lang::ZhCn => format!(
            "REPAIR_MANUAL_REQUIRED: 上一次撤销失败的记录（{from} → {to}，事务 {txn}）来自旧版安装器，{missing}，无法确定安装处于什么状态，因此没有自动修复，也没有把它标记为完成。{next}详情见 {log}"
        ),
        Lang::En => format!(
            "REPAIR_MANUAL_REQUIRED: the record of the last failed undo ({from} → {to}, transaction {txn}) comes from an older installer and {missing}, so the state of the install can't be determined. It was not repaired automatically and not marked as finished. {next} Details: {log}"
        ),
    }
}

pub fn confirm_uninstall(data_dir: &str) -> String {
    match current() {
        Lang::ZhCn => format!("卸载 AyanamiTaskManager？\n\n你的任务数据会保留在：\n{data_dir}"),
        Lang::En => {
            format!("Uninstall AyanamiTaskManager?\n\nYour task data stays in:\n{data_dir}")
        }
    }
}

pub const UNINSTALL_LEGACY: Text = Text::new(
    "UNINSTALL_LEGACY: 这是旧版（Electron）安装，请用系统「应用」里的卸载",
    "UNINSTALL_LEGACY: this is an old (Electron) install. Uninstall it from Settings > Apps",
);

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

/// `installed` 是装着的旧版本号，`converting` 是最后一个带 2.x 转换的版本。
pub fn older_install(installed: &str, converting: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "OLDER_INSTALL: 这台电脑上装的是 ATM {installed}，这个版本不能直接升级它：请先安装 ATM {converting}，打开一次完成数据转换，再安装这个版本。没有改动任何文件"
        ),
        Lang::En => format!(
            "OLDER_INSTALL: ATM {installed} is installed here, and this version can't upgrade it directly. Install ATM {converting} first, open it once to convert your data, then install this version. Nothing was changed"
        ),
    }
}

pub fn older_unfinished(converting: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "OLDER_INSTALL_UNFINISHED: 上一次从 3.0 之前的版本升级（或退回去）没有完成：请先用 ATM {converting} 的安装程序修复或重新安装，再安装这个版本。没有改动任何文件"
        ),
        Lang::En => format!(
            "OLDER_INSTALL_UNFINISHED: an upgrade from (or a return to) a version before 3.0 didn't finish. Repair or reinstall with the ATM {converting} installer first, then install this version. Nothing was changed"
        ),
    }
}

pub fn rollback_to_older(previous: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "ROLLBACK_TO_OLDER: 上一个版本是 ATM {previous}，这个版本不支持退回 3.0 之前。没有改动任何文件"
        ),
        Lang::En => format!(
            "ROLLBACK_TO_OLDER: the previous version is ATM {previous}, and this version can't go back to anything before 3.0. Nothing was changed"
        ),
    }
}

/// 没有装 ATM、但留着没转换过的 2.x 数据：PROBE 拒绝，版本没有切换。
pub fn legacy_data_only(converting: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "LEGACY_DATA_ONLY: 这台电脑上只有 2.x 的数据，这个版本不能转换它：请先安装 ATM {converting}，打开一次完成数据转换，再安装这个版本。旧数据没有改动"
        ),
        Lang::En => format!(
            "LEGACY_DATA_ONLY: this computer only has 2.x data, which this version can't convert. Install ATM {converting} first, open it once to convert your data, then install this version. The old data is untouched"
        ),
    }
}

/// 3.x 的数据对不上它的清单、旁边又有 2.x 数据：PROBE 拒绝，版本没有切换。`root` 是 3.x 数据根。
pub fn data_untrusted(root: &str) -> String {
    match current() {
        Lang::ZhCn => format!(
            "V3_DATA_UNTRUSTED: {root} 里的数据和它的清单对不上，装上这个版本也打不开。数据和已安装的版本都没有改动：请先把这个文件夹整个复制一份留存，再用 atm recover --offline 从备份恢复，然后重新安装"
        ),
        Lang::En => format!(
            "V3_DATA_UNTRUSTED: the data in {root} doesn't match its manifest, so this version couldn't open it either. Your data and the installed version are unchanged. Copy that whole folder somewhere safe, recover from a backup with atm recover --offline, then install again"
        ),
    }
}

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
                    roots_overlap(r"C:\d", r"C:\d\i"),
                    repair_barrier("t1", "Seal", "None"),
                    repair_version_missing("3.3.0"),
                    manual_repair(
                        "2.0.0",
                        "2.0.1",
                        "t1",
                        MANUAL_NO_STEP.get(),
                        MANUAL_NEXT_UNINSTALL.get(),
                        r"C:\i\state\setup.log",
                    ),
                    confirm_uninstall(r"C:\d"),
                    uninstall_incomplete(1, r"C:\i\a.exe"),
                    uninstall_incomplete(3, r"C:\i\a.exe"),
                    recovery_failed_run_repair("ATM Repair"),
                    unfinished_not_undone("ATM Repair"),
                    older_install("2.0.0", "3.5.0"),
                    older_unfinished("3.5.0"),
                    rollback_to_older("2.0.0"),
                    legacy_data_only("3.5.0"),
                    data_untrusted(r"C:\n"),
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
                    (older_install("2.0.0", "3.5.0"), "OLDER_INSTALL:"),
                    (older_unfinished("3.5.0"), "OLDER_INSTALL_UNFINISHED:"),
                    (rollback_to_older("2.0.0"), "ROLLBACK_TO_OLDER:"),
                    (legacy_data_only("3.5.0"), "LEGACY_DATA_ONLY:"),
                    (data_untrusted(r"C:\n"), "V3_DATA_UNTRUSTED:"),
                ] {
                    assert!(text.starts_with(code), "{text}");
                }
            });
        }
    }
}
