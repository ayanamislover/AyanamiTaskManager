import type { Lang, LanguagePreference, LanguageState } from "./types.js";

/**
 * 宿主桥里与语言有关的部分（ADR-018 第 2 节）。按形状定义，`i18n/` 不导入 `contracts.ts`。
 * `language` 是宿主注入脚本里带的首帧语言：页面脚本运行之前就有，不会先闪一屏错的语言。
 */
export type LanguageBridge = {
  readonly language?: LanguageState;
  getLanguage?: () => Promise<LanguageState>;
  setLanguage?: (preference: LanguagePreference) => Promise<LanguageState>;
  /** 首次升级提示：用户点了关闭或切换语言之后才调，挂载不调。 */
  ackLanguageNotice?: () => Promise<LanguageState>;
  onLanguageChange?: (listener: (state: LanguageState) => void) => () => void;
};

export const BROWSER_LANGUAGE_KEY = "atm.language";

export function isLang(value: unknown): value is Lang {
  return value === "zh-CN" || value === "en";
}

export function isPreference(value: unknown): value is LanguagePreference {
  return value === "system" || isLang(value);
}

/** 系统或浏览器给的标签 → 生效语言：主语言是 `zh` 的一律简体中文，其余英文（与宿主同一规则）。 */
export function langForTag(tag: string | null | undefined): Lang {
  const primary = (tag ?? "").split(/[-_]/u)[0]?.toLowerCase();
  return primary === "zh" ? "zh-CN" : "en";
}

/** 读宿主注入的首帧语言；字段不合格就当没有。 */
export function injectedState(bridge: LanguageBridge | undefined): LanguageState | null {
  const state = bridge?.language;
  if (!state || !isLang(state.resolved) || !isPreference(state.preference)) return null;
  return state;
}

function storedPreference(): LanguagePreference | null {
  try {
    const value = window.localStorage.getItem(BROWSER_LANGUAGE_KEY);
    return isPreference(value) ? value : null;
  } catch {
    return null;
  }
}

/**
 * 没有宿主桥的浏览器模式（vite dev server、e2e、README 截图）：`?lang=` → 本地存储 → `navigator.language`。
 * 只有这条路径读 `navigator.language`：生产里它只反映 Windows 显示语言（wry 建环境时固定的），反映不了应用内的切换。
 */
export function browserState(): LanguageState {
  if (typeof window === "undefined") {
    return { preference: "system", resolved: "zh-CN", source: "browser" };
  }
  const query = new URLSearchParams(window.location.search).get("lang");
  if (isLang(query)) return { preference: query, resolved: query, source: "browser" };
  const preference = storedPreference() ?? "system";
  const resolved = preference === "system" ? langForTag(window.navigator.language) : preference;
  return { preference, resolved, source: "browser" };
}

export function saveBrowserPreference(preference: LanguagePreference): LanguageState {
  try {
    window.localStorage.setItem(BROWSER_LANGUAGE_KEY, preference);
  } catch {
    // 本地存储不可用时只在这个窗口里生效。
  }
  const resolved = preference === "system" ? langForTag(window.navigator.language) : preference;
  return { preference, resolved, source: "browser" };
}
