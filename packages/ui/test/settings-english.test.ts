import { createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import type { DesktopBridge, UpdateStatus } from "../src/contracts.js";
import { KnowledgeBackupPanel } from "../src/features/knowledge-backup-panel.js";
import { SettingsPage } from "../src/features/settings.js";
import { updateStatusText } from "../src/features/settings-panels.js";
import { i18nFor, LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { CJK } from "./i18n-guard.js";

/**
 * ADR-018 第 5 节「英文渲染不漏中文」：设置页与知识库备份（第 5 批）在 `en` 下用 ASCII 夹具渲染。
 * 宿主写下的中文更新说明是夹具的一部分：英文界面按 `code` 取文字，不得把它显示出来。
 */
const english: LanguageState = { preference: "en", resolved: "en", source: "preference" };

function render(child: ReactNode, queryClient = new QueryClient()): string {
  return renderToStaticMarkup(
    createElement(
      LanguageProvider,
      { bridge: { language: english } },
      createElement(QueryClientProvider, { client: queryClient }, child),
    ),
  );
}

function expectEnglish(markup: string): void {
  const visible = markup.replace(/<code[^>]*data-diagnostic[^>]*>[\s\S]*?<\/code>/gu, "");
  expect(visible.match(new RegExp(CJK.source, "gu")) ?? []).toEqual([]);
}

const failedUpdate: UpdateStatus = {
  phase: "VERIFY",
  outcome: "ERROR",
  code: "VERIFY_FAILED",
  message: "3.3.1 的安装包不完整（哈希不符）",
  action: "更新包不完整，请重新生成并投递完整安装包。",
  at: "2026-12-08T06:05:00.000Z",
  version: "3.3.1",
};

function client(): AyanamiClient {
  return {
    status: vi.fn(),
    settings: { list: vi.fn(), put: vi.fn() },
    backups: { list: vi.fn(), createKnowledge: vi.fn(), restore: vi.fn() },
    data: { importSources: vi.fn(), previewImport: vi.fn(), applyImport: vi.fn() },
    getSyncStatus: vi.fn(),
    getDispatchStatus: vi.fn(),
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
    applyUpdate: vi.fn(),
    copyText: vi.fn(),
  } as unknown as DesktopBridge;
}

function seededSettings(update: UpdateStatus = failedUpdate): QueryClient {
  const queryClient = new QueryClient();
  queryClient.setQueryData(["status"], {
    ok: false,
    projectFailures: [{ code: "BROKEN" }, { code: "BROKEN" }],
    projectCount: 3,
    sqlite: { fts5: true, trigram: true, wal: true, sqliteVersion: "3.50.0" },
  });
  queryClient.setQueryData(
    ["settings"],
    [
      { key: "backup.policy", value: { enabled: true, dailyKeep: 7, weeklyKeep: 4 }, version: 1 },
      { key: "notification.mode", value: "CRITICAL", version: 1 },
    ],
  );
  queryClient.setQueryData(["mcp-configs"], {
    streamableHttp: "{}",
    stdio: "{}",
    generic: "{}",
    agentRule: "ATM",
  });
  queryClient.setQueryData(["agent-integrations"], []);
  queryClient.setQueryData(["desktop-update-status"], update);
  queryClient.setQueryData(["backups", "knowledge"], []);
  return queryClient;
}

describe("settings in English", () => {
  it("renders every settings section without Chinese, update status by code", () => {
    const markup = render(
      createElement(SettingsPage, { client: client(), desktop: desktop(), notify: vi.fn() }),
      seededSettings(),
    );
    expectEnglish(markup);
    for (const text of [
      "Settings",
      "Service and database",
      "Agent integration",
      "Maintenance and Windows",
      "Daily backups to keep",
      "Critical only",
      'aria-label="Notification level"',
      "MCP connection config",
      "Copy HTTP for this run",
      "FTS5 true · trigram true · WAL true",
      "Automatic updates",
      "The installer for 3.3.1 is incomplete",
      "Rebuild and deliver the complete installer.",
      "Failed",
    ]) {
      expect(markup).toContain(text);
    }
    // 项目库检查没过：灯的悬停原因由目录给出，英文同样带上条数。
    expect(markup).toMatch(
      /data-state="error"[^>]*title="2 project databases failed their checks"/u,
    );
    // 宿主写下的失败原因（哈希不符）不翻译，放进诊断详情区。
    expect(markup).toContain(
      '<code class="atm-row-sub" data-diagnostic="">3.3.1 的安装包不完整（哈希不符）</code>',
    );
  });

  it("update status: Chinese keeps the host's own words, English goes by code", () => {
    const zh = i18nFor("zh-CN");
    const en = i18nFor("en");
    expect(updateStatusText(failedUpdate, zh)).toEqual({
      message: failedUpdate.message,
      action: failedUpdate.action,
    });
    expect(updateStatusText(failedUpdate, en)).toEqual({
      message: "The installer for 3.3.1 is incomplete",
      action: "The update package is incomplete. Rebuild and deliver the complete installer.",
      diagnostic: failedUpdate.message,
    });
    // 没失败时宿主的说明不进详情区。
    expect(
      updateStatusText({ ...failedUpdate, outcome: "SUCCESS", code: "UP_TO_DATE" }, en).diagnostic,
    ).toBeUndefined();
    // 宿主没给说明时（拿码顶替）中文也按码取目录。
    const bare = { ...failedUpdate, code: "UP_TO_DATE", message: "UP_TO_DATE", action: "" };
    expect(updateStatusText(bare, zh).message).toBe("当前已是最新版本");
    expect(updateStatusText({ ...bare, code: "NEW_CODE", message: "NEW_CODE" }, en)).toEqual({
      message: "Update status: NEW_CODE",
      action: "The current version still works. Check the update log, then try again.",
    });
  });

  it("renders knowledge backups and 2.x backups without Chinese", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(
      ["backups", "knowledge"],
      [
        {
          id: "store-1",
          scope: "STORE",
          reason: "DAILY",
          sizeBytes: 4096,
          createdAt: "2026-10-09T00:00:00.000Z",
          verifiedAt: "2026-10-09T00:00:01.000Z",
        },
        { id: "k-1", scope: "KNOWLEDGE", sizeBytes: 2048, createdAt: "2026-10-08T00:00:00.000Z" },
      ],
    );
    queryClient.setQueryData(["import-sources"], {
      packages: [],
      legacyBackups: [
        {
          id: "lb-k",
          scope: "KNOWLEDGE",
          importable: "AS_KNOWLEDGE",
          sizeBytes: 2048,
          createdAt: "2026-09-01T00:00:00.000Z",
        },
      ],
    });
    const markup = render(
      createElement(KnowledgeBackupPanel, { client: client(), notify: vi.fn() }),
      queryClient,
    );
    expectEnglish(markup);
    for (const text of [
      "Knowledge base backups",
      "Full backup · Daily backup · 4.0 KB",
      "Backup · 2.0 KB",
      "Not verified",
      ">Restore<",
      "2.x knowledge base backups",
      "2.x backup · 2.0 KB",
      ">Merge into knowledge base<",
    ]) {
      expect(markup).toContain(text);
    }
  });
});
