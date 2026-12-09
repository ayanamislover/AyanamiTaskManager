import type { ReactNode } from "react";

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
 * 由中文目录推出英文目录的类型：字符串条目是 `string`，函数条目保留参数，对象递归。
 * 英文少一个 key、多一个 key、参数不对都是编译错误。
 *
 * 函数条目的返回值（ADR-018 第 1 节，评审 r1 P2-03）：
 * - 中文函数声明返回 `string`：两边都返回字符串，调用处可以放进 `aria-label`、`title` 这类只收字符串的位置；
 * - 中文函数声明返回 `ReactNode`（富文本条目，例如句中嵌 `<code>`，文件用 `.tsx`）：两边各自可以返回
 *   字符串或 React 节点，调用处拿到 `ReactNode`。中文暂时只是纯文字也可以先把返回类型标成 `ReactNode`。
 */
export type Messages<T> = { [K in keyof T]: Entry<T[K]> };

/** 函数条目的返回类型：中文是纯字符串的仍是字符串，否则放宽成 `ReactNode`。 */
export type EntryResult<R> = [R] extends [string] ? string : ReactNode;

/** 按成员分配：可选条目（`Partial<Record<…>>`）的 `undefined` 原样保留。 */
type Entry<V> = V extends (...args: infer A) => infer R
  ? (...args: A) => EntryResult<R>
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
