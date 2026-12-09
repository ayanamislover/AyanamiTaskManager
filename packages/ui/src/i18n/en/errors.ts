import type { ErrorTexts } from "../error-info.js";
import type { Messages } from "../types.js";
import type { errors as zh } from "../zh-CN/errors.js";

export const errors: Messages<typeof zh> = {
  generic: (code) => `Something went wrong (${code}).`,
  invalidField: (field) => `Invalid value: ${field}`,
  override: {
    KIMI_CODE_CONFIG_INVALID_JSON:
      "~/.kimi-code/mcp.json isn't valid JSON, so ATM left it alone. Fix or move the file, then try again.",
    CLAUDE_CONFIG_INVALID_JSON:
      "Claude's config file isn't valid JSON, so ATM left it alone. Fix the file, then try again.",
    CLAUDE_CODE_CLI_NOT_FOUND:
      "The claude command line wasn't found. Claude Code integration needs it to write the config.",
    AGENT_SKILL_MODIFIED_REQUIRES_REPAIR:
      "A skill was edited by hand. Click Repair (the current files are backed up first).",
    AGENT_RULE_MODIFIED_REQUIRES_REPAIR:
      "ATM's block in the global rules was edited by hand. Click Repair (it is backed up first).",
    AGENT_RULE_NEEDS_EXPLICIT_UPDATE: "The global rules have a new version. Click Update.",
    LANGUAGE_SAVE_FAILED: "The interface language wasn't saved. Try again later.",
  },
  /** 按码的英文提示（ADR-018 第 3 节，T-1236 填写）。 */
  code: {} as ErrorTexts,
};
