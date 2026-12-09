import { createElement, type ReactNode } from "react";
import type { Messages } from "../../src/i18n/types.js";

/**
 * 富文本目录契约的类型对照（ADR-018 第 1 节，评审 r1 P2-03），经根 tsconfig 做类型检查：
 * 中文声明 ReactNode 的条目两边都可以返回字符串或节点；中文声明 string 的条目英文不能返回节点；参数仍受约束。
 */
export const zh = {
  plain: (n: number) => `${n} 项`,
  rich: (cmd: string): ReactNode => ["运行 ", createElement("code", { key: "c" }, cmd)],
};

/** 中文直接返回元素（推断成 ReactElement，没写 ReactNode）：英文照样可以只给字符串。 */
export const zhInferred = { rich: (cmd: string) => createElement("code", null, cmd) };
export const richInferred: Messages<typeof zhInferred> = { rich: (cmd) => `Run ${cmd}` };

export const richString: Messages<typeof zh> = {
  plain: (n) => `${n} items`,
  rich: (cmd) => `Run ${cmd}`,
};

export const richNode: Messages<typeof zh> = {
  plain: (n) => `${n} items`,
  rich: (cmd) => ["Run ", createElement("code", { key: "c" }, cmd)],
};

export const plainRejectsNode: Messages<typeof zh> = {
  // @ts-expect-error 中文是纯字符串的条目，英文也只能返回字符串（调用处要放进 aria-label）。
  plain: (n) => createElement("b", null, n),
  rich: (cmd) => cmd,
};

export const argumentsStillChecked: Messages<typeof zh> = {
  plain: (n) => `${n} items`,
  // @ts-expect-error 参数类型仍受中文目录约束。
  rich: (cmd: number) => `Run ${cmd}`,
};

/** 调用处：纯条目是 string，富文本条目是 ReactNode。 */
export const label: string = richNode.plain(1);
export const content: ReactNode = richNode.rich("atm doctor");
