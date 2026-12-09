import type { ReconciliationResult } from "@ayanami-task/client";
import type { Catalog } from "./i18n/index.js";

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
export function reconcileDispositions(item: ReconcileItem, t: Catalog): ReconcileDisposition[] {
  if (typeof item.version !== "number") return [];
  const label = t.reconcile.actions;
  switch (item.classification) {
    case "UNOWNED":
    case "STALLED":
      return [
        ...(VERIFIABLE.has(item.status)
          ? [{ operation: "verify", label: label.verify } as const]
          : []),
        { operation: "release", label: label.release },
        { operation: "cancel", label: label.cancel, tone: "danger" },
      ];
    case "CLOSABLE_PARENT":
      return [
        { operation: "complete", label: label.complete, tone: "primary" },
        { operation: "cancel", label: label.cancel, tone: "danger" },
      ];
    default:
      return [];
  }
}

/** 处置对应的界面 patch 条目；取消必须带原因（输入框不接受空白，这里是内部不变量）。 */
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
    if (!reason) throw new Error("RECONCILE_CANCEL_REASON_REQUIRED");
    patch.cancelReason = reason;
  }
  return patch;
}

/** 「干没干完」的线索：上报进度、有没有证据。没有就不显示。 */
export function reconcileClues(item: ReconcileItem, t: Catalog): string[] {
  const clues: string[] = [];
  if (typeof item.reportedProgress === "number")
    clues.push(t.reconcile.clues.progress(Math.round(item.reportedProgress)));
  if (item.hasEvidence) clues.push(t.reconcile.clues.evidence);
  return clues;
}

type GateReason = {
  code?: string;
  task_key?: string;
  blocker_key?: string;
  cancelled?: boolean;
};

type GateTruncation = { predicate?: string; omitted?: number };

/** 闸门原因 code 对应的截断谓词（domain/src/gate.rs `Predicate`，snake_case）。 */
const PREDICATE: Record<string, string> = {
  CHECKLIST_INCOMPLETE: "checklist",
  EVIDENCE_MISSING: "evidence",
};

/**
 * peer r1 R1-1（界面）：完成被完成闸门拒绝时，把 `details.reasons` 说成人话——检查项只有 id 没有标题，
 * 按类计数；子任务、阻塞、前置带 key。不是完成闸门的错误返回 null，照常走 MutationErrorAlert。
 */
export function completionGateLines(error: unknown, t: Catalog): string[] | null {
  const say = t.reconcile.gate;
  const failure = error as {
    code?: unknown;
    details?: { reasons?: unknown; truncation?: unknown } | null;
  } | null;
  if (failure?.code !== "COMPLETION_GATE_FAILED") return null;
  const reasons = (
    Array.isArray(failure.details?.reasons) ? failure.details.reasons : []
  ) as GateReason[];
  // peer r2 R2-1：闸门每类最多列 50 条，超出的只在 truncation 里给总数；计数以总数为准。
  const truncation = (
    Array.isArray(failure.details?.truncation) ? failure.details.truncation : []
  ) as GateTruncation[];
  const omitted = (predicate: string) =>
    truncation.find((t) => t.predicate === predicate)?.omitted ?? 0;
  const listed = (code: string) => reasons.filter((r) => r.code === code).length;
  const count = (code: string) => listed(code) + (PREDICATE[code] ? omitted(PREDICATE[code]) : 0);
  const keys = (code: string) =>
    reasons.filter((r) => r.code === code).map((r) => r.task_key ?? r.blocker_key ?? "");
  const lines: string[] = [];
  if (count("CHECKLIST_INCOMPLETE")) lines.push(say.checklist(count("CHECKLIST_INCOMPLETE")));
  if (count("EVIDENCE_MISSING")) lines.push(say.evidence(count("EVIDENCE_MISSING")));
  for (const key of keys("CHILD_INCOMPLETE")) lines.push(say.child(key));
  for (const key of keys("BLOCKER_ACTIVE")) lines.push(say.blocker(key));
  for (const reason of reasons.filter((r) => r.code === "DEPENDENCY_INCOMPLETE"))
    lines.push(say.dependency(reason.task_key ?? "", Boolean(reason.cancelled)));
  for (const predicate of ["children", "blockers", "dependencies"] as const)
    if (omitted(predicate)) lines.push(say.omitted[predicate](omitted(predicate)));
  if (count("VERIFICATION_REQUIRED")) lines.push(say.verificationRequired);
  if (count("CURRENT_STATE_INVALID")) lines.push(say.stateInvalid);
  if (!lines.length) lines.push(say.unmet);
  return lines;
}
