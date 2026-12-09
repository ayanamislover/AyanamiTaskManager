/**
 * 按界面文字定位的脚本从这里取文字（ADR-018 第 6 节）：与界面同一份目录，脚本的语言（`--lang`，默认中文）
 * 与拉起宿主时写进 `ATM_LANG` 的是同一个值，所以同一段导航代码两种语言都能跑。
 */
import type { Catalog } from "../packages/ui/src/i18n/catalog.js";
import { en } from "../packages/ui/src/i18n/en/index.js";
import { zhCN } from "../packages/ui/src/i18n/zh-CN/index.js";
import { languageArg, type ScriptLanguage } from "./language-env.js";

export type { Catalog };

export function uiCatalog(language: ScriptLanguage = languageArg()): Catalog {
  return language === "en" ? en : zhCN;
}

/** 把目录里的文字放进正则（`getByRole({ name: /^…/ })` 这类按前缀找的定位）。 */
export function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
}
