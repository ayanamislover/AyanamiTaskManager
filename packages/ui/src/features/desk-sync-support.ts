import type { DeskRound, DeskStatus } from "@ayanami-task/client";
import type { I18n } from "../i18n/index.js";

/**
 * 设置页「多台电脑」的纯逻辑：状态灯、等待中的修改、最近一轮的结果与错误。不碰 DOM，便于单测。
 * 要出文字的函数都显式接收当前语言的 `i18n`（ADR-018 第 1 节）。
 */

export const DESK_STATUS_QUERY_KEY = ["desk-status"] as const;
/** 状态每 5 秒刷新一次：只在设置页挂着面板时轮询（与手机同步一致）。 */
export const DESK_STATUS_REFRESH_MS = 5_000;
/** 云端满了（`atm_sync::desk::QUOTA_FULL`）。 */
export const DESK_QUOTA_FULL = "DESK_QUOTA_FULL";

export type DeskLampState = "ok" | "connecting" | "error" | "off" | "paused";

/** 本机退出过（名册里留着、状态是 PAUSED）：当前版本不能重新加入。 */
export function deskLeftBefore(status: Pick<DeskStatus, "enabled" | "state">): boolean {
  return !status.enabled && status.state !== null && status.state !== "ACTIVE";
}

/** 状态灯沿用手机同步那一盏；出站整体暂停单独一种（警示色）。 */
export function deskLamp(
  status: Pick<DeskStatus, "enabled" | "problem" | "paused" | "last">,
  i18n: I18n,
): { state: DeskLampState; label: string } {
  const { lamp } = i18n.t.deskSync;
  if (status.problem) return { state: "error", label: lamp.error };
  if (!status.enabled) return { state: "off", label: lamp.off };
  if (status.paused) return { state: "paused", label: lamp.paused };
  if (!status.last) return { state: "connecting", label: lamp.connecting };
  return status.last.ok ? { state: "ok", label: lamp.ok } : { state: "error", label: lamp.error };
}

/** 等待中的修改：还没传上去的（含密钥库待传的条目），加上收到了、暂时用不上的（含编号相撞）。 */
export function deskPending(
  status: Pick<DeskStatus, "pendingUpload" | "staged" | "vault">,
): number {
  return (
    Math.max(0, status.pendingUpload) +
    Math.max(0, status.staged) +
    Math.max(0, status.vault?.pending ?? 0)
  );
}

/** 最近一轮的结果一行。 */
export function deskRoundLabel(round: DeskRound | null, i18n: I18n): string {
  const texts = i18n.t.deskSync.result;
  if (!round) return texts.none;
  return round.ok ? texts.ok(round.uploaded, round.received) : texts.failed;
}

/** 最近一轮失败的原因（按码出文字，ADR-018 第 4 节）；云端满了另有专门的提示，这里不重复。 */
export function deskRoundProblem(round: DeskRound | null, i18n: I18n): string | null {
  if (!round || round.ok || round.code === DESK_QUOTA_FULL) return null;
  return i18n.t.deskSync.roundFailed(i18n.errorText({ code: round.code, message: round.error }));
}

export function deskQuotaFull(round: DeskRound | null): boolean {
  return !!round && !round.ok && round.code === DESK_QUOTA_FULL;
}

/** 云端用量到上限的这个比例就提前提示（回收还没做，文档只增不减，ADR-019 WI-14）。 */
export const DESK_CLOUD_WARN_RATIO = 0.8;

/** 云端的文档数或字节数到了中继上限的 80%：返回较高的那个比例（0～1+），没到、或中继没给上限时是 null。 */
export function deskCloudNearFull(status: Pick<DeskStatus, "cloud">): number | null {
  const cloud = status.cloud;
  if (!cloud) return null;
  const ratios = [
    cloud.maxDocuments ? cloud.documents / cloud.maxDocuments : 0,
    cloud.maxBytes ? cloud.bytes / cloud.maxBytes : 0,
  ];
  const highest = Math.max(...ratios);
  return highest >= DESK_CLOUD_WARN_RATIO ? highest : null;
}

/** 同步中的项目一行的状态文字；不认识的状态照原样给出。 */
export function deskProjectState(state: string, i18n: I18n): string {
  return i18n.t.deskSync.projects.state[state] ?? state;
}

/** 加入时只留在本机的一项：`code` 为空串是知识库。 */
export function deskSkippedLabel(
  item: { code: string; reason: string },
  i18n: I18n,
): { name: string; reason: string } {
  const texts = i18n.t.deskSync;
  return {
    name: item.code || texts.projects.kb,
    reason: texts.skipped.reason[item.reason] ?? item.reason,
  };
}
