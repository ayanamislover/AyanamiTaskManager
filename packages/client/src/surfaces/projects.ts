import type { RecordPage, SessionPage } from "@ayanami-task/protocol";
import { drainCursorPages, type CursorDrainOptions } from "../cursor-drain.js";
import { AyanamiClientError, queryString, type ClientRequest } from "../http.js";
import type {
  AgentSession,
  ProjectRecord,
  ProjectRestoreRequest,
  ReconciliationResult,
  RegisteredProject,
  TrashedProject,
} from "../types.js";

export function createProjectsSurface(request: ClientRequest) {
  const surface = {
    list: () => request<RegisteredProject[]>("GET", "/api/v1/projects"),
    /** 垃圾箱里的项目，连同 Agent 等待授权的恢复请求；list() 不含它们。 */
    trashed: () => request<TrashedProject[]>("GET", "/api/v1/trash/projects"),
    approveRestoreRequest: (id: string) =>
      request<{ request: ProjectRestoreRequest; project: RegisteredProject }>(
        "POST",
        `/api/v1/trash/restore-requests/${encodeURIComponent(id)}/approve`,
      ),
    rejectRestoreRequest: (id: string) =>
      request<{ request: ProjectRestoreRequest; project: RegisteredProject }>(
        "POST",
        `/api/v1/trash/restore-requests/${encodeURIComponent(id)}/reject`,
      ),
    get: (code: string) =>
      request<RegisteredProject>("GET", `/api/v1/projects/${encodeURIComponent(code)}`),
    attachPath: (code: string, path: string, primary = true) =>
      request<RegisteredProject>("POST", `/api/v1/projects/${encodeURIComponent(code)}/paths`, {
        path,
        primary,
      }),
    create: (input: {
      name: string;
      sourcePath: string | null;
      code?: string;
      description?: string;
      coordinationMode?: "SOLO" | "AUTO" | "MULTI";
      creationReason?: string;
    }) => request<RegisteredProject>("POST", "/api/v1/projects", input),
    brief: (code: string, session?: string) =>
      request<Record<string, unknown>>(
        "GET",
        `/api/v1/projects/${encodeURIComponent(code)}/brief${queryString({ session })}`,
      ),
    engineeringMetrics: (code: string, task?: string, refresh = false) =>
      request<Record<string, any>>(
        "GET",
        `/api/v1/projects/${encodeURIComponent(code)}/engineering-metrics${queryString({ task, refresh: refresh || undefined })}`,
      ),
    /** 改名（只有用户能改）：代码不变。 */
    rename: (code: string, name: string) =>
      request<RegisteredProject>("PATCH", `/api/v1/projects/${encodeURIComponent(code)}`, { name }),
    archive: (code: string) =>
      request<RegisteredProject>("POST", `/api/v1/projects/${encodeURIComponent(code)}/archive`),
    restore: (code: string) =>
      request<RegisteredProject>("POST", `/api/v1/projects/${encodeURIComponent(code)}/restore`),
    trash: (code: string) =>
      request<RegisteredProject>("POST", `/api/v1/projects/${encodeURIComponent(code)}/trash`),
    purge: (code: string, expectedVersion: number, confirmCode: string) =>
      request<{ deleted: true; id: string; code: string }>(
        "POST",
        `/api/v1/projects/${encodeURIComponent(code)}/purge`,
        { expectedVersion, confirmCode },
      ),
    objectives: (code: string) =>
      request<Array<Record<string, any>>>(
        "GET",
        `/api/v1/projects/${encodeURIComponent(code)}/objectives`,
      ),
    createObjective: (code: string, input: Record<string, unknown>) =>
      request<Record<string, any>>(
        "POST",
        `/api/v1/projects/${encodeURIComponent(code)}/objectives`,
        input,
      ),
    createObjectiveAsUser: (code: string, input: Record<string, unknown>) =>
      request<Record<string, any>>(
        "POST",
        `/api/v1/projects/${encodeURIComponent(code)}/ui/objectives`,
        input,
      ),
    milestones: (code: string, objective?: string) =>
      request<Array<Record<string, any>>>(
        "GET",
        `/api/v1/projects/${encodeURIComponent(code)}/milestones${queryString({ objective })}`,
      ),
    createMilestone: (code: string, input: Record<string, unknown>) =>
      request<Record<string, any>>(
        "POST",
        `/api/v1/projects/${encodeURIComponent(code)}/milestones`,
        input,
      ),
    createMilestoneAsUser: (code: string, input: Record<string, unknown>) =>
      request<Record<string, any>>(
        "POST",
        `/api/v1/projects/${encodeURIComponent(code)}/ui/milestones`,
        input,
      ),
    /** task 传了就只取领过这个任务的 Session；过滤在 SQL 里做，不要整表拉回来再筛。 */
    agentPage: (code: string, limit = 100, cursor?: string, task?: string) =>
      request<SessionPage>(
        "GET",
        `/api/v1/projects/${encodeURIComponent(code)}/agents${queryString({ limit, cursor, task })}`,
      ),
    reconciliation: (code: string, includeActive = false) =>
      request<ReconciliationResult>(
        "GET",
        `/api/v1/projects/${encodeURIComponent(code)}/reconciliation${queryString({ include_active: includeActive ? 1 : undefined })}`,
      ),
    recordPage: (code: string, limit = 100, cursor?: string) =>
      request<RecordPage>(
        "GET",
        `/api/v1/projects/${encodeURIComponent(code)}/records${queryString({ limit, cursor })}`,
      ),
    getRecord: (code: string, reference: string) =>
      request<ProjectRecord>(
        "GET",
        `/api/v1/projects/${encodeURIComponent(code)}/records/${encodeURIComponent(reference)}`,
      ),
    updates: (code: string) =>
      request<Array<Record<string, any>>>(
        "GET",
        `/api/v1/projects/${encodeURIComponent(code)}/project-updates`,
      ),
    draftUpdate: (code: string, opId: string) =>
      request<Record<string, any>>(
        "POST",
        `/api/v1/projects/${encodeURIComponent(code)}/project-updates/draft`,
        { opId },
      ),
    publishUpdate: (code: string, input: Record<string, unknown>) =>
      request<Record<string, any>>(
        "POST",
        `/api/v1/projects/${encodeURIComponent(code)}/project-updates`,
        input,
      ),
  };

  return {
    ...surface,
    agents: (code: string, options: CursorDrainOptions = {}): Promise<AgentSession[]> =>
      drainCursorPages((cursor) => surface.agentPage(code, 100, cursor), {
        ...options,
        entity: "SESSION_PAGE",
        errorClass: AyanamiClientError,
      }),
    records: (code: string, options: CursorDrainOptions = {}): Promise<ProjectRecord[]> =>
      drainCursorPages((cursor) => surface.recordPage(code, 100, cursor), {
        ...options,
        entity: "RECORD_PAGE",
        errorClass: AyanamiClientError,
      }),
  };
}
