import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import type { DesktopBridge } from "../src/contracts.js";
import { SettingsPage } from "../src/features/settings.js";

const featurePath = join(process.cwd(), "packages", "ui", "src", "features", "settings.tsx");
const panelsPath = join(process.cwd(), "packages", "ui", "src", "features", "settings-panels.tsx");
/** 文字已迁进目录（ADR-018）：读源码的契约连同中文目录一起看。 */
const catalogPath = join(process.cwd(), "packages", "ui", "src", "i18n", "zh-CN", "settings.ts");

function client(): AyanamiClient {
  return {
    status: vi.fn(),
    settings: { list: vi.fn(), put: vi.fn() },
  } as unknown as AyanamiClient;
}

function desktop(): DesktopBridge {
  return {
    getMcpConfigs: vi.fn(),
    getAgentIntegrations: vi.fn(),
    manageAgentIntegration: vi.fn(),
    getAutoLaunch: vi.fn(),
    setAutoLaunch: vi.fn(),
    getMemoryProfile: vi.fn(),
    setMemoryProfile: vi.fn(),
    getUpdateStatus: vi.fn(),
    checkForUpdates: vi.fn(),
    copyText: vi.fn(),
  } as unknown as DesktopBridge;
}

function renderSettings(
  overrides: { ok?: boolean; integrations?: Array<Record<string, unknown>> } = {},
) {
  const queryClient = new QueryClient();
  queryClient.setQueryData(["status"], {
    ok: overrides.ok ?? true,
    projectFailures: overrides.ok === false ? [{ code: "BROKEN" }] : [],
    projectCount: 3,
    sqlite: { fts5: true, trigram: true, wal: true, sqliteVersion: "3.50.0" },
  });
  queryClient.setQueryData(
    ["settings"],
    [
      { key: "backup.policy", value: { enabled: true, dailyKeep: 7, weeklyKeep: 4 }, version: 1 },
      { key: "notification.mode", value: "ALL", version: 1 },
    ],
  );
  queryClient.setQueryData(["mcp-configs"], {
    streamableHttp: "{}",
    stdio: "{}",
    generic: "{}",
    agentRule: "ATM",
  });
  queryClient.setQueryData(
    ["agent-integrations"],
    overrides.integrations ?? [
      {
        client: "CODEX",
        mcpInstalled: true,
        sharesRuleAndSkillsWith: null,
        cliAvailable: true,
        rule: { state: "INSTALLED", version: 1, path: "C:/Users/test/.codex/AGENTS.md" },
        skills: {
          state: "INSTALLED",
          skills: [
            { name: "atm-plan", state: "INSTALLED", version: 1 },
            { name: "atm-task", state: "INSTALLED", version: 1 },
          ],
        },
      },
    ],
  );
  queryClient.setQueryData(["desktop-update-status"], {
    outcome: "ERROR",
    message: "package checksum mismatch",
    action: "更新包校验失败",
    at: "2026-08-28T00:00:00.000Z",
  });
  return renderToStaticMarkup(
    createElement(
      QueryClientProvider,
      { client: queryClient },
      createElement(SettingsPage, { client: client(), desktop: desktop(), notify: vi.fn() }),
    ),
  );
}

function settingsSource() {
  return [featurePath, panelsPath, catalogPath]
    .map((path) => readFileSync(path, "utf8"))
    .join("\n");
}

function missingSettingsContracts(source: string): string[] {
  const contracts = [
    'queryKey: ["status"]',
    'queryKey: ["settings"]',
    'queryKey: ["mcp-configs"]',
    'queryKey: ["agent-integrations"]',
    'queryKey: ["desktop-update-status"]',
    "refetchInterval: 30_000",
    '"backup.policy"',
    "{ enabled: dailyEnabled, dailyKeep, weeklyKeep, otherKeep }",
    // 默认每类留两份，和 storage 侧的 BACKUP_RETENTION_DEFAULTS 一致。
    "const [dailyKeep, setDailyKeep] = useState(2)",
    "const [weeklyKeep, setWeeklyKeep] = useState(2)",
    "const [otherKeep, setOtherKeep] = useState(2)",
    '"notification.mode"',
    "getAutoLaunch",
    "setAutoLaunch",
    "getMemoryProfile",
    "setMemoryProfile",
    "checkForUpdates",
    'role="radiogroup"',
    'role="radio"',
    "全部通知",
    "仅严重事件",
    "不通知",
  ];
  return contracts.filter((contract) => !source.includes(contract));
}

describe("Settings feature", () => {
  it("保持服务、Agent/Skill、维护、三档通知和更新诊断 DOM", () => {
    const markup = renderSettings();

    for (const text of [
      "服务与数据库",
      "Agent 接入",
      "atm-plan",
      "atm-task",
      "维护与启动",
      "每日备份保留数",
      "每周备份保留数",
      "手动与操作前备份保留数",
      "全部通知",
      "仅严重事件",
      "不通知",
      "自动更新",
      "package checksum mismatch",
      "更新包校验失败",
    ]) {
      expect(markup).toContain(text);
    }
    expect(markup).toContain('class="atm-settings-grid"');
    expect(markup).toContain('role="radiogroup" aria-label="系统通知级别"');
    expect(markup.match(/role="radio"/gu)).toHaveLength(3);
    expect(markup).not.toMatch(/<select(?:\s|>)/u);
  });

  it("「本地服务」一行用正常 / 异常，SQLite 一行不出现 undefined", () => {
    const healthy = renderSettings();
    expect(healthy).toMatch(/本地服务<\/div>[\s\S]*?data-state="ok"[^>]*>正常</u);
    expect(healthy).toContain("WAL true");
    expect(healthy).not.toContain("undefined");
    expect(healthy).not.toContain("MIGRATION_FAILED");
    const broken = renderSettings({ ok: false });
    expect(broken).toMatch(/data-state="error"[^>]*title="1 个项目库未通过检查"[^>]*>异常</u);
  });

  it.each([
    ["KIMI_CODE", "Kimi Code"],
    ["GROK_BUILD", "Grok Build"],
  ] as const)("%s 没装时说明要先装哪一个，安装按钮不可用", (client, name) => {
    const missing = { state: "NOT_INSTALLED", version: null };
    const markup = renderSettings({
      integrations: [
        {
          client,
          mcpInstalled: false,
          repairError: null,
          sharesRuleAndSkillsWith: null,
          cliAvailable: false,
          rule: { ...missing, path: "C:/Users/test/AGENTS.md" },
          skills: { state: "NOT_INSTALLED", skills: [{ name: "atm-plan", ...missing }] },
        },
      ],
    });
    expect(markup).toContain(`未检测到，请先安装 ${name}`);
    expect(markup).toMatch(/<button class="atm-button primary" disabled="">安装<\/button>/u);
  });

  it("保持 Settings 查询、Mutation、30 秒刷新与 DesktopBridge 契约", () => {
    const source = settingsSource();
    expect(missingSettingsContracts(source)).toEqual([]);
    expect(source).not.toMatch(/<select(?:\s|>)/u);
    // 3.0 只写 notification.mode（03 C-06）：服务拒绝 notification.enabled，多写一次会让整次保存失败。
    expect(source).not.toContain("notification.enabled");
    expect(source).not.toMatch(/from\s+["']\.\.\/app\.js["']/u);
    expect(readFileSync(featurePath, "utf8").split(/\r?\n/u).length).toBeLessThan(600);
    expect(readFileSync(panelsPath, "utf8").split(/\r?\n/u).length).toBeLessThan(600);
  });

  it("Agent 卡片横向区域和维护位于独立 MCP 配置卡片之前", () => {
    const markup = renderSettings();
    expect(markup).toContain('class="atm-panel atm-settings-integrations"');
    expect(markup).toContain('class="atm-panel atm-settings-maintenance"');
    expect(markup).toContain('class="atm-panel atm-settings-mcp"');
    expect(markup.indexOf("维护与启动")).toBeLessThan(markup.indexOf("MCP 连接配置"));
    expect(markup.indexOf("MCP 连接配置")).toBeLessThan(markup.indexOf("复制本次运行 HTTP"));
    const source = readFileSync(featurePath, "utf8");
    expect(source.indexOf("{t.mcp.title}")).toBeLessThan(source.indexOf("<McpBridgePanel"));
  });

  it("关键 Settings 契约有阳性变异红灯", () => {
    const source = settingsSource();
    for (const contract of [
      'queryKey: ["settings"]',
      "refetchInterval: 30_000",
      '"notification.mode"',
      "setAutoLaunch",
      "setMemoryProfile",
      "仅严重事件",
    ]) {
      expect(missingSettingsContracts(source.replaceAll(contract, "MUTATED"))).toContain(contract);
    }
  });
});
