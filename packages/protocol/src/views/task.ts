import type { WorkItemPhase, WorkItemStatus, WorkItemWaitingOn } from "../work-item.js";

export type TaskViewName = "core" | "context" | "full";

export type TaskCoreView = {
  key: string;
  status: WorkItemStatus;
  phase: WorkItemPhase;
  waitingOn: WorkItemWaitingOn | null;
  progress: number;
  progressSource: "NONE" | "CHECKLIST" | "CHILDREN" | "REPORTED" | "STATUS";
  version: number;
  updatedAt: string;
};

export type TaskContextView = TaskCoreView & {
  title: string;
  descriptionPreview: string;
  acceptance: string[];
  checklistSummary: {
    total: number;
    todo: number;
    doing: number;
    done: number;
    skipped: number;
    evidenceRequired: number;
    evidenceMissing: number;
  };
  assigneeAgentId: string | null;
  claimedBySessionId: string | null;
  claimLeaseUntil: string | null;
  waitingFor: string | null;
  blockedReason: string | null;
};

export type TaskFullView = TaskContextView & {
  description: string;
  checklist: Array<{
    id: string;
    title: string;
    kind: string;
    status: string;
    weight: number;
    evidenceRequired: boolean;
    evidence: unknown[];
    version: number;
  }>;
  relations: Array<{
    type: "PARENT" | "CHILD" | "BLOCKS" | "RELATES" | "DUPLICATES" | "DISCOVERED_FROM";
    direction: "INCOMING" | "OUTGOING";
    taskKey: string;
  }>;
};
