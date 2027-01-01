import type { Lang } from "./types.js";

/**
 * 不翻译、原样显示的文字（ADR-018 第 5 节）：语言的本名与专名。
 * 可见位置的裸字面量检查豁免这个文件，确需原样显示的专名一律放这里，不在守卫里逐条豁免。
 */
export const LANGUAGE_NAMES: Record<Lang, string> = {
  "zh-CN": "简体中文",
  en: "English",
};

export const PRODUCT_NAME = "AyanamiTaskManager";

/** Agent 客户端的产品名。 */
export const AGENT_CLIENT_NAMES = {
  CODEX: "Codex",
  CLAUDE: "Claude Desktop",
  CLAUDE_CODE: "Claude Code",
  KIMI_CODE: "Kimi Code",
  GROK_BUILD: "Grok Build",
} as const;
