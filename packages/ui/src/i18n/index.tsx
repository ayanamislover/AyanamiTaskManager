import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { zhCN, type Catalog } from "./catalog.js";
import { en } from "./en/index.js";
import { errorText } from "./errors.js";
import { createFormat, type Format } from "./format.js";
import {
  browserState,
  injectedState,
  saveBrowserPreference,
  type LanguageBridge,
} from "./language.js";
import type { Lang, LanguagePreference, LanguageState } from "./types.js";

export type { Catalog } from "./catalog.js";
export type { Format } from "./format.js";
export type { LanguageBridge } from "./language.js";
export type * from "./types.js";
export { AGENT_CLIENT_NAMES, LANGUAGE_NAMES, PRODUCT_NAME } from "./fixed.js";
export { errorInfo, issuesOf, type ErrorInfo } from "./errors.js";
export { plural } from "./plural.js";

export const catalogs: Record<Lang, Catalog> = { "zh-CN": zhCN, en };

/** 一种语言下界面要用的全部：目录、格式化与错误渲染。非组件代码显式接收它，不读全局的「当前目录」。 */
export type I18n = {
  lang: Lang;
  t: Catalog;
  format: Format;
  errorText: (error: unknown) => string;
};

const cache = new Map<Lang, I18n>();

export function i18nFor(lang: Lang): I18n {
  let value = cache.get(lang);
  if (!value) {
    const t = catalogs[lang];
    value = {
      lang,
      t,
      format: createFormat(lang, t),
      errorText: (error) => errorText(error, lang, t),
    };
    cache.set(lang, value);
  }
  return value;
}

/** 没包 Provider 时（单元测试）的默认值：中文。 */
export const defaultI18n: I18n = i18nFor("zh-CN");

type I18nContextValue = I18n & {
  state: LanguageState;
  setPreference: (preference: LanguagePreference) => Promise<void>;
  ackNotice: () => Promise<void>;
};

const I18nContext = createContext<I18nContextValue>({
  ...defaultI18n,
  state: { preference: "system", resolved: "zh-CN", source: "browser" },
  setPreference: async () => undefined,
  ackNotice: async () => undefined,
});

/**
 * 语言的唯一来源（ADR-018 第 2 节）。放在 renderer 的最外层，包住窗口按钮与应用本体：
 * 切换后整棵树重渲染，即刻生效，不重载页面；同时更新 `document.documentElement.lang`。
 */
export function LanguageProvider({
  bridge,
  children,
}: {
  bridge?: LanguageBridge;
  children: ReactNode;
}) {
  const [state, setState] = useState<LanguageState>(
    () => injectedState(bridge) ?? (bridge?.getLanguage ? defaultState() : browserState()),
  );
  useEffect(() => {
    document.documentElement.lang = state.resolved;
  }, [state.resolved]);
  useEffect(() => {
    if (!bridge?.getLanguage) return;
    let alive = true;
    void bridge.getLanguage().then(
      (next) => alive && setState(next),
      () => undefined,
    );
    const unsubscribe = bridge.onLanguageChange?.((next) => alive && setState(next));
    return () => {
      alive = false;
      unsubscribe?.();
    };
  }, [bridge]);
  const value = useMemo<I18nContextValue>(
    () => ({
      ...i18nFor(state.resolved),
      state,
      setPreference: async (preference) => {
        setState(
          bridge?.setLanguage
            ? await bridge.setLanguage(preference)
            : saveBrowserPreference(preference),
        );
      },
      ackNotice: async () => {
        if (bridge?.ackLanguageNotice) setState(await bridge.ackLanguageNotice());
        else setState((current) => ({ ...current, notice: "done" }));
      },
    }),
    [state, bridge],
  );
  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

function defaultState(): LanguageState {
  return { preference: "system", resolved: "zh-CN", source: "system" };
}

export function useI18n(): I18nContextValue {
  return useContext(I18nContext);
}

export function useT(): Catalog {
  return useContext(I18nContext).t;
}

export function useFormat(): Format {
  return useContext(I18nContext).format;
}
