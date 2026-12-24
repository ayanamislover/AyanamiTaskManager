import type {
  AyanamiClient,
  RegisteredProject as ClientRegisteredProject,
} from "@ayanami-task/client";
import type { LanguageBridge } from "./i18n/index.js";

export type SidebarProject = Pick<ClientRegisteredProject, "id" | "code" | "name" | "lifecycle">;

export type Route =
  | "overview"
  | "projects"
  | "my"
  | "quick"
  | "blockers"
  | "shelf"
  | "agents"
  | "timeline"
  | "knowledge"
  | "vault"
  | "settings"
  | `project:${string}`;

export type Notify = (message: string) => void;
export type Theme = "light" | "dark";
export type NotificationMode = "ALL" | "CRITICAL" | "OFF";
export type AgentIntegrationState = "NOT_INSTALLED" | "INSTALLED" | "NEEDS_UPDATE" | "MODIFIED";
export type AgentIntegrationAction = "PREVIEW" | "INSTALL" | "UPDATE" | "REPAIR" | "UNINSTALL";
export type McpClient = "CODEX" | "CLAUDE" | "CLAUDE_CODE" | "KIMI_CODE";

export type McpProfileSwitchResult = {
  enabled: boolean;
  status: "APPLIED";
  restartRequired: boolean;
  clients: Array<{
    client: McpClient;
    target: string;
    status: "SKIPPED" | "UPDATED" | "FAILED" | "ROLLED_BACK" | "ROLLBACK_FAILED";
    error?: string;
  }>;
};

export type UpdateStatus = {
  phase: "CHECK" | "DOWNLOAD" | "VERIFY" | "INSTALL" | "READY";
  outcome: "IN_PROGRESS" | "SUCCESS" | "ERROR" | "SKIPPED";
  code: string;
  message: string;
  action: string;
  at: string;
  version: string | null;
};

export type AgentIntegrationReport = {
  client: McpClient;
  mcpInstalled: boolean;
  repairError: string | null;
  sharesRuleAndSkillsWith: "CLAUDE" | null;
  cliAvailable: boolean;
  rule: { state: AgentIntegrationState; path: string; version: number | null };
  skills: {
    state: AgentIntegrationState;
    skills: Array<{ name: string; state: AgentIntegrationState; version: number | null }>;
  };
};

export type McpBridgeObservation = {
  sampledAt: string;
  metric: "PRIVATE_BYTES";
  totalPrivateBytes: number;
  bridges: Array<{
    pid: number;
    ownerPid: number | null;
    ownerName: string;
    startedAt: string;
    privateBytes: number;
  }>;
};

/** 宿主里服务走到了哪一步。 */
export type DataSourceState =
  | {
      /** 只有 2.x 的数据（ATM-D-806）：不服务、不动文件，要用户先装 `version` 转换一次。 */
      state: "LEGACY_DATA";
      reason: string;
      version: string;
      dataDir: string;
    }
  | { state: "STARTING" | "SERVING" | "UNAVAILABLE" }
  | {
      /** 已发布的库读不出（W8f-3）：不服务、不动文件，等用户退出后运行 `command`（atm.exe 的完整路径）。 */
      state: "DAMAGED";
      generation: string;
      reason: string;
      command: string;
      dataDir: string;
      /** `N\backups\` 下的整库备份，最新的在前（W8h）；宿主还在核对时为 null。 */
      backups: DamagedBackup[] | null;
      /** 列不出备份时的原因（原文）。 */
      backupsError: string | null;
    };

/** 恢复页上的一份整库备份。`recover --offline` 默认用第一份 `USABLE` 的。 */
export type DamagedBackup = {
  id: string;
  kind: string;
  createdAt: string;
  status: "USABLE" | "UNUSABLE";
  problem: string | null;
};

export type DesktopBridge = {
  setAutoLaunch?: (enabled: boolean) => Promise<boolean>;
  getAutoLaunch?: () => Promise<boolean>;
  getUpdateStatus?: () => Promise<UpdateStatus | null>;
  checkForUpdates?: () => Promise<UpdateStatus | null>;
  /** 安装已就绪的本地更新：应用会关闭，装好后带窗口重新打开。 */
  applyUpdate?: () => Promise<UpdateStatus | null>;
  getMcpConfigs?: () => Promise<{
    streamableHttp: string;
    stdio: string;
    generic: string;
    agentRule: string;
  }>;
  getMcpBridges?: () => Promise<McpBridgeObservation>;
  getMemoryProfile?: () => Promise<boolean>;
  setMemoryProfile?: (enabled: boolean) => Promise<McpProfileSwitchResult>;
  installMcp?: (client: McpClient) => Promise<{ path: string; backupPath: string | null }>;
  getAgentIntegrations?: () => Promise<AgentIntegrationReport[]>;
  manageAgentIntegration?: (
    client: McpClient,
    action: AgentIntegrationAction,
  ) => Promise<{
    report: AgentIntegrationReport;
    preview: { current: string; proposed: string } | null;
  }>;
  copyText?: (text: string) => Promise<boolean>;
  onNavigate?: (listener: (route: string) => void) => () => void;
  getDataSource?: () => Promise<DataSourceState>;
  onDataSourceChange?: (listener: (state: DataSourceState) => void) => () => void;
} & LanguageBridge;

export type AyanamiTaskManagerProps = {
  client: AyanamiClient;
  desktop?: DesktopBridge;
  brandLogoSrc?: string;
};
