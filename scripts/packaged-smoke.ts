// 先于一切：这里拉起的宿主窗口不抢焦点、压在最底层（scripts/test-windows.ts）。
import "./test-windows.js";
import { agentFetch } from "./agent-fetch.js";
import { binariesOf } from "./candidate-binaries.js";
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdir, readFile, rm, utimes, writeFile } from "node:fs/promises";
import { existsSync, readFileSync, rmSync } from "node:fs";
import { dirname, join, resolve, sep } from "node:path";
import { Client as McpClient } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport } from "@modelcontextprotocol/sdk/client/stdio.js";
import { chromium, type Browser, type Page } from "@playwright/test";
import {
  applyRunRestore,
  loginItemRestorePlan,
  readRunEntries,
  readRunSnapshot,
} from "./login-item-guard.js";
import { assertSandboxDataDir } from "./smoke-host.js";
import {
  buildAgentDocumentationManifest,
  compareAgentDocumentationManifests,
} from "../apps/desktop/src/agent-documentation.js";
import { buildStampedSourceManifest } from "../apps/desktop/src/agent-documentation-manifest.js";
import { readAgentGuideBuild } from "../apps/desktop/src/agent-guide-stamp.js";
import {
  MCP_RUNTIME_LINK,
  MCP_SHIM_FILENAME,
  mcpLaunch,
  type McpProfile,
} from "../apps/desktop/src/mcp-launch.js";
import { rendererRequest } from "./renderer-user-request.js";
import { reclaimSmokeWorkspaces } from "./smoke-workspace.js";
import { powershellArgs } from "./windows-text.js";
import { languageArg, withLanguage } from "./language-env.js";

type Runtime = {
  endpoint: string;
  token: string;
  pid: number;
  instanceId: string;
  version: string;
  startedAt: string;
};
type RunningApp = { child: ChildProcess; stderr: string[] };
type RecordedMcpLaunch = { command: string; args: string[]; env: Record<string, string> };

const root = process.cwd();
const sourceVersion = (
  JSON.parse(readFileSync(join(root, "package.json"), "utf8")) as { version: string }
).version;
/**
 * 被测的宿主。默认是烟测包（package-native --smoke，宿主带 smoke feature：WebView2 开 CDP、
 * 接受 --smoke-quit）就地便携运行；distribution-smoke 用它指向安装后的入口。
 */
const executable = resolve(
  process.env.ATM_PACKAGED_EXE ??
    join(root, "output", "package-smoke", `app-${sourceVersion}`, "AyanamiTaskManager.exe"),
);
/** portable：版本目录就地运行；installed：经 atm-setup 安装，入口是安装根的启动器。 */
const layout = process.env.ATM_SMOKE_LAYOUT === "installed" ? "installed" : "portable";
const appDir = layout === "installed" ? null : dirname(executable);
/** 安装态的入口是安装根的启动器；当前版本目录由 app.json 指向。 */
function currentAppDir(): string {
  if (appDir) return appDir;
  const pointer = JSON.parse(readFileSync(join(dirname(executable), "app.json"), "utf8")) as {
    current: string;
  };
  return join(dirname(executable), `app-${pointer.current}`);
}
const packagedResourcesRoot = join(currentAppDir(), "resources");
/** 自启动登记的入口：安装态是安装根的启动器（就是 executable），便携态是本目录的宿主。 */
const AUTOSTART_VALUE = "com.squirrel.AyanamiTaskManagerDesktop.AyanamiTaskManager";
const outputDir = join(root, "output");
// 数据根在启动前会被整棵清掉：显式覆盖值也必须是 output/ 下的沙箱，不能是（或经 junction 接到）
// 真实数据根与安装。
const dataDir = assertSandboxDataDir(
  process.env.ATM_SMOKE_DATA_DIR ?? join(outputDir, "packaged-smoke-data"),
);
const reportPath = resolve(
  process.env.ATM_SMOKE_REPORT ?? join(outputDir, "packaged-smoke-report.json"),
);
// IME helpers may outlive the app and retain log handles under the synthetic USERPROFILE.
// Each invocation needs a fresh home; never delete a previous run's still-open helper files.
// Older homes are reclaimed on startup instead: see reclaimSmokeWorkspaces.
const agentConfigPrefix = "packaged-smoke-agent-config-";
const agentConfigRoot = resolve(join(outputDir, `${agentConfigPrefix}${randomUUID()}`));
const smokeHome = join(agentConfigRoot, "Home");
// 与真实 profile 同样的相对位置：smoke 宿主的 Agent 接入按 ATM_SMOKE_CORE_USERPROFILE 推出
// AppData\Roaming / AppData\Local（host/src/agents.rs），Claude Desktop 的配置在前者。
const smokeAppData = join(smokeHome, "AppData", "Roaming");
const smokeLocalAppData = join(smokeHome, "AppData", "Local");
const codexConfigPath = join(smokeHome, ".codex", "config.toml");
const claudeConfigPath = join(smokeAppData, "Claude", "claude_desktop_config.json");
const kimiConfigPath = join(smokeHome, ".kimi-code", "mcp.json");
/**
 * 3.0 根 N：3.x 是单进程，宿主自己就是服务，运行文件（daemon.json、daemon.lock、host.json）、
 * WebView 数据与 lifecycle / host 日志都在这里。显式指到合成 LOCALAPPDATA 下（与产品默认的相对位置
 * 一样），继承来的 ATM3_DATA_DIR 一律不用。dataDir 是 2.x 根 L：转换的来源、Agent 文档与 current 链接。
 */
const v3Dir = join(smokeLocalAppData, "AyanamiTaskManager3");
const runtimePath = join(v3Dir, "runtime", "daemon.json");
const hostileInheritedTokenOverride = "packaged-smoke-inherited-token-must-be-ignored";
const inheritedEnvironment = Object.fromEntries(
  Object.entries(process.env).filter((entry): entry is [string, string] => entry[1] !== undefined),
);
const smokeEnvironment = withLanguage(
  {
    ...inheritedEnvironment,
    ATM_DATA_DIR: dataDir,
    ATM3_DATA_DIR: v3Dir,
    AYANAMI_TASK_TOKEN: hostileInheritedTokenOverride,
    ATM_PACKAGED_SMOKE: "1",
    ATM_SMOKE_MCP_CONFIG_REPAIR: "1",
    ATM_SMOKE_AGENT_CONFIG_ROOT: agentConfigRoot,
    HOME: smokeHome,
    USERPROFILE: smokeHome,
    APPDATA: smokeAppData,
    LOCALAPPDATA: smokeLocalAppData,
  },
  languageArg(),
);
/**
 * 宿主进程用的环境：WebView2 在合成的 USERPROFILE 下起不来，宿主保留真实 profile；
 * smoke 构建的宿主用 ATM_SMOKE_CORE_USERPROFILE 作 Agent 接入的 home（agents.rs），
 * Agent 配置仍落在合成 home 里。
 */
const hostEnvironment = {
  ...smokeEnvironment,
  HOME: inheritedEnvironment.HOME ?? inheritedEnvironment.USERPROFILE ?? smokeHome,
  USERPROFILE: inheritedEnvironment.USERPROFILE ?? smokeHome,
  ATM_SMOKE_CORE_USERPROFILE: smokeHome,
};
const checks: Array<{ name: string; passed: boolean; detail?: string }> = [];
/** 3.0 写进 Agent 配置的两个档位（agents/src/lib.rs `enabled_profiles`）；actions 只是给旧配置留的别名。 */
type WrittenProfile = Exclude<McpProfile, "actions">;
let recordedAgentProfiles: Record<WrittenProfile, RecordedMcpLaunch> | null = null;

function check(name: string, condition: unknown, detail?: string): asserts condition {
  checks.push({ name, passed: Boolean(condition), ...(detail === undefined ? {} : { detail }) });
  if (!condition) throw new Error(`${name}：${detail ?? "未通过"}`);
}

function delay(milliseconds: number): Promise<void> {
  return new Promise((resolveDelay) => setTimeout(resolveDelay, milliseconds));
}

// 写入回执契约的标记段。3.0 起由 atm-http 的 tests/docs.rs 从 Rust 的表生成，并与仓库里的 Guide 逐字节核对
// （W4j-3，ATM-D-386）；这里核对装出去的三份文档里这一段与源码仓库的 Guide 逐字一致。
const MUTATION_ACK_DOCUMENTATION_BEGIN = "<!-- MUTATION_ACK_CONTRACT:BEGIN -->";
const MUTATION_ACK_DOCUMENTATION_END = "<!-- MUTATION_ACK_CONTRACT:END -->";

function mutationAcknowledgementSection(content: string): string | null {
  const start = content.indexOf(MUTATION_ACK_DOCUMENTATION_BEGIN);
  const end = content.indexOf(MUTATION_ACK_DOCUMENTATION_END);
  return start < 0 || end < start
    ? null
    : content.slice(start, end + MUTATION_ACK_DOCUMENTATION_END.length);
}

async function waitUntil<T>(read: () => Promise<T | null>, timeoutMs = 30_000): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let lastError: unknown;
  while (Date.now() < deadline) {
    try {
      const value = await read();
      if (value !== null) return value;
    } catch (error) {
      lastError = error;
    }
    await delay(100);
  }
  throw lastError ?? new Error(`等待 ${timeoutMs}ms 超时`);
}

// smoke 宿主让 WebView2 以 --remote-debugging-port=0 启动，Chromium 把实际端口写在
// WebView2 用户数据目录（N\webview）下——不猜端口。
const devToolsPortFile = join(v3Dir, "webview", "EBWebView", "DevToolsActivePort");

function startApp(): RunningApp {
  rmSync(devToolsPortFile, { force: true });
  const child = spawn(executable, ["--background"], {
    cwd: root,
    env: hostEnvironment,
    windowsHide: true,
    stdio: ["ignore", "ignore", "pipe"],
  });
  const stderr: string[] = [];
  child.stderr?.on("data", (chunk: Buffer) => {
    stderr.push(chunk.toString("utf8"));
    if (stderr.length > 20) stderr.shift();
  });
  return { child, stderr };
}

type AgentTask = { key: string; title: string; status: string; version: number };
type KnowledgeEntry = {
  id: string;
  revisionId: string;
  revision: number;
  version: number;
  bodyMarkdown: string;
};

/**
 * 以 Agent 身份调 3.x 的 Agent HTTP（daemon.json 里的 Agent 凭证）。形状按 3.x 的 Agent 面：
 * 写入回信封（`result` 里才是对象），列表包一层（`{projects}`、`{backups}`），分页是 `items` +
 * `has_more`。界面走的 ui-bridge 仍按 2.0 的形状应答，那是另一条路（user）。
 */
type AgentApi = {
  request<T = any>(
    method: string,
    path: string,
    body?: unknown,
  ): Promise<{ status: number; body: T }>;
  tasks(project: string): Promise<AgentTask[]>;
};

function agentApi(runtime: { endpoint: string; token: string }): AgentApi {
  const request = async (method: string, path: string, body?: unknown) => {
    const response = await agentFetch(`${runtime.endpoint}${path}`, {
      method,
      headers: {
        authorization: `Bearer ${runtime.token}`,
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    const text = await response.text();
    return { status: response.status, body: text ? JSON.parse(text) : null };
  };
  return {
    request,
    async tasks(project) {
      const page = await request(
        "GET",
        `/api/v1/projects/${encodeURIComponent(project)}/work-items?limit=100`,
      );
      if (page.status !== 200 || page.body?.has_more !== false || !Array.isArray(page.body.items))
        throw new Error(
          `任务列表读取失败：${page.status} ${JSON.stringify(page.body).slice(0, 300)}`,
        );
      return page.body.items as AgentTask[];
    },
  };
}

type UserPath = {
  page: Page;
  request<T = any>(
    method: string,
    path: string,
    body?: unknown,
  ): Promise<{ status: number; body: T }>;
  close(): Promise<void>;
};

/**
 * 以用户身份调用（ATM-T-0503 / 0509）。daemon.json 里只有 Agent 凭证，用户专属路由必须
 * 走界面真正走的那条路：renderer → 宿主注入的 runtimeRequest → core 代为注入内存里的
 * 用户凭证。这里经 CDP 在已打包应用的 renderer 里调 runtimeRequest，用户凭证始终不离开
 * core；烟测也不需要、也拿不到它。
 *
 * 后台启动的宿主没有窗口：先像用户再点一次入口那样发 SHOW（第二实例），窗口和 WebView 才建。
 */
async function connectUserRenderer(): Promise<UserPath> {
  const show = spawn(executable, [], {
    cwd: root,
    env: hostEnvironment,
    stdio: "ignore",
    windowsHide: true,
  });
  await waitForExit(show, 10_000);
  const port = await waitUntil(async () => {
    if (!existsSync(devToolsPortFile)) return null;
    const value = Number((await readFile(devToolsPortFile, "utf8")).split(/\r?\n/u)[0]);
    return Number.isInteger(value) && value > 0 ? value : null;
  });
  const browser: Browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
  try {
    const page = await waitUntil(async () => {
      const pages = browser.contexts().flatMap((context) => context.pages());
      return pages.find((candidate) => !candidate.url().startsWith("devtools:")) ?? null;
    });
    return {
      page,
      request: (method, path, body) => rendererRequest(page, method, path, body),
      close: () => browser.close(),
    };
  } catch (error) {
    await browser.close().catch(() => undefined);
    throw error;
  }
}

async function waitForRuntime(app: RunningApp): Promise<Runtime> {
  return waitUntil(async () => {
    if (app.child.exitCode !== null)
      throw new Error(`应用提前退出（${app.child.exitCode}）：${app.stderr.join("")}`);
    if (!existsSync(runtimePath)) return null;
    const runtime = JSON.parse(await readFile(runtimePath, "utf8")) as Runtime;
    const response = await agentFetch(`${runtime.endpoint}/api/v1/system/status`, {
      headers: { authorization: `Bearer ${runtime.token}` },
    });
    return response.ok ? runtime : null;
  });
}

function recordedLaunch(value: unknown, label: string): RecordedMcpLaunch {
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error(`${label} 不是对象`);
  const object = value as Record<string, unknown>;
  if (typeof object.command !== "string") throw new Error(`${label}.command 缺失`);
  if (!Array.isArray(object.args) || object.args.some((entry) => typeof entry !== "string"))
    throw new Error(`${label}.args 不是字符串数组`);
  const envObject = object.env;
  if (!envObject || typeof envObject !== "object" || Array.isArray(envObject))
    throw new Error(`${label}.env 缺失`);
  const env = Object.fromEntries(
    Object.entries(envObject as Record<string, unknown>).map(([key, entry]) => {
      if (typeof entry !== "string") throw new Error(`${label}.env.${key} 不是字符串`);
      return [key, entry];
    }),
  );
  return { command: object.command, args: object.args as string[], env };
}

async function waitForPackagedAgentProfiles(): Promise<Record<WrittenProfile, RecordedMcpLaunch>> {
  return waitUntil(async () => {
    if (!existsSync(codexConfigPath) || !existsSync(claudeConfigPath)) return null;
    const kimi = JSON.parse(await readFile(kimiConfigPath, "utf8")) as Record<string, any>;
    const kimiServers = (kimi.mcpServers ?? {}) as Record<string, Record<string, unknown>>;
    if (!kimiServers["ayanami-task-manager-core"]) return null;
    const codex = await readFile(codexConfigPath, "utf8");
    const claude = JSON.parse(await readFile(claudeConfigPath, "utf8")) as Record<string, any>;
    const servers = claude.mcpServers as Record<string, unknown> | undefined;
    const core = servers?.["ayanami-task-manager-core"];
    const memory = servers?.["ayanami-task-manager-memory"];
    // 修复要把种下的旧 actions 档位一起去掉（3.0 只写 core + memory；atm_task_patch 已在 core 里）。
    if (!core || !memory || servers?.["ayanami-task-manager-actions"]) return null;

    check(
      "打包应用迁移 Codex 旧单入口及子表",
      !codex.includes('mcp_servers."ayanami-task-manager"') &&
        !codex.includes("LEGACY_ENV_MUST_DISAPPEAR") &&
        codex.includes('mcp_servers."ayanami-task-manager-core"') &&
        codex.includes('mcp_servers."ayanami-task-manager-memory"') &&
        !codex.includes('mcp_servers."ayanami-task-manager-actions"'),
      codex,
    );
    // Kimi 的两个档位要和 Claude 那边写下的启动方式完全一致（同一个 atm-mcp、同一组参数与环境），
    // 无关 server 要逐字段原样保留，而不只是「还在」。
    const sameLaunch = (left: unknown, right: unknown) => {
      const pick = (value: unknown) => {
        const entry = (value ?? {}) as Record<string, unknown>;
        return JSON.stringify([entry.command, entry.args ?? [], entry.env ?? {}]);
      };
      return pick(left) === pick(right);
    };
    check(
      "打包应用迁移 Kimi Code：core / memory 写明 stdio 且启动方式与 Claude 一致，旧单入口与 actions 删除，保留无关 server 与顶层键",
      kimi.theme === "keep-top-level" &&
        JSON.stringify(kimiServers.other) ===
          JSON.stringify({ transport: "stdio", command: "keep.exe", args: [] }) &&
        !kimiServers["ayanami-task-manager"] &&
        !kimiServers["ayanami-task-manager-actions"] &&
        (["core", "memory"] as const).every((profile) => {
          const entry = kimiServers[`ayanami-task-manager-${profile}`];
          return (
            entry?.transport === "stdio" &&
            sameLaunch(entry, servers?.[`ayanami-task-manager-${profile}`])
          );
        }),
      JSON.stringify(kimi),
    );
    check(
      "打包应用迁移 Claude Desktop（旧单入口与 actions 删除）且保留无关 server",
      Boolean(servers?.other) && !servers?.["ayanami-task-manager"],
      JSON.stringify(servers),
    );
    return {
      core: recordedLaunch(core, "Claude core"),
      memory: recordedLaunch(memory, "Claude memory"),
    };
  });
}

function installedProfileLaunch(profile: McpProfile): RecordedMcpLaunch {
  if (!recordedAgentProfiles) throw new Error("打包 Agent 配置尚未读回");
  if (profile !== "actions") return recordedAgentProfiles[profile];
  // 还没更新的旧配置写的是同一个 shim 加 --profile actions：3.0 把它当 core 的别名接着服务。
  const core = recordedAgentProfiles.core;
  return { ...core, args: ["--profile", "actions"] };
}

async function waitForExit(child: ChildProcess, timeoutMs = 15_000): Promise<number | null> {
  if (child.exitCode !== null) return child.exitCode;
  return Promise.race([
    new Promise<number | null>((resolveExit) => child.once("exit", (code) => resolveExit(code))),
    delay(timeoutMs).then(() => null),
  ]);
}

async function stopApp(app: RunningApp): Promise<void> {
  if (app.child.exitCode !== null) return;
  const request = spawn(executable, ["--smoke-quit"], {
    cwd: root,
    env: hostEnvironment,
    windowsHide: true,
    stdio: "ignore",
  });
  await waitForExit(request, 5_000);
  const exitCode = await waitForExit(app.child);
  if (exitCode === null) {
    app.child.kill();
    throw new Error(`应用未能干净退出：${app.stderr.join("")}`);
  }
  await waitUntil(async () => (existsSync(runtimePath) ? null : true), 5_000);
}

/**
 * MCP 客户端盯的是它直接拉起的那个进程：那个进程一退，客户端就判定 server 挂了，
 * 哪怕响应已经从继承的管道回来过。
 *
 * 1.0.11 把 command 改成 Squirrel 的启动壳（路径不带版本号，看着更对），而那是给
 * GUI 用的 launcher：拉起真实 exe 之后自己就退出。实测 +5542ms 退出、code 0。
 * 当时验了握手、没验寿命，于是得到「测着是通的、用起来是断的」——用户那边每开一次
 * 会话报一次错。
 *
 * 所以这条单独验寿命：保持 stdin 打开、什么都不发，看它到点还在不在。
 */
const windowsPowerShell = join(
  process.env.SystemRoot ?? "C:\\Windows",
  "System32",
  "WindowsPowerShell",
  "v1.0",
  "powershell.exe",
);

/** Windows PowerShell 5.1 默认 STA，剪贴板 API 要求 STA；正文一律走 base64，免得代码页把中文搅坏。 */
function clipboard(script: string, input?: string): string {
  const result = spawnSync(
    windowsPowerShell,
    powershellArgs(`Add-Type -AssemblyName System.Windows.Forms; ${script}`, ["-STA"]),
    { encoding: "utf8", windowsHide: true, ...(input === undefined ? {} : { input }) },
  );
  if (result.status !== 0) throw new Error(`CLIPBOARD_${String(result.status)}: ${result.stderr}`);
  return result.stdout.trim();
}

const CLIPBOARD_SNAPSHOT =
  "$d = [Windows.Forms.Clipboard]::GetDataObject(); $f = @(); if ($d) { $f = @($d.GetFormats()) }; " +
  "if ($f.Count -eq 0) { 'EMPTY' } " +
  "elseif (@($f | Where-Object { $_ -notmatch '^(System\\.String|UnicodeText|Text|OEMText|Locale)$' }).Count -eq 0) " +
  "{ 'TEXT:' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes([Windows.Forms.Clipboard]::GetText())) } " +
  "else { 'OTHER' }";

/** 宿主丢弃不合规的桥消息、不回应：以「限时内没有结果」加宿主日志里的拒绝记录为准。 */
async function rejectedByHost(
  call: (method: string, ...args: unknown[]) => Promise<unknown>,
  method: string,
  ...args: unknown[]
): Promise<boolean> {
  const logPath = join(v3Dir, "logs", "host.log");
  const before = existsSync(logPath) ? readFileSync(logPath, "utf8").length : 0;
  const settled = await Promise.race([
    call(method, ...args).then(
      () => "resolved",
      () => "rejected",
    ),
    delay(1_500).then(() => "pending"),
  ]);
  const logged = existsSync(logPath)
    ? readFileSync(logPath, "utf8").slice(before).includes("renderer message rejected: Arguments")
    : false;
  return settled === "pending" && logged;
}

/**
 * DesktopBridge 的其余能力（ATM-T-0539）。e2e 跑在网页和假桥上，只有这里经真实的
 * renderer → 宿主 → core 走一遍。core 的 home、APPDATA、LOCALAPPDATA 都在烟测目录里，
 * Agent 配置写进的是合成目录；Claude Code 走 claude CLI，不在这里装。会碰用户桌面的两项：
 * 资源管理器只验参数校验，不真的打开；剪贴板先存后还，原内容不是纯文本就不动它。
 */
async function checkBridgeParity(
  call: (method: string, ...args: unknown[]) => Promise<any>,
): Promise<void> {
  const checked = (await call("checkForUpdates")) as Record<string, unknown> | null;
  const status = (await call("getUpdateStatus")) as Record<string, unknown> | null;
  if (layout === "portable") {
    check(
      "便携版检查更新：明确报不参与自动更新",
      checked?.code === "UPDATE_UNSUPPORTED" && status?.code === "UPDATE_UNSUPPORTED",
      JSON.stringify(checked),
    );
    const applied = (await call("applyUpdate")) as Record<string, unknown> | null;
    check(
      "便携版点「立即更新」不会起安装",
      applied?.code === "UPDATE_UNSUPPORTED",
      JSON.stringify(applied),
    );
  } else {
    check(
      "安装版检查更新经桥返回状态",
      typeof checked?.code === "string" && typeof status?.code === "string",
      JSON.stringify(checked),
    );
  }

  // streamableHttp 里带着 Agent 凭证：只核结构与路径，内容不进报告。
  const configs = (await call("getMcpConfigs")) as Record<string, string>;
  const stdio = JSON.parse(configs?.stdio ?? "{}") as {
    mcpServers?: Record<string, { command?: string; args?: string[] }>;
  };
  const stdioCore = stdio.mcpServers?.["ayanami-task-manager-core"];
  check(
    "getMcpConfigs 给出指向原生 shim 的 stdio 配置，且 stdio 配置不含凭证",
    typeof stdioCore?.command === "string" &&
      stdioCore.command.toLowerCase().endsWith("\\atm-mcp.exe") &&
      stdioCore.args?.join(" ") === "--profile core" &&
      !configs.stdio!.includes("Bearer") &&
      typeof configs.streamableHttp === "string",
    stdioCore?.command ?? Object.keys(configs ?? {}).join(","),
  );
  const bridges = (await call("getMcpBridges")) as Record<string, unknown>;
  check(
    "getMcpBridges 返回进程观测",
    bridges?.metric === "PRIVATE_BYTES" && Array.isArray(bridges.bridges),
    JSON.stringify(bridges).slice(0, 300),
  );

  const memory = (await call("getMemoryProfile")) as unknown;
  check("getMemoryProfile 返回布尔值", typeof memory === "boolean", String(memory));
  const switched = (await call("setMemoryProfile", memory)) as Record<string, any>;
  check(
    "setMemoryProfile 按原值重写一遍，各客户端都没有失败",
    switched?.enabled === memory &&
      Array.isArray(switched.clients) &&
      switched.clients.every(
        (entry: { status: string }) => entry.status === "UPDATED" || entry.status === "SKIPPED",
      ),
    JSON.stringify(switched?.clients ?? switched),
  );

  const installed = (await call("installMcp", "CODEX")) as { path?: string };
  check(
    "installMcp 把 Codex 配置写进合成 home",
    typeof installed?.path === "string" &&
      resolve(installed.path).toLowerCase() === resolve(codexConfigPath).toLowerCase() &&
      readFileSync(codexConfigPath, "utf8").includes('mcp_servers."ayanami-task-manager-core"'),
    installed?.path ?? JSON.stringify(installed),
  );
  const integrations = (await call("getAgentIntegrations")) as Array<Record<string, any>>;
  check(
    "getAgentIntegrations 报告四个客户端",
    Array.isArray(integrations) &&
      ["CODEX", "CLAUDE", "CLAUDE_CODE", "KIMI_CODE"].every((client) =>
        integrations.some((entry) => entry.client === client),
      ) &&
      integrations.find((entry) => entry.client === "CODEX")?.mcpInstalled === true,
    JSON.stringify(integrations?.map((entry) => [entry.client, entry.mcpInstalled])),
  );
  const preview = (await call("manageAgentIntegration", "CODEX", "PREVIEW")) as unknown;
  check("manageAgentIntegration 预览经桥返回", preview !== null && preview !== undefined);

  // 3.0 的桥上没有 showItemInFolder（host/src/bridge.rs：页面送来的路径到不了宿主）：调用当场失败。
  const showItem = await call("showItemInFolder", "C:\\").then(
    () => "resolved",
    (error: unknown) => String(error),
  );
  check(
    "3.0 桥上没有 showItemInFolder",
    showItem !== "resolved" && /is not a function|undefined/u.test(showItem),
    showItem,
  );
  check("copyText 拒绝非字符串参数", await rejectedByHost(call, "copyText", { text: "x" }));

  const snapshot = clipboard(CLIPBOARD_SNAPSHOT);
  if (snapshot === "OTHER") {
    check("copyText 写入剪贴板（剪贴板里有非文本内容，为不破坏它而跳过）", true, "skipped");
    return;
  }
  const marker = `ATM packaged smoke ${randomUUID()}`;
  try {
    const copied = await call("copyText", marker);
    const read = clipboard(
      "[Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes([Windows.Forms.Clipboard]::GetText()))",
    );
    check(
      "copyText 经宿主写入系统剪贴板",
      copied === true && Buffer.from(read, "base64").toString("utf8") === marker,
    );
  } finally {
    // 只在剪贴板里还是本轮写的标记时才还原：期间用户复制了别的，就留着用户的。
    const current = clipboard(
      "[Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes([Windows.Forms.Clipboard]::GetText()))",
    );
    if (Buffer.from(current, "base64").toString("utf8") === marker) {
      if (snapshot === "EMPTY") clipboard("[Windows.Forms.Clipboard]::Clear()");
      else
        clipboard(
          "$b = [Console]::In.ReadToEnd().Trim(); " +
            "[Windows.Forms.Clipboard]::SetText([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($b)))",
          snapshot.slice("TEXT:".length),
        );
    }
  }
}

/**
 * 「atm-mcp.exe 唤醒路径」：应用完全退出后，Agent 发来的第一个请求要由 shim 拉起同目录的
 * 宿主（--background --agent-wake），等发布后完成握手；core 的生命周期日志记下这是一次唤醒。
 */
async function checkShimWakesApp(): Promise<void> {
  // 被唤醒的实例不是烟测自己拉起的子进程：断言失败也要经 --smoke-quit 让它退出，不留进程。
  let wokenGone = false;
  try {
    const tools = await packagedProfileTools("core");
    check("应用退出后 shim 唤醒宿主并完成握手", tools.includes("atm_begin"), tools.join(","));
    const lifecycle = join(v3Dir, "logs", "lifecycle.ndjson");
    const startups = readFileSync(lifecycle, "utf8")
      .split(/\r?\n/u)
      .filter(Boolean)
      .map((line) => JSON.parse(line) as Record<string, unknown>)
      .filter((entry) => entry.event === "startup");
    check(
      "被唤醒的实例以 --background --agent-wake 启动",
      startups.at(-1)?.agentWake === true && startups.at(-1)?.background === true,
      JSON.stringify(startups.at(-1)),
    );
  } finally {
    // 运行文件在 Withdrawn 时就删了，进程还要再过一会儿才退、才放开单实例管道；只等文件消失，
    // 紧接着的下一次启动会被当成第二个实例转交给它、自己以 0 退出（W8d-5 全链实测）。按 pid 等到进程没了。
    const woken = existsSync(runtimePath)
      ? (JSON.parse(readFileSync(runtimePath, "utf8")) as Runtime).pid
      : null;
    const quit = spawn(executable, ["--smoke-quit"], {
      cwd: root,
      env: hostEnvironment,
      windowsHide: true,
      stdio: "ignore",
    });
    await waitForExit(quit, 5_000);
    await waitUntil(
      async () => (existsSync(runtimePath) || (woken !== null && alive(woken)) ? null : true),
      15_000,
    ).catch(() => undefined);
    wokenGone = woken !== null && !alive(woken);
  }
  check("唤醒的实例经 --smoke-quit 退出", !existsSync(runtimePath) && wokenGone);
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

async function checkMcpProcessOutlivesHandshake(): Promise<void> {
  const launch = installedProfileLaunch("core");
  const child = spawn(launch.command, launch.args, {
    cwd: root,
    env: withLanguage({ ...smokeEnvironment, ...launch.env }, languageArg()),
    windowsHide: true,
    stdio: ["pipe", "pipe", "pipe"],
  });
  let exitedAfterMs: number | null = null;
  const started = Date.now();
  child.once("exit", () => (exitedAfterMs = Date.now() - started));
  child.stdin?.write(
    `${JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: {
        protocolVersion: "2024-11-05",
        capabilities: {},
        clientInfo: { name: "packaged-smoke", version: "1.0.0" },
      },
    })}\n`,
  );
  // 门槛取 9 秒：启动壳那次是 5.5 秒退的，留足余量又不至于把烟测拖长。
  await delay(9_000);
  const alive = exitedAfterMs === null;
  child.kill();
  check(
    "MCP 进程在握手后仍然存活",
    alive,
    alive ? launch.command : `${launch.command} 在 +${String(exitedAfterMs)}ms 就退出了`,
  );
}

async function createThroughPackagedMcp(
  project: string,
  title: string,
  opId: string,
): Promise<{ session: string; created: Record<string, unknown> }> {
  // 直接用应用写进 Agent 配置的那一份，不再自己拼。原先这里拼的是
  // dirname(executable)/resources/mcp-stdio.cjs——于是烟测证明的是「桥能跑」，
  // 从来没证明过「配置里写的那条路径能跑」。配置钉在 app-1.0.3 上一路留到 1.0.10，
  // 每一轮烟测都是绿的。
  const launch = installedProfileLaunch("core");
  const transport = new StdioClientTransport({
    command: launch.command,
    args: launch.args,
    cwd: root,
    env: withLanguage({ ...smokeEnvironment, ...launch.env }, languageArg()),
    stderr: "pipe",
  });
  const stderr: string[] = [];
  transport.stderr?.on("data", (chunk: Buffer) => stderr.push(chunk.toString("utf8")));
  const client = new McpClient({ name: "packaged-smoke", version: "1.0.0" });
  try {
    await client.connect(transport);
    const begun = await client.callTool({
      name: "atm_begin",
      arguments: {
        project_code: project,
        mode: "project",
        agent_id: "packaged-smoke",
        client_kind: "release-smoke",
      },
    });
    const session = String((begun.structuredContent as Record<string, unknown>).session);
    const created = await client.callTool({
      name: "atm_task_create",
      arguments: {
        project,
        session,
        op_id: opId,
        items: [{ client_ref: opId, title, status: "READY", acceptance: ["打包环境可读取"] }],
      },
    });
    check(
      `MCP stdio 创建任务 ${title}`,
      (created.structuredContent as Record<string, unknown>).ok === true,
      stderr.join(""),
    );
    return { session, created: created.structuredContent as Record<string, unknown> };
  } catch (error) {
    await delay(100);
    throw new Error(
      `打包 MCP stdio 失败：${error instanceof Error ? error.message : String(error)}${stderr.length ? `\nstderr: ${stderr.join("")}` : ""}`,
      { cause: error },
    );
  } finally {
    await client.close();
  }
}

async function packagedProfileTools(profile: McpProfile): Promise<string[]> {
  const launch = installedProfileLaunch(profile);
  const transport = new StdioClientTransport({
    command: launch.command,
    args: launch.args,
    cwd: root,
    env: withLanguage({ ...smokeEnvironment, ...launch.env }, languageArg()),
    stderr: "pipe",
  });
  const client = new McpClient({ name: `packaged-smoke-${profile}`, version: "1.0.0" });
  try {
    await client.connect(transport);
    return (await client.listTools()).tools.map((tool) => tool.name);
  } finally {
    await client.close();
  }
}

async function readKnowledgeThroughPackagedMemory(
  id: string,
  revisionId: string,
  project: string,
): Promise<void> {
  const launch = installedProfileLaunch("memory");
  const transport = new StdioClientTransport({
    command: launch.command,
    args: launch.args,
    cwd: root,
    env: withLanguage({ ...smokeEnvironment, ...launch.env }, languageArg()),
    stderr: "pipe",
  });
  const client = new McpClient({ name: "packaged-smoke-knowledge", version: "1.0.0" });
  const coreLaunch = installedProfileLaunch("core");
  const core = new McpClient({ name: "packaged-smoke-knowledge-author", version: "1" });
  try {
    await client.connect(transport);
    await core.connect(
      new StdioClientTransport({
        command: coreLaunch.command,
        args: coreLaunch.args,
        cwd: root,
        env: { ...smokeEnvironment, ...coreLaunch.env },
        stderr: "pipe",
      }),
    );
    const searched = await client.callTool({
      name: "atm_knowledge_search",
      arguments: { query: "packaged-smoke-knowledge", limit: 5, max_chars: 2400 },
    });
    const searchBody = (searched.structuredContent ?? {}) as {
      hits?: Array<Record<string, unknown>>;
      hasMore?: boolean;
      nextCursor?: string | null;
    };
    check(
      "打包 memory stdio 搜索知识元数据",
      searched.isError !== true &&
        searchBody.hits?.some(
          (hit) =>
            hit.id === id &&
            hit.revisionId === revisionId &&
            !Object.prototype.hasOwnProperty.call(hit, "bodyMarkdown"),
        ) === true,
      JSON.stringify(searched.structuredContent),
    );

    const fetched = await client.callTool({
      name: "atm_knowledge_get",
      arguments: { id, revision_id: revisionId, max_chars: 6000 },
    });
    const getBody = (fetched.structuredContent ?? {}) as Record<string, unknown>;
    check(
      "打包 memory stdio 读取知识固定修订正文",
      fetched.isError !== true &&
        getBody.id === id &&
        getBody.revisionId === revisionId &&
        typeof getBody.bodyMarkdown === "string" &&
        getBody.bodyMarkdown.includes("packaged smoke knowledge body"),
      JSON.stringify(fetched.structuredContent),
    );
    check(
      "打包 knowledge get 遵守 max_chars",
      JSON.stringify(getBody).length <= 6000,
      String(JSON.stringify(getBody).length),
    );
    const begun = await core.callTool({
      name: "atm_begin",
      arguments: { project_code: project, agent_id: "knowledge-smoke-author", brief: "none" },
    });
    const session = String((begun.structuredContent as Record<string, unknown>)?.session);
    check(
      "知识写入建立真实 Session",
      !begun.isError && session !== "undefined",
      JSON.stringify(begun).slice(0, 800),
    );
    const args = {
      project,
      session,
      op_id: "knowledge-mcp-create",
      slug: "packaged-agent-created",
      title: "Agent 直接沉淀",
      summary: "无需手动导入",
      body_markdown: "# 结论\n由安装包内的 MCP 发布。",
      tags: ["smoke"],
    };
    const saved = await client.callTool({ name: "atm_knowledge_save", arguments: args });
    const receipt = (saved.structuredContent ?? {}) as Record<string, unknown>;
    check(
      "打包 memory stdio 直接发布知识",
      !saved.isError && receipt?.version === 1 && typeof receipt.reference === "string",
      JSON.stringify(saved),
    );
    const editing = await client.callTool({
      name: "atm_knowledge_get",
      arguments: { id: receipt.id, for_edit: true },
    });
    check(
      "打包知识编辑元数据可回读",
      !editing.isError &&
        ((editing.structuredContent as Record<string, unknown>)?.edit as Record<string, unknown>)
          ?.slug === args.slug,
    );
    const updated = await client.callTool({
      name: "atm_knowledge_save",
      arguments: {
        ...args,
        id: receipt.id,
        expected_revision_id: receipt.revisionId,
        op_id: "knowledge-mcp-update",
        body_markdown: "# 更新\n通过固定修订校验。",
      },
    });
    check(
      "打包 memory stdio 更新固定修订",
      !updated.isError && (updated.structuredContent as Record<string, unknown>)?.version === 2,
    );
    const replay = await client.callTool({ name: "atm_knowledge_save", arguments: args });
    // v6 的 ACK 规则：重放回同一份回执，只多标 replayed:true。
    const sameReceiptReplayed = (result: typeof replay) => {
      const { replayed: replayFlag, ...replayRest } = (result.structuredContent ?? {}) as Record<
        string,
        unknown
      >;
      const { replayed: firstFlag, ...firstRest } = receipt;
      return (
        !result.isError &&
        firstFlag === false &&
        replayFlag === true &&
        JSON.stringify(replayRest) === JSON.stringify(firstRest)
      );
    };
    check(
      "打包知识写入重试返回原回执（只多标 replayed）",
      sameReceiptReplayed(replay),
      `${JSON.stringify(receipt)} / ${JSON.stringify(replay.structuredContent)}`,
    );
    const largeMetadata = await client.callTool({
      name: "atm_knowledge_save",
      arguments: {
        ...args,
        op_id: "knowledge-large-metadata",
        slug: "packaged-large-metadata",
        source_refs: Array.from({ length: 30 }, () => ({
          type: "manual",
          reference: "x".repeat(2000),
        })),
      },
    });
    const largeReceipt = largeMetadata.structuredContent as Record<string, unknown>;
    check(
      "安装产物保存最大来源知识",
      !largeMetadata.isError && typeof largeReceipt.id === "string",
    );
    const largeRead = await client.callTool({
      name: "atm_knowledge_get",
      arguments: { id: largeReceipt.id, for_edit: true, max_chars: 2000 },
    });
    const largeFirst = largeRead.structuredContent as Record<string, unknown>;
    check(
      "安装产物长元数据首屏可读且明示续读",
      !largeRead.isError &&
        largeFirst.metadataTruncated === true &&
        JSON.stringify(largeFirst).length <= 2000,
    );
    let metadataText = "";
    let metadataCursor: string | null = null;
    let metadataPages = 0;
    do {
      const response = await client.callTool({
        name: "atm_knowledge_get",
        arguments: {
          id: largeReceipt.id,
          revision_id: largeReceipt.revisionId,
          part: "metadata",
          max_chars: 5000,
          ...(metadataCursor ? { cursor: metadataCursor } : {}),
        },
      });
      const page = response.structuredContent as {
        metadataJson: string;
        nextCursor: string | null;
        revisionId: string;
      };
      check(
        `安装产物元数据分页 ${++metadataPages}`,
        !response.isError &&
          page.revisionId === largeReceipt.revisionId &&
          JSON.stringify(page).length <= 5000,
      );
      metadataText += page.metadataJson;
      metadataCursor = page.nextCursor;
      if (metadataPages > 100) throw Error("Metadata paging did not terminate");
    } while (metadataCursor);
    const metadata = JSON.parse(metadataText) as { sourceRefs: Array<{ reference: string }> };
    check(
      "安装产物完整恢复30条来源",
      metadata.sourceRefs.length === 30 &&
        metadata.sourceRefs.every((source) => source.reference === "x".repeat(2000)),
    );
    const ended = await core.callTool({
      name: "atm_end",
      arguments: {
        project,
        session,
        op_id: "knowledge-smoke-end",
        outcome: "completed",
        summary: "知识 stdio 写读更新重试通过",
      },
    });
    check("知识烟测 Session 正常结束", !ended.isError);
    const closedReplay = await client.callTool({ name: "atm_knowledge_save", arguments: args });
    check(
      "安装产物关闭Session后只读重放原知识回执",
      sameReceiptReplayed(closedReplay),
      `${JSON.stringify(receipt)} / ${JSON.stringify(closedReplay.structuredContent)}`,
    );
  } finally {
    await client.close();
    await core.close();
  }
}

/** shim 带给定参数启动、不发任何消息：返回退出码与 stderr（10 秒不退出算失败）。 */
async function shimRefuses(args: string[]): Promise<{ exitCode: number | null; stderr: string }> {
  const launch = mcpLaunch({ execPath: executable, dataDir });
  const child = spawn(launch.command, args, {
    cwd: root,
    env: withLanguage({ ...smokeEnvironment, ...launch.env }, languageArg()),
    stdio: ["ignore", "ignore", "pipe"],
    windowsHide: true,
  });
  let stderr = "";
  child.stderr?.on("data", (chunk: Buffer) => {
    stderr += chunk.toString("utf8");
  });
  const exitCode = await new Promise<number | null>((resolveExit, rejectExit) => {
    const timer = setTimeout(() => {
      child.kill();
      rejectExit(new Error("非法 MCP Profile 进程未按时退出"));
    }, 10_000);
    child.once("error", rejectExit);
    child.once("exit", (code) => {
      clearTimeout(timer);
      resolveExit(code);
    });
  });
  return { exitCode, stderr };
}

async function checkInvalidPackagedProfileFails(): Promise<void> {
  const invalid = await shimRefuses(["--profile", "merged"]);
  check("非法打包 Profile 非零退出", invalid.exitCode !== 0, `exit=${String(invalid.exitCode)}`);
  check(
    "非法打包 Profile 给出明确错误",
    invalid.stderr.includes("MCP_PROFILE_INVALID"),
    invalid.stderr,
  );
  // 3.0 没有不分档位的旧入口（06 #97）：没写 --profile 的旧配置明确报错，提示重装。
  const bare = await shimRefuses([]);
  check(
    "不带 Profile 的旧配置明确拒绝",
    bare.exitCode !== 0 && bare.stderr.includes("MCP_PROFILE_REQUIRED"),
    `exit=${String(bare.exitCode)} ${bare.stderr}`,
  );
}

async function claimThroughPackagedActions(
  project: string,
  session: string,
  taskKey: string,
  expectedVersion: number,
): Promise<void> {
  const launch = installedProfileLaunch("actions");
  const transport = new StdioClientTransport({
    command: launch.command,
    args: launch.args,
    cwd: root,
    env: withLanguage({ ...smokeEnvironment, ...launch.env }, languageArg()),
    stderr: "pipe",
  });
  const client = new McpClient({ name: "packaged-smoke-actions", version: "1.0.0" });
  try {
    await client.connect(transport);
    const patched = await client.callTool({
      name: "atm_task_patch",
      arguments: {
        project,
        session,
        op_id: "packaged-smoke-actions-claim",
        items: [{ task_key: taskKey, expected_version: expectedVersion, operation: "claim" }],
      },
    });
    check(
      "旧配置的 actions 别名修改 core 创建的任务",
      (patched.structuredContent as Record<string, unknown>).ok === true,
    );
  } finally {
    await client.close();
  }
}

if (!existsSync(executable)) throw new Error(`找不到打包应用：${executable}`);
if (appDir && !existsSync(join(appDir, "portable")))
  throw new Error(`便携烟测需要版本目录里的 portable 标记：${appDir}`);
await mkdir(outputDir, { recursive: true });
// 每跑一次就留一个合成 home，不清的话最后是打包流程去遍历它们并撞上 EPERM。
await reclaimSmokeWorkspaces({
  directory: outputDir,
  prefix: agentConfigPrefix,
  keep: [agentConfigRoot],
});
await mkdir(dirname(reportPath), { recursive: true });
await rm(dataDir, { recursive: true, force: true });
await mkdir(dirname(codexConfigPath), { recursive: true });
await mkdir(dirname(claudeConfigPath), { recursive: true });
await mkdir(dirname(kimiConfigPath), { recursive: true });
await writeFile(
  kimiConfigPath,
  `${JSON.stringify({
    theme: "keep-top-level",
    mcpServers: {
      "ayanami-task-manager": { transport: "stdio", command: "legacy.exe", args: [] },
      other: { transport: "stdio", command: "keep.exe", args: [] },
    },
  })}\n`,
  "utf8",
);
await writeFile(
  codexConfigPath,
  [
    '[mcp_servers."ayanami-task-manager"]',
    'command = "legacy.exe"',
    '[mcp_servers."ayanami-task-manager".env]',
    'LEGACY_ENV_MUST_DISAPPEAR = "1"',
    "[mcp_servers.other]",
    'command = "keep.exe"',
    "",
  ].join("\n"),
  "utf8",
);
await writeFile(
  claudeConfigPath,
  `${JSON.stringify({
    mcpServers: {
      "ayanami-task-manager": { command: "legacy.exe", args: [] },
      "ayanami-task-manager-actions": { command: "legacy.exe", args: ["--profile", "actions"] },
      other: { command: "keep.exe", args: [] },
    },
  })}\n`,
  "utf8",
);

// Keep this parent PID alive: a PID-only lock implementation must fail this real EXE probe.
const lockPath = join(v3Dir, "runtime", "daemon.lock");
await mkdir(dirname(lockPath), { recursive: true });
await writeFile(lockPath, JSON.stringify({ pid: process.pid, nonce: "previous-boot" }));
const previousBoot = new Date("2020-01-01T00:00:00Z");
await utimes(lockPath, previousBoot, previousBoot);
// 自启开关写的是与真实安装共用的 HKCU Run 值：启动前先拍快照（读不到就抛，什么都不启动），
// 结束时只撤销本轮自己的改动。
const runEntriesBeforeSmoke = readRunSnapshot();
/** 本轮自己删掉的 Run 值名：只在真去删的那一步记，恢复后清掉。 */
const runDeletedBySmoke: string[] = [];
let app = startApp();
let user: UserPath | null = null;
try {
  const runtime = await waitForRuntime(app);
  const recoveredLock = JSON.parse(await readFile(lockPath, "utf8"));
  check(
    "安装产物自动恢复旧格式 PID 复用锁",
    recoveredLock.pid === runtime.pid && recoveredLock.nonce !== "previous-boot",
  );
  check(
    "运行锁绑定进程创建时间",
    /^\d{17,19}$/u.test(recoveredLock.processIdentity?.createdAtTicks ?? ""),
  );
  recordedAgentProfiles = await waitForPackagedAgentProfiles();
  // runtime.token 是 Agent 凭证：读和 Agent 写走它；用户操作走 user（真实 renderer 路径）。
  const agent = agentApi(runtime);
  user = await connectUserRenderer();
  const status = (await agent.request<Record<string, unknown>>("GET", "/api/v1/system/status"))
    .body;
  check("打包应用健康检查", status.ok === true);
  check("正式桌面忽略继承的固定 token override", runtime.token !== hostileInheritedTokenOverride);
  check("live runtime 不存在旧 local.token", !existsSync(join(v3Dir, "runtime", "local.token")));
  check("打包 native SQLite 可用", Boolean((status.sqlite as Record<string, unknown>)?.version));
  const installedGuide = join(dataDir, "ATM_AGENT_GUIDE.md");
  const installedAgentDocs = join(dataDir, "docs", "agent-integration.md");
  const installedSecurityModel = join(dataDir, "docs", "security-model.md");
  const installedKnowledgeSkill = join(dataDir, "skills", "atm-knowledge", "SKILL.md");
  const installedMutationAckDocs = join(
    dataDir,
    "docs",
    "generated",
    "mutation-acknowledgement.md",
  );
  check("Agent Guide 安装到正式数据根", existsSync(installedGuide), installedGuide);
  check("完整 docs 安装到正式数据根", existsSync(installedAgentDocs), installedAgentDocs);
  check("本地安全模型安装到正式数据根", existsSync(installedSecurityModel), installedSecurityModel);
  check(
    "本地知识 Skill 安装到正式数据根",
    existsSync(installedKnowledgeSkill),
    installedKnowledgeSkill,
  );
  check(
    "Mutation ACK 生成文档安装到正式数据根",
    existsSync(installedMutationAckDocs),
    installedMutationAckDocs,
  );
  // 打包只在 guide 顶部加一行构建戳（ATM-T-0412），其余文件与源仓逐字相同；
  // 期望值由源仓 guide 盖同一个戳推出，戳缺失或内容漂移都会在下面的比对里暴露。
  const packagedGuideBuild = readAgentGuideBuild(
    await readFile(join(packagedResourcesRoot, "ATM_AGENT_GUIDE.md"), "utf8"),
  );
  check(
    "package resources 的 Guide 带当前版本的构建戳",
    packagedGuideBuild?.version ===
      (JSON.parse(await readFile(join(root, "package.json"), "utf8")) as { version: string })
        .version,
    JSON.stringify(packagedGuideBuild),
  );
  const sourceDocumentationManifest = packagedGuideBuild
    ? buildStampedSourceManifest(root, packagedGuideBuild)
    : buildAgentDocumentationManifest(root, "bundled");
  const packagedDocumentationManifest = buildAgentDocumentationManifest(
    packagedResourcesRoot,
    "bundled",
  );
  const installedDocumentationManifest = buildAgentDocumentationManifest(dataDir, "installed");
  const sourcePackageMismatches = compareAgentDocumentationManifests(
    sourceDocumentationManifest,
    packagedDocumentationManifest,
  );
  check(
    "package resources 与 source Agent 文档 manifest 完全一致",
    sourcePackageMismatches.length === 0,
    JSON.stringify(sourcePackageMismatches.slice(0, 8)),
  );
  const packageInstallMismatches = compareAgentDocumentationManifests(
    packagedDocumentationManifest,
    installedDocumentationManifest,
  );
  check(
    "安装态 Guide/docs/skills 与 package resources manifest 完全一致",
    packageInstallMismatches.length === 0,
    JSON.stringify(packageInstallMismatches.slice(0, 8)),
  );
  const guideContent = await readFile(installedGuide, "utf8");
  const agentDocsContent = await readFile(installedAgentDocs, "utf8");
  const mutationAckDocsContent = await readFile(installedMutationAckDocs, "utf8");
  const expectedMutationAck = mutationAcknowledgementSection(
    await readFile(join(root, "ATM_AGENT_GUIDE.md"), "utf8"),
  );
  check("源码 Guide 带写入回执契约段", expectedMutationAck !== null);
  check(
    "Agent Guide 使用设备无关路径",
    guideContent.includes("%LOCALAPPDATA%\\AyanamiTaskManager\\ATM_AGENT_GUIDE.md") &&
      !guideContent.includes("R:\\Project_All"),
  );
  for (const [name, content] of [
    ["Guide", guideContent],
    ["Agent integration", agentDocsContent],
    ["Mutation ACK generated", mutationAckDocsContent],
  ] as const) {
    check(
      `${name} 与 canonical mutation ACK 契约逐字一致`,
      mutationAcknowledgementSection(content) === expectedMutationAck,
    );
    check(
      `${name} 不承诺旧 planning_root 顶层字段`,
      !content.includes('planning_root: "PROVISIONED"'),
    );
  }

  // Agent 建项目（06 #15 A+U）：3.x 的 Agent 面回写入信封，项目在 result.project 里。
  const projectCreated = await agent.request<{
    ok?: boolean;
    operation?: string;
    result?: { project?: { code: string } };
  }>("POST", "/api/v1/projects", {
    name: "打包烟测项目",
    code: "PSM",
    op_id: "packaged-smoke-project",
  });
  check(
    "Agent 路径建项目，回执是写入信封",
    [200, 201].includes(projectCreated.status) &&
      projectCreated.body.ok === true &&
      projectCreated.body.operation === "project.create" &&
      projectCreated.body.result?.project?.code === "PSM",
    `${projectCreated.status} ${JSON.stringify(projectCreated.body).slice(0, 400)}`,
  );
  const project = projectCreated.body.result!.project!;
  const knowledgeSaved = await user.request<KnowledgeEntry>("POST", "/api/v1/knowledge", {
    opId: "packaged-smoke-knowledge-create",
    expectedVersion: 0,
    slug: "packaged-smoke-knowledge",
    title: "Packaged smoke knowledge",
    summary: "Knowledge fixture for packaged MCP smoke",
    useWhen: "验证打包 memory 入口",
    tags: ["packaged", "smoke"],
    appliesTo: ["packaged-smoke"],
    bodyMarkdown: "# Packaged smoke\n\npackaged smoke knowledge body",
    sourceRefs: [],
    aliases: [],
  });
  const knowledge = knowledgeSaved.body;
  check(
    "用户路径（renderer → 主进程代理）创建隔离烟测知识条目",
    knowledgeSaved.status === 201 && knowledge.revision === 1 && knowledge.version === 1,
    JSON.stringify(knowledgeSaved),
  );
  // 3.0 里按 id 读知识条目是用户专属路由（06 #48 U）：Agent 经 memory 的 atm_knowledge_get 读（下面）。
  const readBack = await user.request<KnowledgeEntry>(
    "GET",
    `/api/v1/knowledge/${encodeURIComponent(knowledge.id)}?revisionId=${encodeURIComponent(knowledge.revisionId)}`,
  );
  const httpKnowledge = readBack.body;
  check(
    "用户路径读回烟测知识条目",
    readBack.status === 200 &&
      httpKnowledge.id === knowledge.id &&
      httpKnowledge.revision === knowledge.revision &&
      httpKnowledge.bodyMarkdown.includes("packaged smoke knowledge body"),
    JSON.stringify(httpKnowledge),
  );
  await readKnowledgeThroughPackagedMemory(knowledge.id, knowledge.revisionId, project.code);
  const objective = await user.request(
    "POST",
    `/api/v1/projects/${encodeURIComponent(project.code)}/ui/objectives`,
    {
      opId: "packaged-smoke-objective",
      title: "验证打包产物",
      description: "仅使用打包后的应用进行端到端验收",
      definitionOfDone: ["MCP、事件、备份恢复与重启通过"],
    },
  );
  check("用户路径以用户身份创建 Objective", objective.status === 201, JSON.stringify(objective));
  // 3.0 是单库：没有每项目一个的数据库文件；Agent 列表里能看到这个项目即可。
  const listed = await agent.request<{ projects?: Array<{ code: string }> }>(
    "GET",
    "/api/v1/projects",
  );
  check(
    "Agent 项目列表（{projects}）里有新项目",
    listed.body.projects?.some((entry) => entry.code === project.code) === true,
    JSON.stringify(listed.body).slice(0, 300),
  );

  // 3.x 没有 Node：Agent 配置走原生 shim（下面核对），数据根里不再装 Node 桥接脚本。
  const bridgePaths = [join(dataDir, "mcp-stdio.cjs"), join(v3Dir, "mcp-stdio.cjs")];
  check(
    "数据根里没有 Node 桥接脚本",
    bridgePaths.every((path) => !existsSync(path)),
    bridgePaths.join(", "),
  );

  // 写进 Agent 配置的 command 不能带版本号：客户端在会话开始时把配置读进内存，之后盘上
  // 怎么改都影响不到它。安装态走数据根下由 atm-setup 维护的 current 链接；便携版没有安装
  // 事务，配置就指向便携目录本身——便携目录不随版本换名，同样不认版本。
  const launchPath = mcpLaunch({
    execPath: join(currentAppDir(), "AyanamiTaskManager.exe"),
    dataDir,
  }).command;
  const expectedShim =
    layout === "installed"
      ? join(dataDir, MCP_RUNTIME_LINK, "resources", MCP_SHIM_FILENAME)
      : join(currentAppDir(), "resources", MCP_SHIM_FILENAME);
  if (layout === "installed") {
    check(
      "MCP 启动路径落在数据根的版本无关链接下",
      launchPath.startsWith(join(dataDir, MCP_RUNTIME_LINK) + sep),
      launchPath,
    );
    check(
      "MCP 启动路径不含 app-<version> 段",
      !/[\\/]app-\d+\.\d+\.\d+[\\/]/u.test(launchPath),
      launchPath,
    );
  }
  // 包里带着原生 shim，配置就必须指向它。回落到宿主的 --mcp-stdio 也能连通，下面的 MCP
  // 用例照样全绿——所以只能在这里按路径与参数钉死，否则 shim 没生效也看不出来。
  check("MCP 启动路径是原生 shim", launchPath === expectedShim, launchPath);
  for (const [profile, launch] of Object.entries(recordedAgentProfiles)) {
    check(`${profile} 配置使用版本无关启动路径`, launch.command === launchPath, launch.command);
    check(
      `${profile} 配置只带静态 Profile 参数、不带环境变量`,
      launch.args.join(" ") === `--profile ${profile}` && Object.keys(launch.env).length === 0,
      JSON.stringify(launch),
    );
  }
  await checkMcpProcessOutlivesHandshake();

  const coreTools = await packagedProfileTools("core");
  const memoryTools = await packagedProfileTools("memory");
  const actionsTools = await packagedProfileTools("actions");
  // 3.0 的工具面（http/src/tools.rs PROFILES，MCP surface v6）：常见流程只用 core。
  check(
    "打包 core Profile 工具完整",
    JSON.stringify(coreTools) ===
      JSON.stringify([
        "atm_begin",
        "atm_brief",
        "atm_task_list",
        "atm_task_get",
        "atm_task_create",
        "atm_task_patch",
        "atm_progress_add",
        "atm_record",
        "atm_end",
      ]),
    coreTools.join(", "),
  );
  check(
    "打包 memory Profile 工具完整",
    JSON.stringify(memoryTools) ===
      JSON.stringify([
        "atm_search",
        "atm_knowledge_search",
        "atm_knowledge_get",
        "atm_knowledge_save",
      ]),
    memoryTools.join(", "),
  );
  check(
    "旧配置的 actions 别名只发布 atm_task_patch，且它就是 core 里那一个",
    JSON.stringify(actionsTools) === JSON.stringify(["atm_task_patch"]) &&
      coreTools.includes("atm_task_patch"),
    actionsTools.join(", "),
  );
  check(
    "core 与 memory 不重叠，合计 13 个",
    coreTools.filter((name) => memoryTools.includes(name)).length === 0 &&
      new Set([...coreTools, ...memoryTools]).size === 13,
  );
  await checkInvalidPackagedProfileFails();

  // 3.0 没有 WebSocket 事件流（06 #109 删除，界面按时刷新）：入口不存在；事件从项目事件页读。
  const ws = await agent.request("GET", "/api/v1/ws");
  check(
    "3.0 没有 WebSocket 事件流（06 #109）",
    ws.status === 404 && JSON.stringify(ws.body).includes("NOT_FOUND"),
    `${ws.status} ${JSON.stringify(ws.body).slice(0, 200)}`,
  );
  const live = {
    value: await createThroughPackagedMcp(project.code, "打包烟测任务", "packaged-smoke-create-1"),
  };
  // task_create 的回执按 client_ref 给出 key（refs）；Agent 列表的默认字段里没有标题。
  const liveKey = String(
    (live.value.created.refs as Record<string, unknown> | undefined)?.["packaged-smoke-create-1"],
  );
  const liveTasks = await agent.tasks(project.code);
  const liveCreated = liveTasks.find((task) => task.key === liveKey);
  check(
    "MCP 建的任务经 Agent 列表读回",
    liveCreated !== undefined,
    JSON.stringify({ created: live.value.created, tasks: liveTasks }).slice(0, 1200),
  );
  const events = await agent.request<{ events?: Array<Record<string, unknown>> }>(
    "GET",
    `/api/v1/projects/${encodeURIComponent(project.code)}/events?since=0&limit=100`,
  );
  check(
    "项目事件页有这条任务的 work.created",
    events.status === 200 &&
      events.body.events?.some(
        (event) => event.type === "work.created" && JSON.stringify(event).includes(liveCreated.key),
      ) === true,
    `${events.status} ${JSON.stringify(events.body).slice(0, 400)}`,
  );
  await claimThroughPackagedActions(
    project.code,
    live.value.session,
    liveCreated.key,
    liveCreated.version,
  );
  const sharedTask = (await agent.tasks(project.code)).find((task) => task.key === liveCreated.key);
  check("core 与 actions 别名共享同一数据库状态", sharedTask?.status === "CLAIMED");

  // 分离凭证在安装态生效：Agent 凭证新建备份被拒（它会淘汰用户的手动备份），且不落账。
  const backupCount = async () => {
    const listed = await agent.request<{ backups?: unknown[] }>("GET", "/api/v1/backups");
    if (listed.status !== 200 || !Array.isArray(listed.body.backups))
      throw new Error(`备份列表读取失败：${listed.status} ${JSON.stringify(listed.body)}`);
    return listed.body.backups.length;
  };
  const backupsBefore = await backupCount();
  const agentBackup = await agentFetch(`${runtime.endpoint}/api/v1/backups`, {
    method: "POST",
    headers: { authorization: `Bearer ${runtime.token}`, "content-type": "application/json" },
    body: JSON.stringify({ scope: "PROJECT", project: project.code }),
  });
  const agentBackupBody = await agentBackup.text();
  check(
    "Agent 凭证调用户操作返回 403 且不落账",
    agentBackup.status === 403 &&
      agentBackupBody.includes("USER_AUTHORIZATION_REQUIRED") &&
      !agentBackupBody.includes(runtime.token) &&
      (await backupCount()) === backupsBefore,
    `${agentBackup.status} ${agentBackupBody.slice(0, 200)}`,
  );
  const backupCreated = await user.request<{ id: string }>("POST", "/api/v1/backups", {
    scope: "PROJECT",
    project: project.code,
  });
  check("用户路径创建备份", backupCreated.status === 201, JSON.stringify(backupCreated));
  const backup = backupCreated.body;
  await createThroughPackagedMcp(project.code, "恢复后应消失", "packaged-smoke-create-2");
  check("备份后写入第二项", (await agent.tasks(project.code)).length === 2);
  // 3.0 是单库：恢复要指明范围，和界面（project-data-modal.tsx）发的一样。
  const restored = await user.request(
    "POST",
    `/api/v1/backups/${encodeURIComponent(String(backup.id))}/restore`,
    { scope: "PROJECT", project: project.code },
  );
  check("用户路径恢复备份", restored.status === 200, JSON.stringify(restored).slice(0, 300));
  const restoredTasks = await agent.tasks(project.code);
  check(
    "在线备份恢复一致",
    restoredTasks.length === 1 && restoredTasks[0]?.key === liveCreated.key,
    JSON.stringify(restoredTasks),
  );

  // 自启动开关走界面真正调用的那条桥（宿主写 HKCU Run），登记值逐字比对；
  // 结束时由 finally 里的 loginItemRestorePlan 恢复用户原来的登记。
  const desktopCall = (method: string, ...args: unknown[]): Promise<any> =>
    user!.page.evaluate(
      ([name, values]) =>
        (window as unknown as { ayanamiDesktop: Record<string, (...a: unknown[]) => unknown> })
          .ayanamiDesktop[name]!(...values),
      [method, args] as const,
    );
  const enabled = await desktopCall("setAutoLaunch", true);
  const registered = readRunEntries()[AUTOSTART_VALUE];
  const expectedAutostart = `"${executable}" --background --random-startup-delay`;
  check(
    "自启动经桥写入：入口与后台随机延迟参数",
    enabled === true &&
      (await desktopCall("getAutoLaunch")) === true &&
      registered?.toLowerCase() === expectedAutostart.toLowerCase(),
    `${String(enabled)} ${registered ?? "(none)"}`,
  );
  runDeletedBySmoke.push(AUTOSTART_VALUE);
  const disabled = await desktopCall("setAutoLaunch", false);
  check(
    "自启动经桥关闭并删除登记",
    disabled === false &&
      (await desktopCall("getAutoLaunch")) === false &&
      readRunEntries()[AUTOSTART_VALUE] === undefined,
    `${String(disabled)} ${readRunEntries()[AUTOSTART_VALUE] ?? "(none)"}`,
  );
  // 当场放回用户原来的登记，不拖到 finally：之后用户在真实 ATM 里关掉自启，不该被补回来。
  applyRunRestore(
    loginItemRestorePlan(runEntriesBeforeSmoke, readRunSnapshot(), {
      executables: [executable],
      deleted: runDeletedBySmoke.splice(0),
    }),
  );

  await checkBridgeParity(desktopCall);

  await user.close();
  user = null;
  await stopApp(app);
  check("完全退出清理运行时文件", !existsSync(runtimePath));
  await checkShimWakesApp();
  check("完全退出后不存在旧 local.token", !existsSync(join(v3Dir, "runtime", "local.token")));

  await writeFile(
    lockPath,
    JSON.stringify({
      pid: process.pid,
      nonce: "reused-pid",
      processIdentity: { createdAtTicks: "637134336000000000", startedAtMs: 1577836800000 },
    }),
  );
  app = startApp();
  const restartedRuntime = await waitForRuntime(app);
  check("安装产物自动恢复新格式 PID 复用锁", restartedRuntime.pid !== process.pid);
  check(
    "daemon 重启后 token 与 instanceId 均轮换",
    restartedRuntime.token !== runtime.token && restartedRuntime.instanceId !== runtime.instanceId,
  );
  const staleCredentialResponse = await agentFetch(
    `${restartedRuntime.endpoint}/api/v1/system/status`,
    {
      headers: { authorization: `Bearer ${runtime.token}` },
    },
  );
  const staleCredentialBody = await staleCredentialResponse.text();
  check(
    "旧 token 在新 daemon 上返回 401 且不回显新旧 secret",
    staleCredentialResponse.status === 401 &&
      !staleCredentialBody.includes(runtime.token) &&
      !staleCredentialBody.includes(restartedRuntime.token),
  );
  check(
    "restart live runtime 不存在旧 local.token",
    !existsSync(join(v3Dir, "runtime", "local.token")),
  );
  const restartedAgent = agentApi(restartedRuntime);
  const projects = await restartedAgent.request<{ projects?: Array<{ code: string }> }>(
    "GET",
    "/api/v1/projects",
  );
  const persistedTasks = await restartedAgent.tasks(project.code);
  check(
    "重启后项目与任务仍在",
    projects.body.projects?.some((entry) => entry.code === project.code) === true &&
      persistedTasks.length === 1,
    `${JSON.stringify(projects.body).slice(0, 200)} tasks=${persistedTasks.length}`,
  );
  await stopApp(app);
  check(
    "restart 完全退出后不存在旧 local.token",
    !existsSync(join(v3Dir, "runtime", "local.token")),
  );

  const report = {
    passed: true,
    executable,
    // 候选绑定（L6）：这份报告测的是哪份二进制（smoke 包，对 candidate-binaries.json 的 smoke 那套）。
    binaries: binariesOf(dirname(executable)),
    dataDir,
    completedAt: new Date().toISOString(),
    checks,
  };
  await writeFile(reportPath, `${JSON.stringify(report, null, 2)}\n`, "utf8");
  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
} catch (error) {
  // 成功路径在退出应用前已关；失败时在这里断开 CDP，免得连接拖住进程。
  await user?.close().catch(() => undefined);
  if (app.child.exitCode === null) app.child.kill();
  const report = {
    passed: false,
    executable,
    dataDir,
    completedAt: new Date().toISOString(),
    checks,
    error: error instanceof Error ? (error.stack ?? error.message) : String(error),
    stderr: app.stderr.join(""),
  };
  await writeFile(reportPath, `${JSON.stringify(report, null, 2)}\n`, "utf8");
  throw error;
} finally {
  applyRunRestore(
    loginItemRestorePlan(runEntriesBeforeSmoke, readRunSnapshot(), {
      executables: [executable],
      deleted: runDeletedBySmoke,
    }),
  );
}
