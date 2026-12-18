import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { AyanamiClientError } from "@ayanami-task/client";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ErrorState, pagingDiagnostic } from "../src/components/async-state.js";
import { catalogs, i18nFor, LanguageProvider } from "../src/i18n/index.js";
import { reasonTexts } from "../src/i18n/en/errors.js";
import type { ErrorInfo } from "../src/i18n/error-info.js";
import { codesWithoutEnglish, renderProblems, type ErrorCatalog } from "./error-catalog-check.js";

// ADR-018 第 3、5 节：`errors` 命名空间的内容（T-1236）。按码的英文条目在中文目录里为空，
// 不进目录一致检查的样例表，这里按码逐个给样例（含子码、details 分派的每个分支）渲染一遍。

const zh = catalogs["zh-CN"].errors;
const en = catalogs.en.errors;
const real = en as unknown as ErrorCatalog;
const reasons = Object.keys(reasonTexts);

function info(code: string, extra: Partial<ErrorInfo> = {}): ErrorInfo {
  return { code, message: "原文", reason: null, details: null, ...extra };
}

describe("错误目录", () => {
  it("每个英文条目对每份样例都给出非空、不含中文的文字", () => {
    expect(Object.keys(en.code).length).toBeGreaterThan(130);
    expect(renderProblems(real, reasons)).toEqual([]);
  });

  it("阳性对照：条目返回中文或空串都报出来", () => {
    const bad: ErrorCatalog = {
      override: {},
      code: { STORE_BUSY: () => "库忙", VERSION_CONFLICT: () => " " },
    };
    const problems = renderProblems(bad, []).join("\n");
    expect(problems).toContain("STORE_BUSY");
    expect(problems).toContain("Chinese in English");
    expect(problems).toContain("VERSION_CONFLICT null: empty or not text");
  });

  it("每个子码都真的被认出来，不落到通用说法", () => {
    for (const reason of reasons) {
      const entry = reasonTexts[reason]!;
      const expected = typeof entry === "string" ? entry : entry("title");
      const sample = info("INVALID_ARGUMENT", { reason, details: { field: "title" } });
      expect(en.code.INVALID_ARGUMENT!(sample), reason).toBe(expected);
      expect(en.code.VALIDATION_ERROR!(sample), reason).toBe(expected);
    }
    const plain = en.code.PROJECT_LIFECYCLE_CONFLICT!(info("PROJECT_LIFECYCLE_CONFLICT"));
    expect(
      en.code.PROJECT_LIFECYCLE_CONFLICT!(
        info("PROJECT_LIFECYCLE_CONFLICT", { reason: "PURGE_NOT_IN_TRASH" }),
      ),
    ).not.toBe(plain);
  });

  it("分页坏应答（INVALID_RESPONSE + 分页子码）英文只说一句白话，子码与计数进诊断区", () => {
    const fallback = en.code.INVALID_RESPONSE!(info("INVALID_RESPONSE"));
    const reasons = [
      "DRAIN_LIMIT_REACHED",
      "INVALID_PAGE",
      "MISSING_NEXT_CURSOR",
      "REPEATED_CURSOR",
      "INVALID_DRAIN_LIMIT",
    ];
    const texts = reasons.map((reason) =>
      en.code.INVALID_RESPONSE!(info("INVALID_RESPONSE", { details: { reason } })),
    );
    expect(new Set(texts)).toEqual(new Set(["The list couldn't be loaded completely. Try again."]));
    expect(texts[0]).not.toBe(fallback);
    const drained = new AyanamiClientError({
      code: "INVALID_RESPONSE",
      message: "分页读取达到安全上限，请使用 resume cursor 继续",
      status: 502,
      details: { reason: "DRAIN_LIMIT_REACHED", pageCount: 200, resumeCursor: "c-9", extra: null },
    });
    expect(pagingDiagnostic(drained)).toBe(
      "DRAIN_LIMIT_REACHED · pageCount=200 · resumeCursor=c-9",
    );
    expect(pagingDiagnostic(new Error("x"))).toBeNull();
    expect(
      pagingDiagnostic(
        new AyanamiClientError({
          code: "INVALID_RESPONSE",
          message: "坏",
          status: 502,
          details: { reason: "NON_JSON_RESPONSE" },
        }),
      ),
    ).toBeNull();
    const render = (lang: "zh-CN" | "en") =>
      renderToStaticMarkup(
        createElement(
          LanguageProvider,
          { bridge: { language: { preference: lang, resolved: lang, source: "preference" } } },
          createElement(ErrorState, { error: drained }),
        ),
      );
    expect(render("en")).toContain("The list couldn&#x27;t be loaded completely. Try again.");
    expect(render("en")).toContain('data-diagnostic=""');
    expect(render("en")).toContain("DRAIN_LIMIT_REACHED · pageCount=200");
    // 中文的原话本身就是技术说明，不再另起诊断区。
    expect(render("zh-CN")).toContain("分页读取达到安全上限");
    expect(render("zh-CN")).not.toContain("data-diagnostic");
  });

  it("FIELD_* 子码按界面上的字段叫法说出是哪一项，表里没有的照原样", () => {
    const text = (reason: string, path: string) =>
      en.code.INVALID_ARGUMENT!(
        info("INVALID_ARGUMENT", { reason, details: { issues: [{ path, problem: "missing" }] } }),
      );
    expect(text("FIELD_REQUIRED", "summary")).toBe("Missing value: Summary");
    expect(text("FIELD_TOO_LONG", "body_markdown")).toBe("Too long: Markdown body");
    expect(text("FIELD_TOO_MANY", "source_refs")).toBe("Too many items: Sources");
    expect(text("FIELD_REQUIRED", "expected_revision_id")).toBe(
      "Missing value: expected_revision_id",
    );
  });

  it("功能不可用按子码区分", () => {
    const dispatch = ["STARTING", "CLOSING", "START_FAILED", "NOT_ENABLED", null].map((reason) =>
      en.code.DISPATCH_UNAVAILABLE!(info("DISPATCH_UNAVAILABLE", { reason })),
    );
    expect(new Set(dispatch).size).toBe(5);
  });

  it("电脑同步的密钥错误（顶层码，没有子码）英文命中专门的说法（评审 sync-tail R2-6）", () => {
    for (const code of [
      "SECRET_STORE_UNREADABLE",
      "SECRET_STORE_UNAVAILABLE",
      "SECRET_STORE_WRITE_FAILED",
      "DPAPI_FAILED",
    ]) {
      // ui-bridge `desk()` → `error_reply(409, code, message, false, None)`：只有顶层码。
      // 客户端不认识的码落成 INVALID_RESPONSE，原码在 rawCode（`packages/client/src/http.ts`）。
      const error = new AyanamiClientError({
        code: "INVALID_RESPONSE",
        rawCode: code,
        message: "宿主的中文",
        status: 409,
      });
      expect(i18nFor("en").errorText(error), code).toBe(reasonTexts[code]);
    }
  });

  it("连不上服务：中文显示客户端的说法，英文按 NETWORK_ERROR", () => {
    const error = new AyanamiClientError({
      code: "INVALID_RESPONSE",
      rawCode: "NETWORK_ERROR",
      message: "无法连接 ATM 服务，请确认 ATM 正在运行后再试",
      status: 0,
    });
    expect(i18nFor("zh-CN").errorText(error)).toBe(error.message);
    expect(i18nFor("en").errorText(error)).toBe(en.code.NETWORK_ERROR!(info("NETWORK_ERROR")));
  });

  it("导入警告的中文与服务端原文逐字相同（Agent HTTP 的向量里录下的）", () => {
    const vectors = JSON.parse(
      readFileSync(
        join(
          process.cwd(),
          "apps/desktop/native/http/tests/data/agent-import-preview-vectors.json",
        ),
        "utf8",
      ),
    ) as { body: string }[];
    const warnings = vectors.flatMap(
      (v) => (JSON.parse(v.body) as { warnings: string[] }).warnings,
    );
    expect(warnings.length).toBeGreaterThanOrEqual(2);
    expect([...warnings].sort()).toEqual(Object.values(zh.importWarning).sort());
  });

  it("界面自己写提示的码：两种语言都取目录", () => {
    for (const code of ["SOURCE_CONFLICT", "SOURCE_CHOICE_RUNNING", "ATM_BRIDGE_FAILED"] as const) {
      const error = Object.assign(new Error("宿主的中文"), { code });
      expect(i18nFor("zh-CN").errorText(error)).toBe(zh.override[code]);
      expect(i18nFor("en").errorText(error)).toBe(en.override[code]);
    }
    // 宿主桥兜底时 message 就是码本身。
    expect(i18nFor("en").errorText(new Error("ATM_BRIDGE_FAILED"))).toBe(
      en.override.ATM_BRIDGE_FAILED,
    );
  });

  it("阳性对照：覆盖守卫认得出缺的码", () => {
    expect(codesWithoutEnglish(real)).toEqual([]);
    const code = { ...real.code };
    delete code.STORE_BUSY;
    const override = { ...real.override };
    delete override.SOURCE_CONFLICT;
    expect(codesWithoutEnglish({ code, override }).sort()).toEqual([
      "SOURCE_CONFLICT",
      "STORE_BUSY",
    ]);
  });
});
