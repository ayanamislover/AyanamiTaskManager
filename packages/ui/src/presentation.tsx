import type { AgentIntegrationReport, AgentIntegrationState, McpClient } from "./contracts.js";
import { AGENT_CLIENT_NAMES, defaultI18n, useI18n, type I18n } from "./i18n/index.js";

/**
 * 状态与枚举的叫法（ADR-008：集中映射，不裸露内部状态；ADR-018：映射来自目录）。
 * 认不得的值原样显示。`i18n` 参数缺省是中文目录：还没迁移的调用点（T-1234）照旧拿到中文。
 */
export function statusLabel(value: string, i18n: I18n = defaultI18n): string {
  const { status } = i18n.t;
  return (
    (status.workItem as Record<string, string>)[value] ??
    (status.other as Record<string, string>)[value] ??
    value
  );
}

export function priorityLabel(value: string, i18n: I18n = defaultI18n): string {
  return (i18n.t.status.priority as Record<string, string>)[value] ?? value;
}

export function progressSourceLabel(value: string, i18n: I18n = defaultI18n): string {
  return (i18n.t.status.progressSource as Record<string, string>)[value] ?? value;
}

/** 兼容旧调用点（T-1234 换成上面的函数）：中文目录的普通对象。 */
export const statusLabels: Record<string, string> = {
  ...defaultI18n.t.status.workItem,
  ...defaultI18n.t.status.other,
};
export const priorityLabels: Record<string, string> = { ...defaultI18n.t.status.priority };
export const progressSourceLabels: Record<string, string> = {
  ...defaultI18n.t.status.progressSource,
};

export function statusClass(status: string): string {
  if (["DONE", "ACTIVE", "ON_TRACK", "ONLINE"].includes(status)) return "success";
  if (["BLOCKED", "OFF_TRACK"].includes(status)) return "danger";
  if (["WAITING_USER", "WAITING_AGENT", "AT_RISK"].includes(status)) return "warning";
  if (["IN_PROGRESS", "CLAIMED", "READY", "VERIFYING"].includes(status)) return "primary";
  return "";
}

export function Status({ value }: { value: string }) {
  const i18n = useI18n();
  return <span className={`atm-badge ${statusClass(value)}`}>{statusLabel(value, i18n)}</span>;
}

/** 文件大小：不到 1 MB 的用 KB。 */
export function fileSize(bytes: number): string {
  const kb = bytes / 1024;
  return kb < 1024 ? `${kb.toFixed(1)} KB` : `${(kb / 1024).toFixed(1)} MB`;
}

/** 备份种类（`store::backup` 的 kind）的叫法；不认识的照原文显示。 */
export function backupKindLabel(kind?: string | null, i18n: I18n = defaultI18n): string {
  const labels = i18n.t.status.backupKind as Record<string, string>;
  return (kind && labels[kind]) || kind || i18n.t.common.backup;
}

export function formatTime(value?: string | null, i18n: I18n = defaultI18n): string {
  return i18n.format.time(value);
}

export function compactPath(value?: unknown, i18n: I18n = defaultI18n): string {
  if (typeof value !== "string" || !value.trim()) return i18n.t.common.unavailable;
  // Mac 的路径从 `/` 起，照原来的分隔符写。
  const separator = value.startsWith("/") ? "/" : "\\";
  const parts = value.split(/[\\/]/u).filter(Boolean);
  return parts.length > 2 ? `…${separator}${parts.slice(-2).join(separator)}` : value;
}

export function formatDuration(value?: string | null, i18n: I18n = defaultI18n): string {
  const started = Date.parse(value ?? "");
  if (!Number.isFinite(started)) return i18n.t.common.unknown;
  const minutes = Math.max(0, Math.floor((Date.now() - started) / 60_000));
  const hours = Math.floor(minutes / 60);
  return hours ? `${hours}h ${minutes % 60}m` : `${minutes}m`;
}

export function sidebarProjectHint(name: string, i18n: I18n = defaultI18n): string {
  const isLongAsciiName =
    name.length > 28 &&
    /[A-Za-z]/u.test(name) &&
    Array.from(name).every((character) => (character.codePointAt(0) ?? 0) <= 0x7f);
  return i18n.t.common.sidebarHint(name, isLongAsciiName);
}

export function integrationStateLabel(
  state: AgentIntegrationState,
  i18n: I18n = defaultI18n,
): string {
  return i18n.t.status.integration[state];
}

export function AgentIntegrationBadge({ state }: { state: AgentIntegrationState }) {
  const i18n = useI18n();
  return (
    <span className="atm-integration-status" data-state={state}>
      {integrationStateLabel(state, i18n)}
    </span>
  );
}

export function integrationState(report: AgentIntegrationReport): AgentIntegrationState {
  const states = [report.rule.state, report.skills.state];
  if (states.includes("MODIFIED")) return "MODIFIED";
  if (states.includes("NEEDS_UPDATE")) return "NEEDS_UPDATE";
  if (report.mcpInstalled && states.every((state) => state === "INSTALLED")) return "INSTALLED";
  return "NOT_INSTALLED";
}

export function agentClientLabel(client: McpClient): string {
  return AGENT_CLIENT_NAMES[client];
}

/**
 * Agent 接入的错误：宿主抛出的是错误码，认得的几种换成用户能照着处理的话（两种语言都在目录里），
 * 认不得的照原样（中文）或按码（英文）显示。
 */
export function agentIntegrationErrorMessage(
  error: unknown,
  i18n: I18n = defaultI18n,
): string | null {
  if (error === null || error === undefined) return null;
  return i18n.errorText(error);
}
