import type { Catalog } from "./catalog.js";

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
 * 按类计数；子任务、阻塞、前置带 key。不是完成闸门的错误返回 null。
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
