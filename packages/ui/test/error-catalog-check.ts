import type { ErrorInfo, ErrorText } from "../src/i18n/error-info.js";
import { DOMAIN_ERROR_CODES, UI_ONLY_ERROR_CODES } from "../src/i18n/error-codes.js";

/**
 * `errors.code` 的守卫（ADR-018 第 5 节「界面专有码与界面可达的码在 t.errors.code 里都有英文条目」）。
 * 范围取全部：Rust 目录的每个码与每个界面专有码。界面自己写提示的码（`errors.override`）两种语言都取目录，
 * 算作已有英文。更新状态码归设置页（T-1234 第 5 批），不在这里。
 */
export type ErrorCatalog = {
  override: Record<string, string>;
  code: Partial<Record<string, ErrorText>>;
};

export const COVERED_CODES: readonly string[] = [...DOMAIN_ERROR_CODES, ...UI_ONLY_ERROR_CODES];

export function codesWithoutEnglish(en: ErrorCatalog): string[] {
  return COVERED_CODES.filter((code) => !en.code[code] && !en.override[code]);
}

const CJK = /[\p{Script=Han}\u3000-\u303F\uFF01-\uFF5E]/u;

function info(code: string, extra: Partial<ErrorInfo> = {}): ErrorInfo {
  return { code, message: "服务端的中文原文", reason: null, details: null, ...extra };
}

/** 每个码的样例：不带任何附加信息的一份，加上按码分派的各个分支。 */
export function samplesFor(code: string, reasons: readonly string[]): ErrorInfo[] {
  const out = [info(code)];
  for (const reason of reasons) {
    out.push(info(code, { reason, details: { field: "title" } }));
  }
  const branch: Record<string, Record<string, unknown>[]> = {
    INVALID_ARGUMENT: [
      { issues: [{ path: "items[0].title", problem: "missing" }] },
      { problems: [{ path: "priority", problem: "enum" }] },
      { problems: [{ path: "x", problem: "never_heard_of_it" }] },
      { field: "name" },
    ],
    NOT_FOUND: ["KNOWLEDGE", "QUICK_TASK", "SAVED_VIEW", "WORK_ITEM", "SOMETHING_ELSE"].map(
      (entity) => ({ entity }),
    ),
    PROJECT_LIFECYCLE_CONFLICT: [{ lifecycle: "ARCHIVED" }, { lifecycle: "TRASHED" }],
    PROJECT_DB_UNAVAILABLE: [{ lifecycle: "TRASHED" }],
    PROJECT_CODE_CONFLICT: [{ code: "ATM", suggestedCode: "ATM-2" }],
    BACKUP_MANIFEST_MISMATCH: [{ reason: "SCHEMA" }],
    SETTING_KEY_INVALID: [{ reason: "DEDICATED_CAPABILITY" }, { reason: "NOT_WRITABLE" }],
    INVALID_RESPONSE: [
      "DRAIN_LIMIT_REACHED",
      "INVALID_PAGE",
      "MISSING_NEXT_CURSOR",
      "REPEATED_CURSOR",
      "INVALID_DRAIN_LIMIT",
    ].map((reason) => ({ reason })),
  };
  branch.VALIDATION_ERROR = branch.INVALID_ARGUMENT!;
  for (const details of branch[code] ?? []) out.push(info(code, { details }));
  if (code === "DISPATCH_UNAVAILABLE" || code === "SYNC_UNAVAILABLE") {
    for (const reason of ["STARTING", "CLOSING", "START_FAILED", "NOT_ENABLED"]) {
      out.push(info(code, { reason }));
    }
  }
  return out;
}

/** 每个英文条目对每份样例：返回非空字符串，不含中文（也就不会把服务端的中文 message 漏出来）。 */
export function renderProblems(en: ErrorCatalog, reasons: readonly string[]): string[] {
  const problems: string[] = [];
  for (const [code, text] of Object.entries(en.code)) {
    if (!text) continue;
    for (const sample of samplesFor(code, reasons)) {
      const label = `${code}${sample.reason ? `.${sample.reason}` : ""} ${JSON.stringify(sample.details)}`;
      const out: unknown = text(sample);
      if (typeof out !== "string" || !out.trim()) problems.push(`${label}: empty or not text`);
      else if (CJK.test(out)) problems.push(`${label}: Chinese in English (${out})`);
    }
  }
  return problems;
}
