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
  },
  /** 按码的英文提示由 T-1236 填进英文目录；中文界面用服务端 message，这里保持为空。 */
  code: {} as ErrorTexts,
};
