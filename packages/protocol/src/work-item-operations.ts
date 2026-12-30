import type { WorkItemStatus } from "./work-item.js";

type WorkItemOperationPrecondition =
  | "DEPENDENCIES_READY"
  | "CLAIM_AVAILABLE"
  | "SAME_ASSIGNEE_WHEN_RUNNING"
  | "CLAIM_OWNER"
  | "BLOCKED_REASON"
  | "WAITING_FOR"
  | "COMPLETION_GATE"
  | "CANCEL_REFERENCES";

export type WorkItemOperationDefinition = {
  readonly allowedFrom: readonly WorkItemStatus[];
  readonly preconditions: readonly WorkItemOperationPrecondition[];
  readonly ui: {
    readonly visibleFrom: readonly WorkItemStatus[];
    readonly requiresStaleClaim?: boolean;
  };
};

/** 界面按这张表决定一个任务显示哪些操作；真正的规则由服务判定（domain 与 service）。 */
export const WorkItemOperations = {
  claim: {
    allowedFrom: ["BACKLOG", "READY", "CLAIMED", "IN_PROGRESS"],
    preconditions: ["DEPENDENCIES_READY", "CLAIM_AVAILABLE", "SAME_ASSIGNEE_WHEN_RUNNING"],
    ui: { visibleFrom: [] },
  },
  start: {
    allowedFrom: [
      "BACKLOG",
      "READY",
      "CLAIMED",
      "IN_PROGRESS",
      "BLOCKED",
      "WAITING_AGENT",
      "WAITING_USER",
      "VERIFYING",
    ],
    preconditions: ["DEPENDENCIES_READY", "CLAIM_AVAILABLE"],
    ui: { visibleFrom: ["BACKLOG", "READY"] },
  },
  release: {
    allowedFrom: [
      "CLAIMED",
      "IN_PROGRESS",
      "BLOCKED",
      "WAITING_AGENT",
      "WAITING_USER",
      "VERIFYING",
    ],
    preconditions: ["CLAIM_OWNER"],
    ui: {
      visibleFrom: ["CLAIMED", "IN_PROGRESS"],
      requiresStaleClaim: true,
    },
  },
  // BACKLOG → READY 的唯一入口。以前只能在创建时直接写 READY，或者 claim 一下再 release，
  // 后者会留下一条假的领取记录（ATM-T-0410）。不改领取、不改 Session。
  ready: {
    allowedFrom: ["BACKLOG", "READY"],
    preconditions: [],
    ui: { visibleFrom: [] },
  },
  block: {
    allowedFrom: [
      "CLAIMED",
      "IN_PROGRESS",
      "BLOCKED",
      "WAITING_AGENT",
      "WAITING_USER",
      "VERIFYING",
    ],
    preconditions: ["BLOCKED_REASON"],
    ui: { visibleFrom: ["IN_PROGRESS"] },
  },
  wait_agent: {
    allowedFrom: ["IN_PROGRESS", "VERIFYING", "BLOCKED", "WAITING_AGENT"],
    preconditions: ["WAITING_FOR"],
    ui: { visibleFrom: ["IN_PROGRESS"] },
  },
  wait_user: {
    allowedFrom: ["IN_PROGRESS", "VERIFYING", "BLOCKED", "WAITING_USER"],
    preconditions: ["WAITING_FOR"],
    ui: { visibleFrom: ["IN_PROGRESS"] },
  },
  verify: {
    allowedFrom: ["IN_PROGRESS", "WAITING_AGENT", "WAITING_USER", "VERIFYING"],
    preconditions: [],
    ui: { visibleFrom: ["IN_PROGRESS"] },
  },
  complete: {
    allowedFrom: [
      "BACKLOG",
      "READY",
      "CLAIMED",
      "IN_PROGRESS",
      "BLOCKED",
      "WAITING_AGENT",
      "WAITING_USER",
      "VERIFYING",
    ],
    preconditions: ["COMPLETION_GATE"],
    ui: { visibleFrom: ["VERIFYING"] },
  },
  cancel: {
    allowedFrom: [
      "BACKLOG",
      "READY",
      "CLAIMED",
      "IN_PROGRESS",
      "BLOCKED",
      "WAITING_AGENT",
      "WAITING_USER",
      "VERIFYING",
    ],
    preconditions: ["CANCEL_REFERENCES"],
    ui: {
      visibleFrom: [
        "BACKLOG",
        "READY",
        "CLAIMED",
        "IN_PROGRESS",
        "BLOCKED",
        "WAITING_AGENT",
        "WAITING_USER",
      ],
    },
  },
  reopen: {
    allowedFrom: ["BLOCKED", "WAITING_AGENT", "WAITING_USER", "VERIFYING", "DONE", "CANCELLED"],
    preconditions: [],
    ui: {
      visibleFrom: ["BLOCKED", "WAITING_AGENT", "WAITING_USER", "VERIFYING", "DONE", "CANCELLED"],
    },
  },
  edit: {
    allowedFrom: [
      "BACKLOG",
      "READY",
      "CLAIMED",
      "IN_PROGRESS",
      "BLOCKED",
      "WAITING_AGENT",
      "WAITING_USER",
      "VERIFYING",
      "DONE",
      "CANCELLED",
    ],
    preconditions: [],
    ui: { visibleFrom: [] },
  },
} as const satisfies Record<string, WorkItemOperationDefinition>;

export type WorkItemOperation = keyof typeof WorkItemOperations;
