/** 生效语言（ADR-018）：界面目录与 `document.lang` 用同一套标签。 */
export type Lang = "zh-CN" | "en";
/** 用户的偏好：跟随系统，或固定一种语言。 */
export type LanguagePreference = Lang | "system";
/** 生效语言从哪里来：`env` 表示被 `ATM_LANG` 钉住，设置里的选择不改变生效语言。 */
export type LanguageSource = "env" | "preference" | "system" | "browser";
/** 首次升级提示的持久记录（宿主 `N\preferences.json` 的 `languageNotice`）。 */
export type LanguageNotice = "undecided" | "pending" | "none" | "done";

export type LanguageState = {
  preference: LanguagePreference;
  resolved: Lang;
  source: LanguageSource;
  notice?: LanguageNotice;
};

/**
 * 由中文目录推出英文目录的类型：字符串条目是 `string`，函数条目保留参数与返回类型，对象递归。
 * 英文少一个 key、多一个 key、参数不对都是编译错误。
 */
export type Messages<T> = { [K in keyof T]: Entry<T[K]> };

/** 按成员分配：可选条目（`Partial<Record<…>>`）的 `undefined` 原样保留。 */
type Entry<V> = V extends (...args: infer A) => infer R
  ? (...args: A) => R
  : V extends string
    ? string
    : V extends undefined
      ? undefined
      : Messages<V>;

type HasFunction<T> = T extends (...args: never[]) => unknown
  ? true
  : T extends string
    ? false
    : true extends { [K in keyof T]: HasFunction<T[K]> }[keyof T]
      ? true
      : false;

/**
 * 每个函数条目至少一组样例参数（目录一致检查用它们把每个函数调一遍）。没有函数的对象不出现。
 * 带分支的条目（复数、按原因分派）要给出覆盖每个分支的多组参数——这一点靠评审。
 */
export type SamplesOf<T> = {
  [K in keyof T as HasFunction<T[K]> extends true ? K : never]: T[K] extends (
    ...args: infer A
  ) => unknown
    ? readonly [A, ...A[]]
    : SamplesOf<T[K]>;
};
