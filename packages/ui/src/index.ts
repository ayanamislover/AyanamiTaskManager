export { AyanamiTaskManager } from "./app.js";
// ADR-018：renderer 在最外层挂语言 Provider，窗口按钮与应用本体共用同一份语言状态。
export { LanguageProvider, useT } from "./i18n/index.js";
export type { LanguageBridge, LanguageState } from "./i18n/index.js";
