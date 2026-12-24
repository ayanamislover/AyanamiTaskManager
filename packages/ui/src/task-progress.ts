import { defaultI18n, type I18n } from "./i18n/index.js";

export type TaskProgressInput = {
  status?: unknown;
  phase?: unknown;
  waitingOn?: unknown;
  waitingFor?: unknown;
  blockedReason?: unknown;
  progress?: unknown;
  reportedProgress?: unknown;
  progressSource?: unknown;
  checklist?: unknown;
};

const finiteNumber = (value: unknown): number | null => {
  const number = typeof value === "number" ? value : Number(value);
  return Number.isFinite(number) ? number : null;
};

export function taskProgressPresentation(task: TaskProgressInput, i18n: I18n = defaultI18n) {
  const { status: labels } = i18n.t;
  const status = String(task.status ?? "BACKLOG");
  const legacyWaiting =
    status === "WAITING_AGENT" ? "AGENT" : status === "WAITING_USER" ? "USER" : null;
  const waitingOn = task.waitingOn ? String(task.waitingOn) : legacyWaiting;
  // 旧数据把等待对象编码进 status，无法恢复等待前的精确阶段。明确标成兼容推断，
  // 至少不再让 WAITING_* 同时冒充工作阶段。
  const phase = task.phase ? String(task.phase) : legacyWaiting ? "IN_PROGRESS" : status;
  const checklist = Array.isArray(task.checklist)
    ? (task.checklist as Array<Record<string, unknown>>)
    : [];
  const totalWeight = checklist.reduce((sum, item) => sum + (finiteNumber(item.weight) ?? 1), 0);
  const completed = checklist.filter((item) => ["DONE", "SKIPPED"].includes(String(item.status)));
  const doneWeight = completed.reduce((sum, item) => sum + (finiteNumber(item.weight) ?? 1), 0);
  const baseLabel = (labels.workItem as Record<string, string>)[phase] ?? phase;
  const waitLabel = waitingOn
    ? ((labels.waitingOn as Record<string, string>)[waitingOn] ?? labels.waitingOnOther(waitingOn))
    : null;
  const blockedReason = typeof task.blockedReason === "string" ? task.blockedReason.trim() : "";
  const waitingFor = typeof task.waitingFor === "string" ? task.waitingFor.trim() : "";

  return {
    phase,
    waitingOn,
    phaseLabel: waitLabel ? labels.phaseWithWaiting(baseLabel, waitLabel) : baseLabel,
    computed: finiteNumber(task.progress) ?? 0,
    reported: finiteNumber(task.reportedProgress),
    source: String(task.progressSource ?? "NONE"),
    doneWeight,
    totalWeight,
    doneStages: completed.length,
    totalStages: checklist.length,
    blocker: blockedReason
      ? { text: blockedReason, kind: "BLOCKED" as const }
      : waitingFor
        ? { text: waitingFor, kind: waitingOn === "USER" ? ("USER" as const) : ("OTHER" as const) }
        : null,
  };
}

/**
 * 抽屉「状态」一行在状态徽标旁边要不要再放一个阶段徽标。
 * 只有阶段和状态说的不是一回事（阶段不同，或者正在等人）时才放；
 * 状态本身就是「等待用户」时不再放「进行中 · 等待用户」。
 * 以前拿中文阶段名去比英文状态枚举，永远不相等，于是「执行中」旁边总跟着一个「执行中」。
 */
export function phaseBadgeLabel(
  progress: Pick<ReturnType<typeof taskProgressPresentation>, "phase" | "waitingOn" | "phaseLabel">,
  status: string,
): string | null {
  if (status.startsWith("WAITING_") && progress.phase === "IN_PROGRESS") return null;
  return progress.phase !== status || progress.waitingOn ? progress.phaseLabel : null;
}
