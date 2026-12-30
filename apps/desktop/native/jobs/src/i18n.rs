//! `jobs` 里直接给人看的文字（ADR-018 第 5 节）：系统通知（Toast）的标题、更新状态的说明与建议操作。
//!
//! 按宿主进程的当前语言（`atm_locale::current()`）在生成时取。更新状态的码集合在 T-1233 冻结（界面按 `code`
//! 渲染），这里只给每个码配上两种语言的文字；状态文件里存的是生成那一刻的语言，界面不依赖它。

use atm_locale::{Lang, Text, current};

// ---------- 系统通知 ----------

pub const NOTICE_ASKS_USER: Text = Text::new("等你回复", "A task is waiting on you");
pub const NOTICE_WAITING: Text = Text::new("任务正在等待", "A task is waiting");
pub const NOTICE_BLOCKED: Text = Text::new("任务受阻", "A task is blocked");
pub const NOTICE_COMPLETED: Text = Text::new("任务已完成", "A task is done");
pub const NOTICE_LEFT_UNFINISHED: Text =
    Text::new("任务做到一半没人了", "An agent left a task unfinished");
pub const NOTICE_DUE: Text = Text::new("搁置的任务到日子了", "A shelved task is due");
pub const NOTICE_ASSIGNED: Text = Text::new(
    "另一台电脑交来一个任务",
    "Another computer handed over a task",
);
/// 任务与原因之间。
pub const NOTICE_COLON: Text = Text::new("：", ": ");
pub const NOTICE_BACKUP_FAILED: Text = Text::new("备份失败", "Backup failed");

// ---------- 更新：每个状态码的建议操作 ----------

const ACTION_CHECK_FAILED: Text = Text::new(
    "请检查本地更新目录中的安装包清单（atm-*.json）与安装包是否完整。",
    "Check that the installer manifest (atm-*.json) and the installer in the local update folder are complete.",
);
const ACTION_DOWNLOAD_FAILED: Text = Text::new(
    "请确认更新包仍在本地更新目录中，并稍后重试。",
    "Make sure the update package is still in the local update folder, then try again later.",
);
const ACTION_VERIFY_FAILED: Text = Text::new(
    "更新包不完整，请重新生成并投递完整安装包。",
    "The update package is incomplete. Rebuild and deliver the complete installer.",
);
const ACTION_INSTALL_FAILED: Text = Text::new(
    "更新没有装上，当前版本仍可使用；安装日志在安装目录的 state\\setup.log。",
    "The update wasn't installed and the current version still works. The install log is at state\\setup.log in the install folder.",
);
const ACTION_SOURCE_MISSING: Text = Text::new(
    "当前没有待安装的本地更新，无需处理。",
    "No local update is waiting. Nothing to do.",
);
const ACTION_SOURCE_CONSUMED: Text = Text::new(
    "本地更新已经装好，旧安装包已清理。",
    "The local update is installed and the old installer was removed.",
);
const ACTION_UNSUPPORTED: Text = Text::new(
    "便携版与源码运行不参与自动更新。",
    "Portable and source builds don't take part in automatic updates.",
);
const ACTION_CHECKING: Text = Text::new("正在检查本地更新。", "Checking for local updates.");
const ACTION_AVAILABLE: Text = Text::new(
    "已发现新版本，正在下载并校验。",
    "Found a new version. Downloading and verifying it.",
);
const ACTION_UP_TO_DATE: Text = Text::new("当前已是最新版本。", "You're on the latest version.");
const ACTION_READY: Text = Text::new(
    "新版本已就绪，点击「立即更新」重启生效。",
    "The new version is ready. Click \"Update now\" to restart and apply it.",
);
const ACTION_INSTALLING: Text = Text::new(
    "正在安装更新，完成后会自动重新打开。",
    "Installing the update. AyanamiTaskManager reopens when it's done.",
);
const ACTION_INSTALLED: Text = Text::new("已更新到最新版本。", "Updated to the latest version.");
const ACTION_OTHER: Text = Text::new(
    "当前版本仍可使用；请打开更新日志排查后重试。",
    "The current version still works. Check the update log, then try again.",
);

/// 状态码 → 建议操作。`entry` 是开始菜单里修复入口的名字（以实际存在的为准）。
pub fn update_action(code: &str, entry: &str) -> String {
    let text = match code {
        "CHECK_FAILED" => ACTION_CHECK_FAILED,
        "DOWNLOAD_FAILED" => ACTION_DOWNLOAD_FAILED,
        "VERIFY_FAILED" => ACTION_VERIFY_FAILED,
        "INSTALL_FAILED" => ACTION_INSTALL_FAILED,
        "UPDATE_SOURCE_MISSING" => ACTION_SOURCE_MISSING,
        "UPDATE_SOURCE_CONSUMED" => ACTION_SOURCE_CONSUMED,
        "UPDATE_RUNNER_MISSING" => {
            return match current() {
                Lang::ZhCn => format!("找不到安装程序，请运行开始菜单里的「{entry}」。"),
                Lang::En => {
                    format!("Installer not found. Run \"{entry}\" from the Start menu.")
                }
            };
        }
        "UPDATE_UNSUPPORTED" => ACTION_UNSUPPORTED,
        "CHECKING" => ACTION_CHECKING,
        "UPDATE_AVAILABLE" => ACTION_AVAILABLE,
        "UP_TO_DATE" => ACTION_UP_TO_DATE,
        "UPDATE_READY" => ACTION_READY,
        "INSTALLING" => ACTION_INSTALLING,
        "UPDATE_INSTALLED" => ACTION_INSTALLED,
        _ => ACTION_OTHER,
    };
    text.get().to_owned()
}

// ---------- 更新：状态说明 ----------

pub fn update_installing(version: &str) -> String {
    match current() {
        Lang::ZhCn => format!("正在安装 {version}，完成后会自动重新打开"),
        Lang::En => format!("Installing {version}. AyanamiTaskManager reopens when it's done"),
    }
}

pub const UPDATE_LAUNCH_FAILED: Text = Text::new("安装程序没有启动", "The installer didn't start");

pub const UPDATE_UNSUPPORTED: Text = Text::new(
    "便携版与源码运行不参与自动更新",
    "Portable and source builds don't update automatically",
);

/// `reason` 是清单检查的错误码（`PACKAGE_SIZE_MISMATCH` 之类），原样带上。
pub fn update_package_incomplete(version: &str, reason: &str) -> String {
    match current() {
        Lang::ZhCn => format!("{version} 的安装包不完整（{reason}）"),
        Lang::En => format!("The installer for {version} is incomplete ({reason})"),
    }
}

pub fn update_ready(version: &str) -> String {
    match current() {
        Lang::ZhCn => format!("{version} 已就绪，点击「立即更新」重启生效"),
        Lang::En => format!("{version} is ready. Click \"Update now\" to restart and apply it"),
    }
}

pub fn update_source_consumed(files: usize) -> String {
    match current() {
        Lang::ZhCn => format!("本地更新已安装完毕，已清理 {files} 个文件"),
        Lang::En if files == 1 => "The local update is installed; 1 file was removed".to_owned(),
        Lang::En => format!("The local update is installed; {files} files were removed"),
    }
}

pub const UPDATE_SOURCE_MISSING: Text = Text::new(
    "当前没有待安装的本地更新",
    "No local update is waiting to install",
);

pub fn update_installed(version: &str) -> String {
    match current() {
        Lang::ZhCn => format!("已更新到 {version}"),
        Lang::En => format!("Updated to {version}"),
    }
}

/// `outcome` 是事务日志里的大写枚举名（`ROLLED_BACK` 之类），原样带上。
pub fn update_not_installed(target: &str, outcome: &str, current_version: &str) -> String {
    match current() {
        Lang::ZhCn => format!("{target} 没有装上（{outcome}），当前仍是 {current_version}"),
        Lang::En => format!("{target} wasn't installed ({outcome}); still on {current_version}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use atm_locale::{has_cjk, scoped};

    const CODES: [&str; 15] = [
        "CHECK_FAILED",
        "DOWNLOAD_FAILED",
        "VERIFY_FAILED",
        "INSTALL_FAILED",
        "UPDATE_SOURCE_MISSING",
        "UPDATE_SOURCE_CONSUMED",
        "UPDATE_RUNNER_MISSING",
        "UPDATE_UNSUPPORTED",
        "CHECKING",
        "UPDATE_AVAILABLE",
        "UP_TO_DATE",
        "UPDATE_READY",
        "INSTALLING",
        "UPDATE_INSTALLED",
        "SOMETHING_ELSE",
    ];

    /// 每个带参数的文字在两种语言下渲染一遍（有分支的给多组参数）；`literal_guard` 检查每个 `pub fn` 都在这里出现。
    fn samples() -> Vec<String> {
        let mut out = Vec::new();
        for lang in [Lang::ZhCn, Lang::En] {
            out.extend(scoped(lang, || {
                let mut texts: Vec<String> = CODES
                    .iter()
                    .map(|code| update_action(code, "ATM Repair"))
                    .collect();
                texts.extend([
                    update_installing("3.3.1"),
                    update_package_incomplete("3.3.1", "PACKAGE_SIZE_MISMATCH"),
                    update_ready("3.3.1"),
                    update_source_consumed(1),
                    update_source_consumed(2),
                    update_installed("3.3.1"),
                    update_not_installed("3.3.1", "ROLLED_BACK", "3.3.0"),
                ]);
                texts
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
        // 每个码在英文下都有自己的说明（兜底只给不认识的码）。
        scoped(Lang::En, || {
            let other = update_action("SOMETHING_ELSE", "x");
            for code in &CODES[..14] {
                assert_ne!(update_action(code, "x"), other, "{code}");
            }
        });
    }

    #[test]
    fn the_repair_hint_names_the_entry_that_exists() {
        assert_eq!(
            scoped(Lang::ZhCn, || update_action(
                "UPDATE_RUNNER_MISSING",
                "ATM 修复"
            )),
            "找不到安装程序，请运行开始菜单里的「ATM 修复」。"
        );
        assert_eq!(
            scoped(Lang::En, || update_action(
                "UPDATE_RUNNER_MISSING",
                "ATM 修复"
            )),
            "Installer not found. Run \"ATM 修复\" from the Start menu."
        );
    }

    /// 码集合在 T-1233 冻结：界面的 `UPDATE_STATUS_CODES`（`packages/ui/src/i18n/error-codes.ts`）与这里
    /// 有自己文字的码一一对应，两边谁多一个都报出来。
    #[test]
    fn the_codes_match_the_frozen_interface_set() {
        let source = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../../packages/ui/src/i18n/error-codes.ts"),
        )
        .expect("read error-codes.ts");
        let block = source
            .split("export const UPDATE_STATUS_CODES = [")
            .nth(1)
            .and_then(|rest| rest.split("] as const;").next())
            .expect("UPDATE_STATUS_CODES in error-codes.ts");
        let mut frozen: Vec<&str> = block
            .split(',')
            .map(|item| item.trim().trim_matches('"'))
            .filter(|item| !item.is_empty())
            .collect();
        let mut here = CODES[..14].to_vec();
        frozen.sort_unstable();
        here.sort_unstable();
        assert_eq!(frozen, here);
        // 阳性对照：解析不是空转（读到的条目确实是码）。
        assert!(frozen.len() == 14 && frozen.contains(&"UPDATE_RUNNER_MISSING"));
    }
}
