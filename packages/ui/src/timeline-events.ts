import { createElement, type ReactNode } from "react";
import { defaultI18n, type Catalog, type I18n } from "./i18n/index.js";

export interface TimelineEventPresentation {
  id: string;
  sequence: number | null;
  type: string;
  category: string;
  title: string;
  /** 服务端拼好的中文正文（`present.rs`，与 Agent 看到的同一句）：只在中文界面里有。 */
  detail: string | null;
  /** 英文界面按事件类型与 `facts` 从目录拼的正文；没有 `facts` 的事件为 `null`，退回事件叫法。 */
  sentence: ReactNode;
  /** 英文正文里原样带出的用户数据，判断业务键是否已经写进正文。 */
  mentions: readonly string[];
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

function finite(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

export function eventLabel(code: string, t: Catalog): string {
  return (t.timeline.events as Record<string, string>)[code] ?? t.timeline.fallback;
}

/**
 * 英文正文（ATM-T-1240）：与 `service/src/read/present.rs` 的句式一一对应，字段来自界面应答里的 `facts`
 * （服务端按 `present.rs` 的口径从 payload 取出、归一）。任务标题、Agent 写的说明、业务键这些用户数据
 * 原样带出，包进 `data-user-content` 节点：它们可能是中文，那是数据，不是界面文字。
 */
function englishSentence(
  type: string,
  facts: Record<string, unknown>,
  key: string | null,
  actor: string | null,
  t: Catalog,
): { sentence: ReactNode; mentions: string[] } {
  const s = t.timeline.sentence;
  const mentions: string[] = [];
  const data = (value: string | null): ReactNode => {
    if (value === null) return null;
    mentions.push(value);
    return createElement("bdi", { "data-user-content": "" }, value);
  };
  const field = (name: string) => text(facts[name]);
  const named = (labels: Record<string, string>, value: string | null): ReactNode =>
    value !== null && Object.hasOwn(labels, value) ? labels[value] : data(value);
  // 用到才取：只有真正写进正文的数据才算「正文里出现过」。
  const summary = () => data(field("summary"));

  const sentence = ((): ReactNode => {
    if (type.startsWith("work.")) {
      const label = s.label(data(key), data(field("title")));
      const status = () => named(t.status.workItem, field("status"));
      switch (type) {
        case "work.created":
          return s.work.created(label, status());
        case "work.progressed":
        case "work.blocked":
          return s.work.progressed(label, finite(facts.from), finite(facts.to), summary());
        case "work.completed":
          return s.work.completed(label);
        case "work.started":
          return s.work.started(label);
        case "work.claimed":
          return s.work.claimed(label);
        case "work.released":
          return s.work.released(label);
        case "work.verification_requested":
          return s.work.verificationRequested(label);
        case "work.waiting":
          return s.work.waiting(label, summary());
        case "work.cancelled":
          return s.work.cancelled(label);
        case "work.reopened":
          return s.work.reopened(label);
        case "work.replied":
          return s.work.replied(label, summary());
        case "work.assigned": {
          const name = field("toName");
          return name === null ? s.work.unassigned(label) : s.work.assigned(label, data(name));
        }
        case "work.shelved": {
          const count = finite(facts.count);
          return facts.auto === true && count !== null
            ? s.work.autoShelved(count)
            : s.work.shelved(label, text(facts.until));
        }
        case "work.due": {
          const count = finite(facts.count);
          return count !== null && count !== 1 ? s.work.dueMany(count) : s.work.due(label);
        }
        case "work.unshelved":
          return s.work.unshelved(label);
        case "work.moved":
          return s.work.moved(label);
        case "work.readied":
          return s.work.readied(label);
        case "work.relations_changed": {
          const relations = record(facts.relations);
          const changes: ReactNode[] = [];
          if (Array.isArray(relations?.dependsOn))
            changes.push(s.work.dependsOn(relations.dependsOn.map((item) => data(String(item)))));
          if (relations && "discoveredFrom" in relations)
            changes.push(s.work.discoveredFrom(data(text(relations.discoveredFrom))));
          return s.work.relations(label, changes);
        }
        default:
          return s.work.other(label, data(field("operation")), status(), summary());
      }
    }
    const agent = () => named(actorNames(t), field("agent") ?? actor);
    if (type.startsWith("backup."))
      return s.backup(data(field("scope")), data(field("reason")), data(field("code")));
    switch (type) {
      case "record.created":
        return s.record(field("kind") === "DECISION", data(key), data(field("title")), summary());
      case "project.update.published":
      case "project.update.drafted":
        return s.projectUpdate(summary());
      case "checklist.updated":
        return s.checklist(data(field("taskKey")), named(s.checklistStatus, field("status")));
      case "checklist.batch_updated":
        return s.checklistBatch(data(field("taskKey") ?? key), finite(facts.itemCount));
      case "agent.joined":
        return s.agentJoined(agent(), named(t.status.other, field("role")));
      case "agent.left":
      case "agent.force_closed":
        return s.agentLeft(agent(), summary());
      case "agent.git_context.updated": {
        const dirty = typeof facts.dirty === "boolean" ? facts.dirty : null;
        return s.gitContext(agent(), data(field("branch")), data(field("head")), dirty);
      }
      case "objective.created":
        return s.objective(data(field("title")));
      case "milestone.created":
        return s.milestone(data(field("title")));
      default:
        return (
          summary() ??
          data(field("title")) ??
          data(field("name")) ??
          s.other(eventLabel(type, t), data(key))
        );
    }
  })();
  return { sentence: facts.undone === true ? s.undone(sentence) : sentence, mentions };
}

/**
 * 中文界面照旧显示服务端拼好的标题与正文（`present.rs`）。英文界面按事件类型与 `facts` 从目录拼正文，
 * 用户数据原样带出；没有 `facts` 的事件只显示事件叫法（ADR-018 第 4 节）。`i18n` 缺省是中文，只给只取
 * `id` 的调用点用。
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
  const facts = serverText ? null : record(event.facts);
  const english = facts ? englishSentence(type, facts, subjectKey, actor, i18n.t) : null;

  return {
    id: String(sequence ?? text(event.id) ?? `${type}:${occurredAt ?? title}`),
    sequence,
    type,
    category,
    title,
    detail: serverText ? text(event.detail) : null,
    sentence: english?.sentence ?? null,
    mentions: english?.mentions ?? [],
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
  const key = item.subjectKey;
  if (!key || INTERNAL_ID.test(key)) return null;
  if (item.detail?.includes(key) || item.mentions.some((value) => value.includes(key))) return null;
  return key;
}

/** 两个不是 Agent 的主体：系统，以及用户本人（叫法与任务负责人 `USER` 共用 `common.desktopUser`）。 */
function actorNames(t: Catalog): Record<"SYSTEM" | "USER", string> {
  return { SYSTEM: t.timeline.actor.SYSTEM, USER: t.common.desktopUser };
}

export function timelineActorLabel(actor: string | null, t: Catalog): string | null {
  if (!actor) return null;
  if (actor === "SYSTEM" || actor === "USER") return actorNames(t)[actor];
  return actor;
}
