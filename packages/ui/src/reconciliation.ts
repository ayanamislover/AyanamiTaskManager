import type { ReconciliationClassification } from "@ayanami-task/client";
import type { Catalog } from "./i18n/index.js";

export function reconciliationLabel(
  classification: ReconciliationClassification,
  t: Catalog,
): string {
  // 按协议的分类类型核对目录覆盖：新增分类而目录没跟上时这里编译失败。
  const labels: Record<ReconciliationClassification, string> = t.reconcile.classification;
  return labels[classification];
}

export function reconciliationSummary(
  result: { attentionCount: number } | undefined,
  t: Catalog,
): string {
  if (!result) return t.reconcile.checking;
  return result.attentionCount === 0
    ? t.reconcile.nothing
    : t.reconcile.attention(result.attentionCount);
}

/** 已持续多久（不是「多久以前」）：不足一分钟、分钟、小时、天。 */
export function formatReconciliationAge(seconds: number, t: Catalog): string {
  const { age } = t.reconcile;
  if (seconds < 60) return age.justNow;
  if (seconds < 3600) return age.minutes(Math.floor(seconds / 60));
  if (seconds < 86_400) return age.hours(Math.floor(seconds / 3600));
  return age.days(Math.floor(seconds / 86_400));
}
