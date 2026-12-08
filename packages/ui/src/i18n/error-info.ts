import type { DisplayErrorCode } from "./error-codes.js";

/**
 * 界面拿到的错误，按结构读出来（ADR-018 第 3 节）。不导入客户端的错误类：`i18n/` 是最底层，只认形状。
 * - `code`：服务端原样的码（客户端的 `rawCode`；宿主桥拒绝时 `Error` 上的 `code`）；
 * - `reason`：通用码的子码，只在界面信封里有（`error.reason`）；
 * - `details`：信封的 `details`。
 */
export type ErrorInfo = {
  code: string | null;
  message: string;
  reason: string | null;
  details: Record<string, unknown> | null;
};

export type ErrorText = (error: ErrorInfo) => string;
export type ErrorTexts = Partial<Record<DisplayErrorCode, ErrorText>>;

export type Issue = { path: string; problem: string | null };

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function text(value: unknown): string | null {
  return typeof value === "string" && value ? value : null;
}

export function errorInfo(error: unknown): ErrorInfo {
  const shape = record(error);
  const message =
    error instanceof Error ? error.message : (text(shape?.message) ?? String(error ?? ""));
  return {
    code: text(shape?.rawCode) ?? text(shape?.code),
    message,
    reason: text(shape?.reason),
    details: record(shape?.details),
  };
}

/**
 * 逐项问题的三种形状统一读：工具信封路径在 `details.issues`，`domain_reply` 路径在 `details.problems`，
 * `VALIDATION_ERROR` 只有 `details.field`。`ui-bridge` 的两种形状是 2.0 的兼容契约，保持不变。
 */
export function issuesOf(details: Record<string, unknown> | null): Issue[] {
  if (!details) return [];
  for (const key of ["issues", "problems"]) {
    const list = details[key];
    if (!Array.isArray(list)) continue;
    const issues = list.flatMap((item) => {
      const entry = record(item);
      const path = text(entry?.path) ?? (Array.isArray(entry?.path) ? entry.path.join(".") : null);
      return path === null ? [] : [{ path, problem: text(entry?.problem) ?? text(entry?.code) }];
    });
    if (issues.length) return issues;
  }
  const field = text(details.field);
  return field === null ? [] : [{ path: field, problem: null }];
}
