import type { DeskRound, DeskSkipped, DeskStatus } from "@ayanami-task/client";
import type { I18n } from "../i18n/index.js";

/**
 * 设置页「多台电脑」的纯逻辑：状态灯、另一台在不在、修改到了没有、最近一轮的结果与错误。不碰 DOM，便于单测。
 * 要出文字的函数都显式接收当前语言的 `i18n`（ADR-018 第 1 节）。
 */

export const DESK_STATUS_QUERY_KEY = ["desk-status"] as const;
/** 状态每 5 秒刷新一次：只在设置页挂着面板时轮询（与手机同步一致）。 */
export const DESK_STATUS_REFRESH_MS = 5_000;
/** 云端满了（`atm_sync::desk::QUOTA_FULL`）。 */
export const DESK_QUOTA_FULL = "DESK_QUOTA_FULL";
/** 主机没开、不在同一个网络、或名字这会儿解析不到（它没开时 `.local` 就解析不到）。 */
const DESK_AWAY_CODES: ReadonlySet<string> = new Set([
  "DESK_HOST_OFFLINE",
  "DESK_ADDRESS_NOT_FOUND",
]);
/** 主机多久没见到对方就算它不在：它开着时每 4 秒来一次。 */
export const DESK_PEER_AWAY_MS = 60_000;

export type DeskLampState = "ok" | "connecting" | "error" | "off" | "paused" | "away";

/** 局域网直连时另一台不在：两台轮着用，这是常态，不算出错。经中继的不知道对方在不在。 */
export function deskPeerAway(
  status: Pick<DeskStatus, "enabled" | "link" | "hosting" | "last" | "peers">,
  now = Date.now(),
): boolean {
  if (!status.enabled || status.link !== "lan") return false;
  if (!status.hosting) {
    return !!status.last && !status.last.ok && DESK_AWAY_CODES.has(status.last.code);
  }
  return !status.peers.some(
    ({ lastSeen }) => lastSeen !== null && now - Date.parse(lastSeen) < DESK_PEER_AWAY_MS,
  );
}

/** 状态灯沿用手机同步那一盏；出站整体暂停单独一种（警示色），对方不在是中性的。 */
export function deskLamp(
  status: Pick<
    DeskStatus,
    "enabled" | "problem" | "paused" | "last" | "link" | "hosting" | "peers"
  >,
  i18n: I18n,
): { state: DeskLampState; label: string } {
  const { lamp } = i18n.t.deskSync;
  if (status.problem) return { state: "error", label: lamp.error };
  if (!status.enabled) {
    return status.hosting
      ? { state: "connecting", label: lamp.waiting }
      : { state: "off", label: lamp.off };
  }
  if (status.paused) return { state: "paused", label: lamp.paused };
  if (!status.last) return { state: "connecting", label: lamp.connecting };
  if (deskPeerAway(status)) return { state: "away", label: lamp.away };
  return status.last.ok ? { state: "ok", label: lamp.ok } : { state: "error", label: lamp.error };
}

/** 别的电脑叫什么；名册还没读到时是空串。 */
export function deskPeerNames(status: Pick<DeskStatus, "peers">, i18n: I18n): string {
  return status.peers.map((peer) => peer.name).join(i18n.t.deskSync.nameSeparator);
}

/** 还没传上去的修改，含密钥库待传的条目。 */
export function deskPendingUpload(status: Pick<DeskStatus, "pendingUpload" | "vault">): number {
  return Math.max(0, status.pendingUpload) + Math.max(0, status.vault?.pending ?? 0);
}

/**
 * 这台能不能关：修改都到了、正在传、等对方回来。说不准时（还没同步过、出错、暂停）是 null，不下结论。
 * 主机自己不用回答：东西就存在它这里。
 */
export function deskDelivery(
  status: Pick<
    DeskStatus,
    | "enabled"
    | "hosting"
    | "link"
    | "paused"
    | "last"
    | "peers"
    | "pendingUpload"
    | "vault"
    | "problem"
  >,
): "delivered" | "sending" | "waiting" | "away" | null {
  if (!status.enabled || status.hosting || status.paused || status.problem || !status.last) {
    return null;
  }
  const pending = deskPendingUpload(status);
  if (status.last.ok) return pending ? "sending" : "delivered";
  if (!deskPeerAway(status)) return null;
  if (pending) return "waiting";
  // 这次启动后还没连上过：第一次连接可能停在半路，不能说「都到了」。
  return status.peers.some((peer) => peer.lastSeen) ? "delivered" : "away";
}

/** 最近一轮的结果一行。 */
export function deskRoundLabel(round: DeskRound | null, i18n: I18n): string {
  const texts = i18n.t.deskSync.result;
  if (!round) return texts.none;
  return round.ok ? texts.ok(round.uploaded, round.received) : texts.failed;
}

/** 最近一轮失败的原因（按码出文字，ADR-018 第 4 节）；中继满了另有专门的提示，对方不在不算出错，这里都不出。 */
export function deskRoundProblem(
  status: Pick<DeskStatus, "enabled" | "link" | "hosting" | "last" | "peers">,
  i18n: I18n,
): string | null {
  const round = status.last;
  if (!round || round.ok || deskQuotaFull(status) || deskPeerAway(status)) return null;
  return i18n.t.deskSync.roundFailed(i18n.errorText({ code: round.code, message: round.error }));
}

/** 自建中继满了。局域网直连时同一个码说的是主机的磁盘，走普通的失败原因。 */
export function deskQuotaFull({ link, last }: Pick<DeskStatus, "link" | "last">): boolean {
  return link !== "lan" && !!last && !last.ok && last.code === DESK_QUOTA_FULL;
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

/** 没接上的：照状态说；同一个项目两边都有、只留在本机的，只有加入那一刻的回执知道。 */
export function deskSkipped(status: DeskStatus, joined: DeskSkipped[] | null): DeskSkipped[] {
  const once = (joined ?? []).filter((item) => item.reason === "SAME_ID_LOCAL");
  return [...(status.skipped ?? []), ...once];
}

/** 没接上的一项：`code` 为空串是知识库。 */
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
