export type WorkItemStatus = WorkItemPhase | "WAITING_AGENT" | "WAITING_USER";

export type WorkItemPhase =
  | "BACKLOG"
  | "READY"
  | "CLAIMED"
  | "IN_PROGRESS"
  | "BLOCKED"
  | "VERIFYING"
  | "DONE"
  | "CANCELLED";

export type WorkItemWaitingOn = "USER" | "AGENT";

export type WorkItemType = "EPIC" | "TASK" | "SUBTASK" | "BUG" | "RESEARCH" | "REVIEW";

export type Priority = "LOW" | "NORMAL" | "HIGH" | "CRITICAL";

export const WORK_ITEM_STATUS_LABELS: Record<WorkItemStatus, string> = {
  BACKLOG: "待整理",
  READY: "可开始",
  CLAIMED: "已领取",
  IN_PROGRESS: "进行中",
  BLOCKED: "受阻",
  WAITING_AGENT: "等待其他 Agent",
  WAITING_USER: "等待用户",
  VERIFYING: "待验收",
  DONE: "已完成",
  CANCELLED: "已取消",
};

export const PRIORITY_LABELS: Record<Priority, string> = {
  LOW: "低",
  NORMAL: "普通",
  HIGH: "高",
  CRITICAL: "紧急",
};

export const WORK_ITEM_TYPE_LABELS: Record<WorkItemType, string> = {
  EPIC: "大型事项",
  TASK: "任务",
  SUBTASK: "子任务",
  BUG: "缺陷",
  RESEARCH: "研究",
  REVIEW: "评审",
};
