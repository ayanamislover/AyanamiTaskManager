import type { ErrorTexts } from "../error-info.js";

/**
 * 错误提示（ADR-018 第 3 节）。中文界面对领域错误照旧显示服务端的 message；这里的中文只用于：
 * `override` 里界面自己写的提示（例如 Agent 接入那几句带修复步骤的话），以及没有 message 时的兜底。
 */
export const errors = {
  generic: (code: string) => `操作没有完成（${code}）。`,
  invalidField: (field: string) => `参数不合法：${field}`,
  override: {
    KIMI_CODE_CONFIG_INVALID_JSON:
      "~/.kimi-code/mcp.json 不是合法的 JSON，ATM 没有改动它。请先修正或移走这个文件，再点一次。",
    CLAUDE_CONFIG_INVALID_JSON:
      "Claude 的配置文件不是合法的 JSON，ATM 没有改动它。请先修正这个文件，再点一次。",
    CLAUDE_CODE_CLI_NOT_FOUND: "没有找到 claude 命令行，Claude Code 的接入需要它来写配置。",
    AGENT_SKILL_MODIFIED_REQUIRES_REPAIR: "有 Skill 被手动改过，请点「修复」（会先备份再覆盖）。",
    AGENT_RULE_MODIFIED_REQUIRES_REPAIR:
      "全局规则里 ATM 的区块被手动改过，请点「修复」（会先备份）。",
    AGENT_RULE_NEEDS_EXPLICIT_UPDATE: "全局规则有新版本，请点「更新」。",
    LANGUAGE_SAVE_FAILED: "界面语言没有保存，请稍后再试。",
    // 宿主桥的码（`host/src/app.rs`）：每个码只有一种说法，两种语言都取目录。
    SOURCE_CONFLICT: "数据源冲突，需要先选择数据源",
    SOURCE_CHOICE_RUNNING: "正在按上一次的选择启动",
    SOURCE_NOT_IN_CONFLICT: "现在没有需要选择的数据来源",
    ATM_BRIDGE_FAILED: "桌面端没有完成这次调用，请稍后再试。",
  },
  /**
   * 导入预览的警告（ADR-018 第 4 节）：界面应答的 `warningCodes` 与 `warnings` 一一对应，按码取这里的文字；
   * 没有 `warningCodes`（旧应答）时显示 `warnings` 原文。中文与服务端原文相同。
   */
  importWarning: {
    TASKS_BEFORE_FIRST_HEADING: "源文件在首个一级标题前包含任务，已归入“导入任务”目标。",
    NO_STRUCTURE: "未识别到标题或 checkbox，全部内容将保留为参考记录。",
  },
  /**
   * 派单记录的结束原因（ADR-018 第 4 节）：状态应答里每条记录的 `errorCode`（`dispatch/src/failure.rs`）。
   * 带诊断尾巴的几种（启动失败、进程异常退出等）这里只是主句，`error` 原文放进标了 `data-diagnostic` 的详情区；
   * 没有 `errorCode` 的记录（例如 Claude 自己的 result 文本）显示原文。
   */
  dispatchRun: {
    CANCELLED_BY_USER: "用户取消",
    DISPATCH_TURNED_OFF: "派单已关闭",
    QUEUED_BEFORE_RESTART: "ATM 重启前这次派单还在排队，没有启动：需要的话请重新交给 Claude",
    CLAUDE_NOT_FOUND: "找不到 Claude Code 命令行（claude）",
    CLAUDE_LOGIN_REQUIRED:
      "Claude Code 未登录或登录已过期：在电脑终端运行 claude auth login 后再交给 Claude",
    ENDED_DURING_RESTART: "宿主重启时会话已结束",
    LAUNCH_FAILED: "启动失败",
    TASK_CHANGED: "排队期间任务状态已变化",
    IDENTITY_LOST:
      "无法确认 Claude 进程身份，已停止跟踪，没有结束该进程；如仍在运行可在任务管理器里手动结束",
    NO_RESULT: "进程已结束，日志里没有 result 行",
    PROCESS_FAILED: "进程异常退出",
  },
  /** 按码的英文提示在英文目录里；中文界面用服务端 message，这里保持为空。 */
  code: {} as ErrorTexts,
};
