import type { SearchPage } from "@ayanami-task/protocol";
import { queryString, requestJson } from "./http.js";
import { createProjectsSurface } from "./surfaces/projects.js";
import { createTasksSurface } from "./surfaces/tasks.js";
import { createKnowledgeSurface } from "./surfaces/knowledge.js";
import { createSyncSurface } from "./surfaces/sync.js";
import { createDispatchSurface } from "./surfaces/dispatch.js";
import { createVaultSurface } from "./surfaces/vault.js";
import { createDeskSurface } from "./surfaces/desk.js";
import type {
  AgentRecordCreateInput,
  AyanamiClientOptions,
  OverviewResponse,
  RecordCreateReceipt,
  SystemStatus,
  UserRecordCreateInput,
} from "./types.js";

export { drainCursorPages } from "./cursor-drain.js";
export type { CursorDrainOptions, CursorPage } from "./cursor-drain.js";
export { AyanamiClientError } from "./http.js";
export type * from "./types.js";
export type * from "./surfaces/sync.js";
export type * from "./surfaces/dispatch.js";
export type * from "./surfaces/vault.js";
export type * from "./surfaces/desk.js";

/** 一个可导入的来源：导出目录里的 `.aytproj`，按文件名点名。 */
export type ImportSourceRef = { kind: "PACKAGE"; origin: "EXPORTS"; name: string };

type SyncSurface = ReturnType<typeof createSyncSurface>;
type DispatchSurface = ReturnType<typeof createDispatchSurface>;
type VaultSurface = ReturnType<typeof createVaultSurface>;
type DeskSurface = ReturnType<typeof createDeskSurface>;

export class AyanamiClient {
  readonly #endpoint: string;
  readonly #token: string;
  readonly #fetch: typeof fetch;
  readonly #sync: SyncSurface = createSyncSurface(this.request.bind(this));
  readonly #dispatch: DispatchSurface = createDispatchSurface(this.request.bind(this));
  readonly #vault: VaultSurface = createVaultSurface(this.request.bind(this));
  readonly #desk: DeskSurface = createDeskSurface(this.request.bind(this));

  constructor(options: AyanamiClientOptions) {
    this.#endpoint = options.endpoint.replace(/\/$/u, "");
    this.#token = options.token;
    this.#fetch = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
  }

  // 手机同步与 Claude 派单平铺在客户端上（docs/mobile-sync.md §7），实现各在 surfaces/ 里。
  // 字段按声明顺序初始化，#sync / #dispatch / #vault 在上面先建好。
  readonly getSyncStatus = this.#sync.getSyncStatus;
  readonly updateSyncConfig = this.#sync.updateSyncConfig;
  readonly testSyncRelay = this.#sync.testSyncRelay;
  readonly createSyncPairing = this.#sync.createSyncPairing;
  readonly resetSyncSpace = this.#sync.resetSyncSpace;
  readonly getDispatchStatus = this.#dispatch.getDispatchStatus;
  readonly updateDispatchConfig = this.#dispatch.updateDispatchConfig;
  readonly getReviewDispatch = this.#dispatch.getReviewDispatch;
  readonly updateReviewDispatch = this.#dispatch.updateReviewDispatch;
  readonly dispatchTask = this.#dispatch.dispatchTask;
  readonly cancelDispatchRun = this.#dispatch.cancelDispatchRun;
  // 加密密钥库（docs/secrets-vault.md §8.3）：只经 ui-bridge 的 User。
  readonly getVaultStatus = this.#vault.getVaultStatus;
  readonly listVaultItems = this.#vault.listVaultItems;
  readonly createVaultItem = this.#vault.createVaultItem;
  readonly updateVaultItem = this.#vault.updateVaultItem;
  readonly deleteVaultItem = this.#vault.deleteVaultItem;
  readonly revealVaultItem = this.#vault.revealVaultItem;
  readonly copyVaultItem = this.#vault.copyVaultItem;
  readonly listVaultAccess = this.#vault.listVaultAccess;
  readonly setVaultAccess = this.#vault.setVaultAccess;
  readonly setVaultGroup = this.#vault.setVaultGroup;
  readonly renameVaultGroup = this.#vault.renameVaultGroup;
  readonly listVaultItemHistory = this.#vault.listVaultItemHistory;
  readonly listDeletedVaultItems = this.#vault.listDeletedVaultItems;
  readonly restoreVaultHistory = this.#vault.restoreVaultHistory;
  readonly listVaultAudit = this.#vault.listVaultAudit;
  readonly rotateVaultKey = this.#vault.rotateVaultKey;
  // 多台电脑同步（ADR-019 WI-11）。
  readonly getDeskStatus = this.#desk.getDeskStatus;
  readonly enableDesk = this.#desk.enableDesk;
  readonly joinDesk = this.#desk.joinDesk;
  readonly leaveDesk = this.#desk.leaveDesk;
  readonly syncDeskNow = this.#desk.syncDeskNow;
  readonly createDeskPairing = this.#desk.createDeskPairing;
  readonly resumeDesk = this.#desk.resumeDesk;
  readonly hostDesk = this.#desk.hostDesk;
  readonly connectDesk = this.#desk.connectDesk;
  readonly setDeskAddress = this.#desk.setDeskAddress;

  request<T>(method: string, path: string, body?: unknown): Promise<T> {
    return requestJson<T>({
      endpoint: this.#endpoint,
      token: this.#token,
      fetchImpl: this.#fetch,
      method,
      path,
      ...(body === undefined ? {} : { body }),
    });
  }

  status = () => this.request<SystemStatus>("GET", "/api/v1/system/status");
  overview = () => this.request<OverviewResponse>("GET", "/api/v1/overview");

  readonly savedViews = {
    list: (project?: string) =>
      this.request<Array<Record<string, any>>>(
        "GET",
        `/api/v1/saved-views${queryString({ project })}`,
      ),
    create: (input: Record<string, unknown>) =>
      this.request<Record<string, any>>("POST", "/api/v1/saved-views", input),
    patch: (id: string, input: Record<string, unknown>) =>
      this.request<Record<string, any>>(
        "PATCH",
        `/api/v1/saved-views/${encodeURIComponent(id)}`,
        input,
      ),
    remove: (id: string, expectedVersion: number) =>
      this.request<Record<string, any>>(
        "DELETE",
        `/api/v1/saved-views/${encodeURIComponent(id)}${queryString({ expectedVersion })}`,
      ),
  };

  readonly settings = {
    list: () => this.request<Array<Record<string, any>>>("GET", "/api/v1/settings"),
    put: (key: string, value: unknown, expectedVersion?: number) =>
      this.request<Record<string, any>>("PUT", `/api/v1/settings/${encodeURIComponent(key)}`, {
        value,
        ...(expectedVersion === undefined ? {} : { expectedVersion }),
      }),
  };

  readonly projects = createProjectsSurface(this.request.bind(this));
  readonly knowledge = createKnowledgeSurface(this.request.bind(this));

  readonly sessions = {
    begin: (input: Record<string, unknown>) =>
      this.request<Record<string, unknown>>("POST", "/api/v1/sessions", input),
    end: (session: string, input: Record<string, unknown>) =>
      this.request<Record<string, unknown>>(
        "POST",
        `/api/v1/sessions/${encodeURIComponent(session)}/close`,
        input,
      ),
    forceClose: (session: string, project: string, releaseClaims = true) =>
      this.request<Record<string, unknown>>(
        "POST",
        `/api/v1/sessions/${encodeURIComponent(session)}/force-close`,
        { project, releaseClaims },
      ),
    refreshGitContext: (session: string, project: string) =>
      this.request<Record<string, unknown>>(
        "POST",
        `/api/v1/projects/${encodeURIComponent(project)}/sessions/${encodeURIComponent(session)}/git-context/refresh`,
      ),
  };

  readonly quick = {
    list: (status?: string) =>
      this.request<Array<Record<string, unknown>>>(
        "GET",
        `/api/v1/quick-tasks${queryString({ status })}`,
      ),
    create: (input: Record<string, unknown>) =>
      this.request<Record<string, unknown>>("POST", "/api/v1/quick-tasks", input),
    patch: (id: string, input: Record<string, unknown>) =>
      this.request<Record<string, unknown>>(
        "PATCH",
        `/api/v1/quick-tasks/${encodeURIComponent(id)}`,
        input,
      ),
    promote: (id: string, input: Record<string, unknown>) =>
      this.request<Record<string, unknown>>(
        "POST",
        `/api/v1/quick-tasks/${encodeURIComponent(id)}/promote`,
        input,
      ),
  };

  readonly backups = {
    list: (project?: string) =>
      this.request<Array<Record<string, any>>>("GET", `/api/v1/backups${queryString({ project })}`),
    create: (project?: string) =>
      this.request<Record<string, any>>("POST", "/api/v1/backups", {
        scope: project ? "PROJECT" : "REGISTRY",
        ...(project ? { project } : {}),
      }),
    createKnowledge: () =>
      this.request<Record<string, any>>("POST", "/api/v1/backups", {
        scope: "KNOWLEDGE",
      }),
    // 恢复哪一部分：3.0 的备份是整库的，必须指明（项目或知识库）；2.0 按备份自己的范围恢复，忽略请求体。
    restore: (
      id: string,
      target?: { scope: "PROJECT"; project: string } | { scope: "KNOWLEDGE" },
    ) =>
      this.request<Record<string, any>>(
        "POST",
        `/api/v1/backups/${encodeURIComponent(id)}/restore`,
        target,
      ),
    deletedProjects: (id: string) =>
      this.request<{
        backupId: string;
        projects: Array<{
          id: string;
          code: string;
          name: string;
          codeTaken: boolean;
          suggestedCode: string | null;
          importedAs: string | null;
        }>;
      }>("GET", `/api/v1/backups/${encodeURIComponent(id)}/deleted-projects`),
    importDeletedProject: (id: string, projectId: string, code?: string) =>
      this.request<Record<string, any>>(
        "POST",
        `/api/v1/backups/${encodeURIComponent(id)}/import-project`,
        { projectId, ...(code ? { code } : {}) },
      ),
  };

  readonly data = {
    previewAgentTask: (input: { project: string; content: string; sourceName?: string }) =>
      this.request<Record<string, any>>("POST", "/api/v1/imports/agenttask-md/preview", input),
    applyAgentTask: (input: {
      project: string;
      content: string;
      sourceName?: string;
      expectedSha256?: string;
    }) => this.request<Record<string, any>>("POST", "/api/v1/imports/agenttask-md/apply", input),
    exportProject: (project: string, format: "aytproj" | "json" | "csv" = "aytproj") =>
      // 3.0：导出写文件，是 User 才能做的 POST（00 C-07、10 R8）。
      this.request<Record<string, any>>(
        "POST",
        `/api/v1/exports/${encodeURIComponent(project)}${queryString({ format })}`,
      ),
    // 3.0：项目包（导出目录里的 .aytproj）的导入（W6c）。
    importSources: () =>
      this.request<{ packages: Array<Record<string, any>> }>("GET", "/api/v1/imports/packages"),
    previewImport: (source: ImportSourceRef) =>
      this.request<Record<string, any>>("POST", "/api/v1/imports/packages/preview", { source }),
    applyImport: (source: ImportSourceRef, code?: string) =>
      this.request<Record<string, any>>("POST", "/api/v1/imports/packages/apply", {
        source,
        ...(code ? { code } : {}),
      }),
  };

  readonly tasks = createTasksSurface(this.request.bind(this));

  progress = (project: string, input: Record<string, unknown>) =>
    this.request<Record<string, unknown>>(
      "POST",
      `/api/v1/projects/${encodeURIComponent(project)}/progress-updates`,
      input,
    );

  record = (project: string, input: AgentRecordCreateInput) =>
    this.request<RecordCreateReceipt>(
      "POST",
      `/api/v1/projects/${encodeURIComponent(project)}/records`,
      input,
    );

  recordAsUser = (project: string, input: UserRecordCreateInput) =>
    this.request<RecordCreateReceipt>(
      "POST",
      `/api/v1/projects/${encodeURIComponent(project)}/ui/records`,
      input,
    );

  search = (query: string, project?: string, limit = 20, cursor?: string) => {
    if (!project) {
      return this.request<SearchPage>(
        "GET",
        `/api/v1/search${queryString({ query, limit, cursor })}`,
      );
    }
    return this.request<SearchPage>(
      "GET",
      `/api/v1/projects/${encodeURIComponent(project)}/search${queryString({ query, limit, cursor })}`,
    );
  };

  /** 不给 `since` 是最新的一页；给了就是从那个序号往后的一页（最早的在前面取）。 */
  events = (project: string, since?: number, limit = 50, types: string[] = []) =>
    this.request<Record<string, unknown>>(
      "GET",
      `/api/v1/projects/${encodeURIComponent(project)}/events${queryString({ since, limit, types: types.join(",") })}`,
    );

  doctor = () => this.request<SystemStatus>("GET", "/api/v1/system/status");
}
