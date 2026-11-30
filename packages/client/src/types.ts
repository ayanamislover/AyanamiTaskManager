import type {
  KnowledgeRevision,
  KnowledgeSource,
  RecordInput,
  RecordView,
  SessionView,
  TaskContextView,
  TaskCoreView,
  TaskFullView,
  TaskViewName,
} from "@ayanami-task/protocol";
import type { CursorPage } from "./cursor-drain.js";

export type {
  KnowledgeArchiveInput,
  KnowledgeContent,
  KnowledgeEntry,
  KnowledgeGetInput,
  KnowledgeGetPage,
  KnowledgeHit,
  KnowledgeRevision,
  KnowledgeSaveInput,
  KnowledgeSearchInput,
  KnowledgeSearchPage,
  KnowledgeSource,
} from "@ayanami-task/protocol";

export type KnowledgeHistoryPage = {
  revisions: Array<Omit<KnowledgeRevision, "bodyMarkdown">>;
  nextRevision: number | null;
};

export type KnowledgeRecordPreview = {
  title: string;
  summary: string;
  bodyMarkdown: string;
  sourceRef: KnowledgeSource & {
    type: "project_record";
    projectId: string;
    recordId: string;
    sourceVersion: number;
  };
};

export type AyanamiClientOptions = {
  endpoint: string;
  token: string;
  fetchImpl?: typeof fetch;
};

export type RegisteredProject = {
  id: string;
  code: string;
  name: string;
  description: string;
  lifecycle: string;
  coordinationMode: string;
  sourcePaths: string[];
  databasePath: string;
  version: number;
};

/** Agent 在垃圾箱项目目录里 begin 时留下、等用户授权的恢复请求。 */
export type ProjectRestoreRequest = {
  id: string;
  projectId: string;
  requestedBy: string;
  sourceCwd: string | null;
  status: "PENDING" | "APPROVED" | "REJECTED";
  requestCount: number;
  createdAt: string;
  updatedAt: string;
  decidedAt: string | null;
  decidedBy: string | null;
};

export type TrashedProject = RegisteredProject & { restoreRequest: ProjectRestoreRequest | null };

export type AgentRecordCreateInput = Omit<RecordInput, "project">;
export type UserRecordCreateInput = Omit<AgentRecordCreateInput, "session">;
export type RecordCreateReceipt = {
  ok: 1;
  seq: number;
  key: string;
  v: number;
  relatedRecords: string[];
};
export type ProjectRecord = RecordView;
export type AgentSession = SessionView;

/** 3.0 是单库，没有数据投影：投影健康随面板删除（00 §6）。 */
export type SystemStatus = Record<string, unknown> & {
  ok: boolean;
};

export type OverviewProject = Record<string, unknown> & {
  id: string;
  code: string;
  name: string;
  lifecycle: string;
  health: string | null;
  current_milestone: string | null;
  next_target_date: string | null;
  progress: number | null;
  progress_source: string | null;
  active_count: number | null;
  blocked_count: number | null;
  waiting_user_count: number | null;
  waiting_agent_count: number | null;
  overdue_count: number | null;
  stale_claim_count: number | null;
  /** 停在进行中却没人领的任务（3.x 起有；2.x 没有这一项）。 */
  unowned_count?: number | null;
  active_agent_count: number | null;
  last_activity_at: string | null;
  last_project_update_at: string | null;
};

export type OverviewResponse = Record<string, unknown> & {
  sequence: number;
  projects: OverviewProject[];
  quick: Record<string, unknown>;
  recentEvents: Array<Record<string, unknown>>;
  /** 最近一次自动或手动备份的结果事件（backup.created / backup.failed），从没备份过为 null。 */
  lastBackup?: Record<string, unknown> | null;
};

export type TaskViewFor<TView extends TaskViewName> = TView extends "full"
  ? TaskFullView
  : TView extends "context"
    ? TaskContextView
    : TaskCoreView;

export type TaskListFilters<TView extends TaskViewName = TaskViewName> = Record<string, unknown> & {
  view?: TView;
  cursor?: string;
};

export type TaskPage<TView extends TaskViewName = TaskViewName> = CursorPage<TaskViewFor<TView>>;

export type ReconciliationClassification =
  | "ACTIVE"
  | "LEASE_EXPIRED_ONLINE"
  | "STALLED"
  | "CLOSABLE_PARENT"
  | "UNOWNED"
  | "POSSIBLY_COMPLETE";

export type ReconciliationResult = {
  project: { code: string; name: string; sourceRoot: string | null };
  generatedAt: string;
  attentionCount: number;
  counts: Partial<Record<ReconciliationClassification, number>>;
  items: Array<{
    taskKey: string;
    title: string;
    status: string;
    classification: ReconciliationClassification;
    reason: string;
    ageSeconds: number;
    session: {
      id: string;
      agentId: string;
      displayName: string;
      connectionState: string;
      lastSeenAt: string | null;
      endedAt: string | null;
    } | null;
    suggestedAction: string;
    evidencePaths: string[];
    /** 3.x 起有：处置时的 expected_version，以及「干没干完」的线索。 */
    version?: number;
    hasEvidence?: boolean;
    reportedProgress?: number | null;
    lastProgress?: string | null;
  }>;
};
