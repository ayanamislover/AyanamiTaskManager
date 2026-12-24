import type { Catalog } from "./catalog.js";
import { completionGateLines } from "./completion-gate.js";
import { errorInfo, issuesOf, type ErrorInfo } from "./error-info.js";
import type { Lang } from "./types.js";

export { errorInfo, issuesOf, type ErrorInfo };

/**
 * 界面自己写过提示的码：先看 `code`，再在 message 里找（旧的宿主错误把码写在 message 里，例如 Agent 接入
 * 失败时外层码是通用的，具体原因的码在 message 里）。
 */
function overrideOf(info: ErrorInfo, t: Catalog): string | null {
  const overrides = t.errors.override as Record<string, string | undefined>;
  if (info.code && overrides[info.code]) return overrides[info.code]!;
  const found = Object.keys(overrides).find((code) => info.message.includes(code));
  return found ? overrides[found]! : null;
}

/**
 * 所有显示错误的地方都经过它（ADR-018 第 3 节第 4 条）：
 * - 界面自己写过提示的码（`errors.override`）：两种语言都取目录；
 * - 完成被闸门拒绝：两种语言都说清差什么，服务端那句是写给 Agent 的；
 * - 中文：领域错误照旧显示服务端的 message；
 * - 英文：按码取 `errors.code`，没有就用逐项问题说出字段，再不行是带码的兜底。
 */
export function errorText(error: unknown, lang: Lang, t: Catalog): string {
  const info = errorInfo(error);
  const code = info.code;
  const override = overrideOf(info, t);
  if (override) return override;
  const gate = info.details ? completionGateLines(info, t) : null;
  if (gate) return gate.join(t.reconcile.gate.separator);
  if (lang === "zh-CN") return info.message || t.errors.generic(code ?? "UNKNOWN");
  const byCode = code ? t.errors.code[code as keyof typeof t.errors.code] : undefined;
  if (byCode) return byCode(info);
  const issue = issuesOf(info.details)[0];
  if (issue) return t.errors.invalidField(issue.path);
  return t.errors.generic(code ?? "UNKNOWN");
}
