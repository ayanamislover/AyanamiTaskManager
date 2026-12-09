import { createElement } from "react";
import { describe, expect, it } from "vitest";
import { catalogs } from "../src/i18n/index.js";
import { UI_ONLY_ERROR_CODES } from "../src/i18n/error-codes.js";
import { catalogProblems } from "./i18n-catalog-check.js";
import { read, scanFiles } from "./i18n-guard.js";
import { samples } from "./i18n-samples/index.js";
import { codesWithoutEnglish, type ErrorCatalog } from "./error-catalog-check.js";

// ADR-018 第 5 节「中英目录一致」：主要靠类型（en 标注为 Messages<typeof zh>、样例表是 SamplesOf<…>），
// 这里在运行时再比一遍，防 `as any` 与类型断言绕过。`errors.code` 中文为空、英文按码给出，不比 key 树（另有覆盖守卫）。
// 富文本条目（函数返回 ReactNode）按渲染结果检查，见 i18n-catalog-check.ts。

const real = catalogProblems(catalogs["zh-CN"], catalogs.en, samples, new Set(["errors.code"]));

describe("中英目录一致", () => {
  it("真实目录：key 树相同、同为字符串或函数、每个函数有样例、英文非空无中文、中文非空", () => {
    expect(real.leaves).toBeGreaterThan(40);
    expect(real.problems).toEqual([]);
  });

  it("阳性对照：缺 key、多 key、类型不一、缺样例、空译文、英文混中文各自报出", () => {
    const zh = { a: "甲", b: "乙", f: (n: number) => `${n} 项`, g: (n: number) => `${n} 个` };
    const check = (en: unknown, sample: unknown = { f: [[1]], g: [[2]] }) =>
      catalogProblems(zh, en, sample).problems.join("\n");
    const good = { a: "A", b: "B", f: (n: number) => `${n} items`, g: (n: number) => `${n} pcs` };
    expect(check(good)).toBe("");
    expect(check({ ...good, b: undefined })).toContain("b: English entry is an undefined");
    const withoutB: Record<string, unknown> = { ...good };
    delete withoutB.b;
    expect(check(withoutB)).toContain("b: missing in English");
    expect(check({ ...good, extra: "x" })).toContain("extra: only in English");
    expect(check({ ...good, a: () => "A" })).toContain("a: text in Chinese, function in English");
    expect(check(good, { f: [[1]] })).toContain("g: no sample arguments");
    expect(check({ ...good, a: " " })).toContain("a: empty English");
    expect(check({ ...good, f: () => "项目" })).toContain("f: Chinese in English");
    expect(catalogProblems({ ...zh, a: "" }, good, { f: [[1]], g: [[2]] }).problems).toContain(
      "a: empty Chinese",
    );
  });

  it("评审 r2 R2-P2-02：非函数叶子两边都必须是字符串；函数返回不可渲染或非文字的值报错", () => {
    const zh = { a: "甲", f: () => "乙" };
    const sample = { f: [[]] };
    const problems = (en: unknown, zhCatalog: unknown = zh) =>
      catalogProblems(zhCatalog, en, sample).problems.join("\n");
    expect(problems({ a: "A", f: () => "B" })).toBe("");
    expect(problems({ a: {}, f: () => "B" })).toContain(
      "a: English entry is an object, not a string",
    );
    expect(problems({ a: 42, f: () => "B" })).toContain(
      "a: English entry is a number, not a string",
    );
    expect(problems({ a: null, f: () => "B" })).toContain("a: English entry is null");
    expect(problems({ a: createElement("b", null, "A"), f: () => "B" })).toContain(
      "a: English entry is a React element",
    );
    expect(problems({ a: "A", f: () => "B" }, { a: 7, f: () => "乙" })).toContain(
      "a: Chinese entry is a number",
    );
    for (const value of [{}, 42, true, null, undefined]) {
      expect(problems({ a: "A", f: () => value }), String(value)).toContain(
        "f: English output is not renderable",
      );
    }
    expect(problems({ a: "A", f: () => [createElement("b", { key: "k" }, {})] })).toContain(
      "f: English output is not renderable",
    );
  });

  it("评审 r1 P2-03：富文本条目——中英文各自可以返回字符串或 ReactNode，按渲染结果检查", () => {
    const code = (text: string) => createElement("code", null, text);
    const zh = { hint: (cmd: string) => ["运行 ", code(cmd), " 后重启"] };
    const sample = { hint: [["atm doctor"]] };
    // 中文富文本、英文字符串；中文字符串、英文富文本：都合法。
    expect(
      catalogProblems(zh, { hint: (cmd: string) => `Run ${cmd}, then restart` }, sample).problems,
    ).toEqual([]);
    expect(
      catalogProblems(
        { hint: (cmd: string) => `运行 ${cmd} 后重启` },
        { hint: (cmd: string) => ["Run ", code(cmd), ", then restart"] },
        sample,
      ).problems,
    ).toEqual([]);
    // 富文本里混进中文译文（文字或属性）、富文本渲染出来是空的，都报。
    expect(
      catalogProblems(zh, { hint: (cmd: string) => ["运行 ", code(cmd)] }, sample).problems.join(),
    ).toContain("Chinese in English");
    expect(
      catalogProblems(
        zh,
        { hint: (cmd: string) => createElement("abbr", { title: "命令" }, cmd) },
        sample,
      ).problems.join(),
    ).toContain("Chinese in English");
    expect(
      catalogProblems(zh, { hint: () => createElement("span", null) }, sample).problems.join(),
    ).toContain("empty English");
    expect(
      catalogProblems({ hint: () => createElement("span", null, " ") }, zh, sample).problems.join(),
    ).toContain("empty Chinese");
  });

  it("界面自己写提示的码（errors.override）两种语言都有，且都是界面专有码或领域码", () => {
    const zh = Object.keys(catalogs["zh-CN"].errors.override).sort();
    expect(Object.keys(catalogs.en.errors.override).sort()).toEqual(zh);
    expect(zh).toContain("LANGUAGE_SAVE_FAILED");
    for (const code of UI_ONLY_ERROR_CODES.filter((c) => c.endsWith("_INVALID_JSON"))) {
      expect(zh, code).toContain(code);
    }
  });

  it("Rust 目录的每个码与每个界面专有码在 errors.code（或 errors.override）里都有英文条目", () => {
    // 逐个渲染与阳性对照见 error-catalog.test.ts。
    expect(codesWithoutEnglish(catalogs.en.errors as unknown as ErrorCatalog)).toEqual([]);
    // 界面自己写提示的码两种语言都有（中文界面对其余码显示服务端原文）。
    for (const code of Object.keys(catalogs.en.errors.override)) {
      expect(catalogs["zh-CN"].errors.override, code).toHaveProperty(code);
    }
  });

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
