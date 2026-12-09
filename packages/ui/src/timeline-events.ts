import { defaultI18n, type Catalog, type I18n } from "./i18n/index.js";

export interface TimelineEventPresentation {
  id: string;
  sequence: number | null;
  type: string;
  category: string;
  title: string;
  detail: string | null;
  projectCode: string | null;
  projectName: string | null;
  subjectKey: string | null;
  actor: string | null;
  occurredAt: string | null;
}

function text(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function numeric(value: unknown): number | null {
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : null;
}

export function eventLabel(code: string, t: Catalog): string {
  return (t.timeline.events as Record<string, string>)[code] ?? t.timeline.fallback;
}

/**
 * 服务端给的标题与正文（`present.rs`）是中文说明，不是数据：中文界面照旧显示；英文界面只用按 `type`
 * 取的叫法作正文，业务键另列在下一行（ADR-018 第 4 节）。`i18n` 缺省是中文，只给只取 `id` 的调用点用。
 */
export function presentTimelineEvent(
  event: Record<string, unknown>,
  i18n: I18n = defaultI18n,
): TimelineEventPresentation {
  const type = text(event.type) ?? "unknown";
  const sequence = numeric(event.sequence ?? event.seq);
  const category = eventLabel(type, i18n.t);
  const serverText = i18n.lang === "zh-CN";
  const title = (serverText ? (text(event.title) ?? text(event.summary)) : null) ?? category;
  const projectCode = text(event.projectCode ?? event.project_code);
  const projectName = text(event.projectName ?? event.project_name);
  const subjectKey = text(event.key ?? event.subjectKey ?? event.workItemKey ?? event.taskKey);
  const actor = text(event.actor ?? event.actor_id);
  const occurredAt = text(event.created_at ?? event.createdAt ?? event.at);

  return {
    id: String(sequence ?? text(event.id) ?? `${type}:${occurredAt ?? title}`),
    sequence,
    type,
    category,
    title,
    detail: serverText ? text(event.detail) : null,
    projectCode,
    projectName,
    subjectKey,
    actor,
    occurredAt,
  };
}

const SYSTEM_EVENT_TYPES = new Set([
  "project.creating",
  "project.summary.updated",
  "agent.git_context.updated",
  "database.recovered",
]);

/**
 * 系统自己产生的簿记事件：自动备份、项目创建的中间步骤、摘要重算、Git 上下文刷新。
 * 近 7 天 1392 条全局事件里光 backup.created 就占 11.3%，混在任务变化中间是噪声，
 * 时间线默认隐藏，勾选「显示系统事件」才出现。
 */
export function isSystemTimelineEvent(event: Record<string, unknown>): boolean {
  const type = text(event.type) ?? "";
  const actor = text(event.actor ?? event.actor_id);
  return actor === "SYSTEM" || type.startsWith("backup.") || SYSTEM_EVENT_TYPES.has(type);
}

// 26 位 Crockford Base32 的 ULID：项目、目标等内部 id，对人没有意义。
const INTERNAL_ID = /^[0-9A-HJKMNP-TV-Z]{26}$/u;

/** 时间线上要显示的业务键；内部 id 和已经写在正文里的键都不再单独重复一遍。 */
export function visibleSubjectKey(item: TimelineEventPresentation): string | null {
  if (!item.subjectKey || INTERNAL_ID.test(item.subjectKey)) return null;
  if (item.detail?.includes(item.subjectKey)) return null;
  return item.subjectKey;
}

export function timelineActorLabel(actor: string | null, t: Catalog): string | null {
  if (!actor) return null;
  if (actor === "SYSTEM" || actor === "USER") return t.timeline.actor[actor];
  return actor;
}
