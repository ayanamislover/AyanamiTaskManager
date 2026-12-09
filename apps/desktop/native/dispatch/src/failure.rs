//! 派单记录结束原因的码（ADR-018 第 4 节）：界面按码取文字，`error` 原文照旧（手机快照、账本只用原文）。
//!
//! 原因的句子都由这个 crate 写下（这里的常量与 [`crate::outcome`]），所以码按原文认：库里的
//! `dispatch_runs` 没有放码的列，加列要迁移 schema；按原文认还能让旧记录也有码。认不出的
//! （例如 Claude 自己的 result 文本）没有码，界面显示原文。新增一种原因时在这里加常量与码，
//! 并在用例里覆盖它的产生处。

use crate::errors::CLAUDE_LOGIN_REQUIRED_MESSAGE;
use crate::outcome::{IDENTITY_LOST_MARK, NO_RESULT_SUFFIX, PROCESS_ENDED, PROCESS_EXITED_PREFIX};

/// 用户在界面上取消。
pub const CANCELLED_BY_USER: &str = "用户取消";
/// 关掉派单时排队中的被取消；启动时派单已关闭。
pub const DISPATCH_TURNED_OFF: &str = "派单已关闭";
/// 宿主重启时还在排队的（重启后没有授权，不自动拉起）。
pub const QUEUED_BEFORE_RESTART: &str =
    "ATM 重启前这次派单还在排队，没有启动：需要的话请重新交给 Claude";
/// 找不到 claude 可执行文件。
pub const CLAUDE_NOT_FOUND: &str = "找不到 Claude Code 命令行（claude）";
/// 起不了会话，后面接原因（诊断文本）。
pub const LAUNCH_FAILED_PREFIX: &str = "启动失败：";
/// 排队期间任务被领取、改了状态或删掉，后面接原因。
pub const TASK_CHANGED_PREFIX: &str = "排队期间任务状态已变化：";
/// 宿主重启时会话已结束，后面接按日志定的原因。
pub const ENDED_DURING_RESTART_PREFIX: &str = "宿主重启时会话已结束；";

/// 结束原因的码；认不出时 `None`。
pub fn code_of(error: &str) -> Option<&'static str> {
    let exact = [
        (CANCELLED_BY_USER, "CANCELLED_BY_USER"),
        (DISPATCH_TURNED_OFF, "DISPATCH_TURNED_OFF"),
        (QUEUED_BEFORE_RESTART, "QUEUED_BEFORE_RESTART"),
        (CLAUDE_NOT_FOUND, "CLAUDE_NOT_FOUND"),
        (CLAUDE_LOGIN_REQUIRED_MESSAGE, "CLAUDE_LOGIN_REQUIRED"),
    ];
    if let Some((_, code)) = exact.iter().find(|(text, _)| *text == error) {
        return Some(code);
    }
    if error.starts_with(ENDED_DURING_RESTART_PREFIX) {
        return Some("ENDED_DURING_RESTART");
    }
    if error.starts_with(LAUNCH_FAILED_PREFIX) {
        return Some("LAUNCH_FAILED");
    }
    if error.starts_with(TASK_CHANGED_PREFIX) {
        return Some("TASK_CHANGED");
    }
    if error.contains(IDENTITY_LOST_MARK) {
        return Some("IDENTITY_LOST");
    }
    if error.starts_with(PROCESS_ENDED) || error.starts_with(PROCESS_EXITED_PREFIX) {
        return Some(if error.ends_with(NO_RESULT_SUFFIX) {
            "NO_RESULT"
        } else {
            "PROCESS_FAILED"
        });
    }
    None
}

/// 全部的码：界面目录（`packages/ui/src/i18n/*/errors.ts` 的 `dispatchRun`）按它们逐一给出文字，
/// `tests/guards.rs` 核对。
pub const CODES: &[&str] = &[
    "CANCELLED_BY_USER",
    "DISPATCH_TURNED_OFF",
    "QUEUED_BEFORE_RESTART",
    "CLAUDE_NOT_FOUND",
    "CLAUDE_LOGIN_REQUIRED",
    "ENDED_DURING_RESTART",
    "LAUNCH_FAILED",
    "TASK_CHANGED",
    "IDENTITY_LOST",
    "NO_RESULT",
    "PROCESS_FAILED",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outcome::identity_lost_message;

    #[test]
    fn every_reason_written_by_the_dispatcher_has_a_code() {
        let cases = [
            (CANCELLED_BY_USER.to_owned(), "CANCELLED_BY_USER"),
            (DISPATCH_TURNED_OFF.to_owned(), "DISPATCH_TURNED_OFF"),
            (QUEUED_BEFORE_RESTART.to_owned(), "QUEUED_BEFORE_RESTART"),
            (CLAUDE_NOT_FOUND.to_owned(), "CLAUDE_NOT_FOUND"),
            (
                CLAUDE_LOGIN_REQUIRED_MESSAGE.to_owned(),
                "CLAUDE_LOGIN_REQUIRED",
            ),
            (format!("{LAUNCH_FAILED_PREFIX}拒绝访问"), "LAUNCH_FAILED"),
            (format!("{TASK_CHANGED_PREFIX}任务已不存在"), "TASK_CHANGED"),
            (
                identity_lost_message(Some(42), "宿主重启后"),
                "IDENTITY_LOST",
            ),
            (
                identity_lost_message(None, "接管后连续几次"),
                "IDENTITY_LOST",
            ),
            (
                format!("{ENDED_DURING_RESTART_PREFIX}{CLAUDE_LOGIN_REQUIRED_MESSAGE}"),
                "ENDED_DURING_RESTART",
            ),
            (format!("{PROCESS_ENDED}{NO_RESULT_SUFFIX}"), "NO_RESULT"),
            (
                format!("{PROCESS_EXITED_PREFIX}3）{NO_RESULT_SUFFIX}"),
                "NO_RESULT",
            ),
            (
                format!("{PROCESS_EXITED_PREFIX}3）：line1 | line2"),
                "PROCESS_FAILED",
            ),
            (format!("{PROCESS_ENDED}：boom"), "PROCESS_FAILED"),
        ];
        for (text, code) in cases {
            assert_eq!(code_of(&text), Some(code), "{text}");
            assert!(CODES.contains(&code), "{code}");
        }
        // Claude 自己的 result 文本没有码：界面显示原文。
        assert_eq!(code_of("API Error: 529"), None);
        assert_eq!(code_of("error_max_turns"), None);
        assert_eq!(code_of(""), None);
    }
}
