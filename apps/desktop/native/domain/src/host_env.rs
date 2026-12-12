//! 从宿主环境继承给子进程时要去掉的变量：派单（`atm-dispatch` 的 `child_env`）与密钥库运行器（规格 §6.11「环境」）
//! 共用一份清单。服务层不能依赖派单 crate，所以清单放在这里。

/// 从宿主环境继承时要去掉的变量（2.x `HOST_SESSION_ENV`）：它们属于「当前这个 Claude 会话」或 ATM 的用户凭证，
/// 继承下去会把派单会话串到宿主会话上（或把不该给 Agent 的凭证交出去）。用户配置类变量一律保留。
pub const HOST_SESSION_ENV: &[(&str, &str)] = &[
    (
        "CLAUDECODE",
        "标记「已在 Claude Code 会话里」，子进程会按嵌套会话处理",
    ),
    (
        "CLAUDE_CODE_ENTRYPOINT",
        "宿主的入口类型，子会话会冒用宿主的入口身份",
    ),
    (
        "CLAUDE_CODE_SSE_PORT",
        "宿主会话连着的 IDE 扩展端口，子会话会去连宿主的 IDE",
    ),
    (
        "CLAUDE_CODE_SESSION_ID",
        "宿主会话 ID；派单会话用自己的 --session-id",
    ),
    (
        "CLAUDE_CODE_HOST_SESSION_ID",
        "Claude 桌面 App 给宿主会话的绑定 ID",
    ),
    (
        "CLAUDE_CODE_CHILD_SESSION",
        "标记「由某个宿主会话派生」，派单会话是独立会话",
    ),
    (
        "CLAUDE_CODE_MESSAGING_SOCKET",
        "宿主会话与桌面 App 之间的 IPC 管道",
    ),
    (
        "CLAUDE_CODE_MESSAGING_TOKEN",
        "上面那条 IPC 管道的令牌，属于宿主会话的密钥",
    ),
    (
        "CLAUDE_CODE_SDK_HAS_HOST_AUTH_REFRESH",
        "登录态由宿主经 SDK 刷新；派单会话没有宿主，只能用自己的登录态",
    ),
    (
        "CLAUDE_CODE_SESSION_ATTENDED",
        "宿主会话有人值守；派单会话无人值守",
    ),
    ("CLAUDE_CODE_EXECPATH", "宿主 claude 可执行文件的路径"),
    ("CLAUDE_PID", "宿主 claude 进程的 PID"),
    (
        "CLAUDE_AGENT_SDK_VERSION",
        "宿主经 Agent SDK 拉起；派单会话不是",
    ),
    (
        "CLAUDE_CODE_DESKTOP_APP_VERSION",
        "宿主嵌在 Claude 桌面 App 里；派单会话不是",
    ),
    (
        "CLAUDE_CODE_TERMINAL_MCP_TOOLS",
        "桌面 App 终端面板只提供给宿主会话的工具清单",
    ),
    (
        "CLAUDE_CODE_ENABLE_ASK_USER_QUESTION_TOOL",
        "宿主界面能回答提问；无头会话没人回答，只会卡住",
    ),
    (
        "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING",
        "SDK 宿主的文件检查点协议，无头会话没有接收方",
    ),
    (
        "SENTRY-TRACE",
        "宿主的链路追踪上下文，派单会话会被记到宿主的 trace 下",
    ),
    ("BAGGAGE", "同上（W3C baggage 追踪上下文）"),
    (
        "AYANAMI_TASK_USER_TOKEN",
        "ATM 用户凭证：交给 Agent 会让 USER_ONLY 形同虚设",
    ),
];

/// 运行器另外按前缀去掉的变量（不分大小写，规格 §6.11）：ATM 自己的变量。授权也不能设置或绑定这些前缀的名字。
pub const STRIPPED_PREFIXES: &[&str] = &["ATM_", "ATM3_", "AYANAMI_TASK_"];

/// 名字（不分大小写）在 [`HOST_SESSION_ENV`] 里，或以 [`STRIPPED_PREFIXES`] 之一开头。
pub fn stripped(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    HOST_SESSION_ENV.iter().any(|(n, _)| *n == upper)
        || STRIPPED_PREFIXES.iter().any(|p| upper.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_prefixes_are_case_insensitive() {
        assert!(stripped("claudecode") && stripped("CLAUDE_CODE_SESSION_ID"));
        assert!(
            stripped("atm_anything")
                && stripped("ATM3_DATA_DIR")
                && stripped("Ayanami_Task_User_Token")
        );
        assert!(!stripped("PATH") && !stripped("ANTHROPIC_API_KEY") && !stripped("ATMOSPHERE"));
    }
}
