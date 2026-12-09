import { describe, expect, it } from "vitest";
import { catalogs } from "../src/i18n/index.js";
import { UI_ONLY_ERROR_CODES } from "../src/i18n/error-codes.js";
import { CJK, read, scanFiles } from "./i18n-guard.js";
import { samples } from "./i18n-samples/index.js";

// ADR-018 第 5 节「中英目录一致」：主要靠类型（en 标注为 Messages<typeof zh>、样例表是 SamplesOf<…>），
// 这里在运行时再比一遍，防 `as any` 与类型断言绕过。`errors.code` 归 T-1236（中文为空、英文逐步补齐），不比 key 树。

type Node = string | ((...args: never[]) => string) | { [key: string]: Node | undefined };
type Leaf = { path: string; zh: unknown; en: unknown; sample: unknown };

const EXCLUDED = new Set(["errors.code"]);

function leaves(zh: unknown, en: unknown, sample: unknown, path: string, out: Leaf[]): void {
  if (EXCLUDED.has(path)) return;
  if (typeof zh === "object" && zh !== null) {
    const zhKeys = Object.keys(zh).sort();
    const enKeys = typeof en === "object" && en !== null ? Object.keys(en).sort() : [];
    expect(enKeys, `keys of ${path || "<root>"}`).toEqual(zhKeys);
    for (const key of zhKeys) {
      leaves(
        (zh as Record<string, unknown>)[key],
        (en as Record<string, unknown>)[key],
        typeof sample === "object" && sample !== null
          ? (sample as Record<string, unknown>)[key]
          : undefined,
        path ? `${path}.${key}` : key,
        out,
      );
    }
    return;
  }
  out.push({ path, zh, en, sample });
}

function render(leaf: Leaf, value: unknown): string[] {
  if (typeof value === "string") return [value];
  if (typeof value !== "function") return [];
  const sets = (leaf.sample ?? []) as unknown[][];
  return sets.map((args) => (value as (...a: unknown[]) => unknown)(...args) as string);
}

const all: Leaf[] = [];
leaves(catalogs["zh-CN"] as Node, catalogs.en as Node, samples, "", all);

describe("中英目录一致", () => {
  it("两边 key 树完全相同（errors.code 除外），条目同为字符串或同为函数", () => {
    expect(all.length).toBeGreaterThan(40);
    for (const leaf of all) {
      expect(typeof leaf.en, leaf.path).toBe(typeof leaf.zh);
      expect(["string", "function"], leaf.path).toContain(typeof leaf.zh);
    }
  });

  it("每个函数条目至少一组样例参数", () => {
    const missing = all
      .filter((leaf) => typeof leaf.zh === "function")
      .filter((leaf) => !Array.isArray(leaf.sample) || leaf.sample.length === 0)
      .map((leaf) => leaf.path);
    expect(missing).toEqual([]);
  });

  it("英文条目（函数按每组样例各调一次）非空、不含中文；中文条目非空", () => {
    const problems: string[] = [];
    for (const leaf of all) {
      for (const text of render(leaf, leaf.en)) {
        if (!text.trim()) problems.push(`${leaf.path}: empty English`);
        if (CJK.test(text)) problems.push(`${leaf.path}: Chinese in English: ${text}`);
      }
      for (const text of render(leaf, leaf.zh)) {
        if (!text.trim()) problems.push(`${leaf.path}: empty Chinese`);
      }
    }
    expect(problems).toEqual([]);
  });

  it("界面自己写提示的码（errors.override）两种语言都有，且都是界面专有码或领域码", () => {
    const zh = Object.keys(catalogs["zh-CN"].errors.override).sort();
    expect(Object.keys(catalogs.en.errors.override).sort()).toEqual(zh);
    expect(zh).toContain("LANGUAGE_SAVE_FAILED");
    for (const code of UI_ONLY_ERROR_CODES.filter((c) => c.endsWith("_INVALID_JSON"))) {
      expect(zh, code).toContain(code);
    }
  });

  it.todo("界面专有码与界面可达的领域码在 errors.code 里都有英文条目（T-1236 填写目录后启用）");

  it("packages/ui/src 不读协议层的中文叫法：不导入 *_LABELS，不读 .ui.label / .labelByStatus", () => {
    const offenders: string[] = [];
    for (const file of scanFiles()) {
      if (!file.startsWith("packages/ui/src/")) continue;
      const source = read(file);
      if (/import[^;]*\b[A-Z][A-Z0-9_]*_LABELS\b[^;]*from/u.test(source)) {
        offenders.push(`${file}: imports *_LABELS`);
      }
      if (/\.ui\??\.label\b|\.labelByStatus\b/u.test(source)) {
        offenders.push(`${file}: reads an operation label`);
      }
    }
    expect(offenders).toEqual([]);
  });

  it("阳性对照：*_LABELS 导入与 .ui.label 读取的写法确实会被认出来", () => {
    expect(
      /import[^;]*\b[A-Z][A-Z0-9_]*_LABELS\b[^;]*from/u.test(
        'import { WORK_ITEM_STATUS_LABELS } from "@ayanami-task/protocol";',
      ),
    ).toBe(true);
    expect(/\.ui\??\.label\b|\.labelByStatus\b/u.test("definition.ui.label")).toBe(true);
    expect(/\.ui\??\.label\b|\.labelByStatus\b/u.test("definition.labelByStatus[s]")).toBe(true);
  });
});
