import { Fragment, createElement, isValidElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { CJK } from "./i18n-guard.js";

/**
 * 中英目录一致的运行时检查（ADR-018 第 5 节），抽成纯函数给真实目录与阳性对照共用。
 *
 * 函数条目的返回值可以是字符串，也可以是富文本（`ReactNode`，评审 r1 P2-03）：富文本用
 * `renderToStaticMarkup` 渲染，取标签之间的文字判断非空，整段标记（含 `title` / `aria-label` 等属性）
 * 判断英文里有没有中文。
 */

type Leaf = { path: string; zh: unknown; en: unknown; sample: unknown };

function leaves(
  zh: unknown,
  en: unknown,
  sample: unknown,
  path: string,
  excluded: ReadonlySet<string>,
  out: Leaf[],
  problems: string[],
): void {
  if (excluded.has(path)) return;
  if (typeof zh === "object" && zh !== null && !isValidElement(zh)) {
    const zhKeys = Object.keys(zh).sort();
    const enKeys =
      typeof en === "object" && en !== null && !isValidElement(en) ? Object.keys(en).sort() : [];
    const missing = zhKeys.filter((key) => !enKeys.includes(key));
    const extra = enKeys.filter((key) => !zhKeys.includes(key));
    for (const key of missing) problems.push(`${path ? `${path}.` : ""}${key}: missing in English`);
    for (const key of extra) problems.push(`${path ? `${path}.` : ""}${key}: only in English`);
    for (const key of zhKeys.filter((k) => enKeys.includes(k))) {
      leaves(
        (zh as Record<string, unknown>)[key],
        (en as Record<string, unknown>)[key],
        typeof sample === "object" && sample !== null
          ? (sample as Record<string, unknown>)[key]
          : undefined,
        path ? `${path}.${key}` : key,
        excluded,
        out,
        problems,
      );
    }
    return;
  }
  out.push({ path, zh, en, sample });
}

/** 一个条目的一次输出：纯文字与整段标记。字符串两者相同。 */
type Output = { text: string; markup: string };

export function outputOf(value: unknown): Output | null {
  if (typeof value === "string") return { text: value, markup: value };
  // 函数条目只许返回字符串或富文本（元素、元素数组）：数字、布尔、null、普通对象都不是目录内容
  // （评审 r2 R2-P2-02：不能让它们以「渲染出空」或「数字算非空」的方式混过去）。
  if (!isValidElement(value) && !Array.isArray(value)) return null;
  try {
    const markup = renderToStaticMarkup(createElement(Fragment, null, value as never));
    const text = markup
      .replace(/<[^>]*>/gu, "")
      .replace(/&nbsp;|&#160;/gu, " ")
      .replace(/&[a-z]+;|&#\d+;/gu, "x");
    return { text, markup };
  } catch {
    return null;
  }
}

function outputs(leaf: Leaf, value: unknown, problems: string[], side: string): Output[] {
  if (typeof value !== "function") {
    // 非函数的叶子只能是字符串；富文本只在函数的返回值里（类型 Messages 同一口径）。
    if (typeof value !== "string") {
      problems.push(`${leaf.path}: ${side} entry is ${describe(value)}, not a string`);
      return [];
    }
    return [{ text: value, markup: value }];
  }
  const sets = (leaf.sample ?? []) as unknown[][];
  return sets.flatMap((args) => {
    const out = outputOf((value as (...a: unknown[]) => unknown)(...args));
    if (!out) problems.push(`${leaf.path}: ${side} output is not renderable`);
    return out ? [out] : [];
  });
}

function describe(value: unknown): string {
  if (value === null) return "null";
  if (Array.isArray(value)) return "an array";
  if (isValidElement(value)) return "a React element";
  if (value === undefined) return "an undefined";
  return typeof value === "object" ? "an object" : `a ${typeof value}`;
}

export function catalogProblems(
  zh: unknown,
  en: unknown,
  samples: unknown,
  excluded: ReadonlySet<string> = new Set(),
): { problems: string[]; leaves: number } {
  const problems: string[] = [];
  const all: Leaf[] = [];
  leaves(zh, en, samples, "", excluded, all, problems);
  for (const leaf of all) {
    const zhKind = typeof leaf.zh === "function" ? "function" : "text";
    const enKind = typeof leaf.en === "function" ? "function" : "text";
    if (zhKind !== enKind) {
      problems.push(`${leaf.path}: ${zhKind} in Chinese, ${enKind} in English`);
      continue;
    }
    if (
      zhKind === "function" &&
      (!Array.isArray(leaf.sample) || (leaf.sample as unknown[]).length === 0)
    ) {
      problems.push(`${leaf.path}: no sample arguments`);
      continue;
    }
    for (const out of outputs(leaf, leaf.en, problems, "English")) {
      if (!out.text.trim()) problems.push(`${leaf.path}: empty English`);
      if (CJK.test(out.markup)) problems.push(`${leaf.path}: Chinese in English: ${out.markup}`);
    }
    for (const out of outputs(leaf, leaf.zh, problems, "Chinese")) {
      if (!out.text.trim()) problems.push(`${leaf.path}: empty Chinese`);
    }
  }
  return { problems, leaves: all.length };
}
