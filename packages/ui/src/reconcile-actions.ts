import type { ReconciliationResult } from "@ayanami-task/client";

export type ReconcileItem = ReconciliationResult["items"][number];

export type ReconcileDisposition = {
  readonly operation: "verify" | "release" | "complete" | "cancel";
  readonly label: string;
  readonly tone?: "primary" | "danger";
};

/** 能从这些状态转去验证（与 01 §2.2 的 verify 起始集合一致，VERIFYING 本身不再给）。 */
const VERIFIABLE = new Set(["IN_PROGRESS", "WAITING_AGENT", "WAITING_USER"]);

/**
 * ATM-T-1193：对账列表上能一键做的处置。只给没人在做的两类（无主、停滞）和可以收口的父任务；
 * 在线但领取过期的可能还有 Agent 在干，可能已完成的要人先看产物——这两类只能点开任务再定。
 * 没有版本号（2.x 的响应）就不给按钮：处置要带 expected_version，猜不得。
 */
export function reconcileDispositions(item: ReconcileItem): ReconcileDisposition[] {
  if (typeof item.version !== "number") return [];
  switch (item.classification) {
    case "UNOWNED":
    case "STALLED":
      return [
        ...(VERIFIABLE.has(item.status) ? [{ operation: "verify", label: "转验证" } as const] : []),
        { operation: "release", label: "退回待办" },
        { operation: "cancel", label: "取消", tone: "danger" },
      ];
    case "CLOSABLE_PARENT":
      return [
        { operation: "complete", label: "完成", tone: "primary" },
        { operation: "cancel", label: "取消", tone: "danger" },
      ];
    default:
      return [];
  }
}

/** 处置对应的界面 patch 条目；取消必须带原因。 */
export function reconcilePatchItem(
  item: ReconcileItem,
  operation: ReconcileDisposition["operation"],
  cancelReason?: string,
): Record<string, unknown> {
  const patch: Record<string, unknown> = {
    taskKey: item.taskKey,
    expectedVersion: item.version,
    operation,
  };
  if (operation === "cancel") {
    const reason = cancelReason?.trim();
    if (!reason) throw new Error("取消任务必须写明原因");
    patch.cancelReason = reason;
  }
  return patch;
}

/** 「干没干完」的线索：上报进度、有没有证据。没有就不显示。 */
export function reconcileClues(item: ReconcileItem): string[] {
  const clues: string[] = [];
  if (typeof item.reportedProgress === "number")
    clues.push(`进度 ${Math.round(item.reportedProgress)}%`);
  if (item.hasEvidence) clues.push("有证据");
  return clues;
}
