import { createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, DispatchStatus, SyncStatus } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import type { DataSourceState } from "../src/contracts.js";
import { DamagedDatabasePage } from "../src/features/damaged-database.js";
import { DataSourceChoicePage } from "../src/features/data-source-choice.js";
import { DeletedBackupRecovery } from "../src/features/deleted-backup-recovery.js";
import { DispatchPanel } from "../src/features/dispatch-panel.js";
import { MobileSyncPanel } from "../src/features/mobile-sync-panel.js";
import { PairingDialog } from "../src/features/mobile-sync-pairing.js";
import { importWarnings, ProjectDataModal } from "../src/features/project-data-modal.js";
import { TaskDispatchBadge, TaskDispatchButton } from "../src/features/task-dispatch.js";
import { i18nFor, LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { CJK } from "./i18n-guard.js";

/**
 * ADR-018 第 5 节「英文渲染不漏中文」：手机同步、派单、数据工具、数据源冲突与坏库恢复页（第 5 批）在 `en` 下渲染。
 * 夹具带第 4 节清单里的异常状态：同步失败（带码与只有原话两种）、派单失败（带 `errorCode`）、请求账本丢过数据、
 * 导入警告、数据源冲突（上一次选择失败）、坏库恢复页（带一份不可用的备份、列不出备份）。服务端写下的中文原话
 * 只允许出现在 `data-diagnostic` 详情区里。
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

const client = {
  getSyncStatus: vi.fn(),
  getDispatchStatus: vi.fn(),
  createSyncPairing: vi.fn(() => new Promise(() => undefined)),
  backups: { list: vi.fn(), create: vi.fn(), restore: vi.fn(), deletedProjects: vi.fn() },
  data: {
    exportProject: vi.fn(),
    previewAgentTask: vi.fn(),
    applyAgentTask: vi.fn(),
    importSources: vi.fn(),
    previewImport: vi.fn(),
    applyImport: vi.fn(),
  },
} as unknown as AyanamiClient;

function syncStatus(overrides: Partial<SyncStatus> = {}): SyncStatus {
  return {
    enabled: true,
    configured: true,
    relayUrl: "https://relay.example.com",
    appId: "atm",
    deviceName: "Study PC",
    state: "error",
    lastError: null,
    lastSyncAt: new Date(Date.now() - 5 * 60_000).toISOString(),
    longPoll: true,
    secretStore: "plaintext",
    paired: [
      { id: "d1", name: "Pixel", kind: "android", state: "online", at: new Date().toISOString() },
    ],
    pendingCommands: 2,
    ...overrides,
  } as SyncStatus;
}

const dispatchStatus: DispatchStatus = {
  enabled: true,
  permissionMode: "bypassPermissions",
  maxConcurrent: 1,
  model: null,
  effort: null,
  claude: {
    found: true,
    path: "C:/Users/me/.local/bin/claude.exe",
    version: "2.1.93",
    loggedIn: false,
  },
  requestLedger: {
    lostBefore: "2026-12-01T00:00:00.000Z",
    lostUntil: "2026-12-10T00:00:00.000Z",
    unavailable: false,
  },
  runs: [
    {
      run: "r1",
      project: "ATM",
      key: "ATM-T-1",
      title: "Ship the panel",
      origin: "mobile",
      state: "failed",
      sessionId: "0f5e7c1a-1111-2222-3333-444455556666",
      createdAt: "2026-12-08T06:00:00.000Z",
      startedAt: "2026-12-08T06:00:02.000Z",
      endedAt: "2026-12-08T06:01:00.000Z",
      error: "启动失败：spawn claude ENOENT",
      errorCode: "LAUNCH_FAILED",
    },
    {
      run: "r2",
      project: "ATM",
      key: "ATM-T-2",
      title: "Queued work",
      origin: "desktop",
      state: "queued",
      sessionId: "aaaaaaaa-bbbb",
      createdAt: "2026-12-08T05:00:00.000Z",
    },
  ],
};

describe("phone sync and dispatch in English", () => {
  it("sync panel: a coded failure reads from the catalog, a raw one stays diagnostic", () => {
    const coded = render(
      createElement(MobileSyncPanel, { client, notify: vi.fn() }),
      seed([
        [
          ["sync-status"],
          syncStatus({ lastError: { code: "UNAUTHORIZED", message: "中继拒绝了 token" } as never }),
        ],
      ]),
    );
    expectEnglish(coded);
    for (const text of [
      "Phone sync",
      ">Error<",
      "Sync error: This request isn",
      "Development mode",
      "<dt>Pending commands</dt><dd>2</dd>",
      "5 minutes ago",
      "Android phone · last seen Just now",
      ">Online<",
      ">Add phone<",
    ]) {
      expect(coded).toContain(text);
    }
    const raw = render(
      createElement(MobileSyncPanel, { client, notify: vi.fn() }),
      seed([[["sync-status"], syncStatus({ lastError: "中继拒绝了 token" })]]),
    );
    expectEnglish(raw);
    expect(raw).toContain('Sync error: <code data-diagnostic="">');
    // 诊断原话不进悬停提示。
    expect(raw).not.toMatch(/title="[^"]*token/u);
  });

  it("sync setup form and pairing dialog", () => {
    const setup = render(
      createElement(MobileSyncPanel, { client, notify: vi.fn() }),
      seed([
        [["sync-status"], syncStatus({ enabled: false, configured: false, state: "disabled" })],
      ]),
    );
    expectEnglish(setup);
    for (const text of ["Relay address", "App ID", "Relay token", "Save and turn on", ">Off<"]) {
      expect(setup).toContain(text);
    }
    const pairing = render(
      createElement(PairingDialog, { client, notify: vi.fn(), close: vi.fn() }),
    );
    expectEnglish(pairing);
    expect(pairing).toContain("Add phone");
    expect(pairing).toContain('aria-label="Close"');
  });

  it("dispatch panel: failed run by errorCode with its raw tail as a diagnostic", () => {
    const markup = render(
      createElement(DispatchPanel, { client, notify: vi.fn() }),
      seed([[["dispatch-status"], dispatchStatus]]),
    );
    expectEnglish(markup);
    for (const text of [
      "Claude auto-start",
      "Not signed in",
      "<code>claude auth login</code>",
      "Skip all confirmations: Risky",
      "Recent dispatches",
      "From phone · Started",
      `atm-dispatch-error">${i18nFor("en").t.errors.dispatchRun.LAUNCH_FAILED.replaceAll("'", "&#x27;")}<`,
      'data-diagnostic="">启动失败：spawn claude ENOENT</code>',
      'aria-label="Copy the session ID of ATM-T-1"',
      ">Stop<",
      "phone dispatch log on this computer was damaged",
      ">Queued<",
    ]) {
      expect(markup).toContain(text);
    }
  });

  it("task drawer badge and hand-off button", () => {
    const data = seed([[["dispatch-status"], dispatchStatus]]);
    const badge = render(
      createElement(TaskDispatchBadge, { client, project: "ATM", taskKey: "ATM-T-1" }),
      data,
    );
    expectEnglish(badge);
    expect(badge).toContain("Claude failed");
    const button = render(
      createElement(TaskDispatchButton, {
        client,
        project: "ATM",
        taskKey: "ATM-T-9",
        task: { status: "READY" },
        notify: vi.fn(),
      }),
      data,
    );
    expect(button).toContain(">Hand to Claude</button>");
  });
});

describe("data tools in English", () => {
  it("project data modal lists backups and packages without Chinese", () => {
    const markup = render(
      createElement(ProjectDataModal, { client, project: "ATM", close: vi.fn(), notify: vi.fn() }),
      seed([
        [
          ["backups", "ATM"],
          [
            { id: "b1", scope: "STORE", sizeBytes: 4096, createdAt: "2026-12-08T06:00:00.000Z" },
            {
              id: "b2",
              scope: "STORE",
              kind: "WEEKLY",
              sizeBytes: 2048,
              createdAt: "2026-12-07T06:00:00.000Z",
            },
          ],
        ],
        [
          ["import-sources"],
          {
            packages: [
              {
                source: { kind: "PACKAGE", origin: "LEGACY_EXPORTS", name: "OLD.aytproj" },
                name: "OLD.aytproj",
                origin: "LEGACY_EXPORTS",
                sizeBytes: 2048,
                modifiedAt: "2026-09-01T00:00:00.000Z",
              },
            ],
            legacyBackups: [
              {
                source: { kind: "LEGACY_BACKUP", id: "lb" },
                id: "lb",
                importable: "AS_PROJECT",
                project: "LEG",
                reason: "DAILY",
                sizeBytes: 1024,
                createdAt: "2026-09-01T00:00:00.000Z",
              },
            ],
          },
        ],
      ]),
    );
    expectEnglish(markup);
    for (const text of [
      "Backup, restore and data exchange",
      // 没有种类时不留空位；只带 `kind` 的行按种类出叫法。
      "Full backup · Backup · 4.0 KB",
      "Full backup · Weekly backup · 2.0 KB",
      "Not verified",
      "Export .aytproj",
      "2.x export · ",
      "2.x project backup · LEG · DAILY",
      ">Preview<",
      "Import an old agenttask.md",
    ]) {
      expect(markup).toContain(text);
    }
  });

  it("import warnings go by warningCodes; without codes the original text shows", () => {
    const en = i18nFor("en");
    const preview = {
      warnings: ["源文件在首个一级标题前包含任务，已归入“导入任务”目标。", "未知的新警告"],
      warningCodes: ["TASKS_BEFORE_FIRST_HEADING", "SOMETHING_NEW"],
    };
    expect(importWarnings(preview, en.t)).toEqual([
      en.t.errors.importWarning.TASKS_BEFORE_FIRST_HEADING,
      "未知的新警告",
    ]);
    expect(importWarnings({ warnings: ["旧应答"] }, en.t)).toEqual(["旧应答"]);
    expect(importWarnings(preview, i18nFor("zh-CN").t)[0]).toBe(preview.warnings[0]);
  });

  it("data source conflict page with a failed previous choice", () => {
    const source: DataSourceState = {
      state: "SOURCE_CONFLICT",
      cause: "LEGACY_GONE",
      reason: "2.x 数据目录不存在",
      since: "2026-10-11T09:00:00.000Z",
      error: "SOURCE_KEEP_UNAVAILABLE: 没有发布物",
    };
    const markup = render(
      createElement(DataSourceChoicePage, { source, choose: async () => undefined }),
    );
    expectEnglish(markup);
    for (const text of [
      "Choose a data source",
      "You last went back to 2.x",
      'aria-label="Data source"',
      "<strong>Keep 3.0</strong>",
      "nothing to convert",
      "Your last choice didn",
      "Reason (as reported)",
      "Keep 3.0 and continue",
    ]) {
      expect(markup).toContain(text);
    }
    const starting = render(
      createElement(DataSourceChoicePage, {
        source: { state: "STARTING", choosing: true },
        choose: async () => undefined,
      }),
    );
    expectEnglish(starting);
    expect(starting).toContain("Starting with your choice");
  });

  it("damaged database page with an unusable backup and a listing failure", () => {
    const base = {
      state: "DAMAGED" as const,
      generation: "01K7GENERATION",
      reason: "文件不是数据库",
      command: "& 'C:/ATM/atm.exe' recover --offline",
      dataDir: "C:/Users/u/AppData/Local/AyanamiTaskManager3",
      backupsError: null,
    };
    const markup = render(
      createElement(DamagedDatabasePage, {
        source: {
          ...base,
          backups: [
            {
              id: "01K7NEWEST",
              kind: "DAILY",
              createdAt: "2026-12-08T06:00:00.000Z",
              status: "UNUSABLE",
              problem: "哈希不符",
            },
            {
              id: "01K7CHOSEN",
              kind: "MANUAL",
              createdAt: "2026-12-07T06:00:00.000Z",
              status: "USABLE",
              problem: null,
            },
          ],
        },
        copy: async () => undefined,
      }),
    );
    expectEnglish(markup);
    for (const text of [
      "needs restoring from a backup",
      "Choose &quot;Quit&quot; from the tray menu",
      "<code>quarantine</code>",
      "Copy restore command",
      "<code>--list</code>",
      "Full backups",
      ">Unusable<",
      "Used by the restore command by default",
    ]) {
      expect(markup).toContain(text);
    }
    const failed = render(
      createElement(DamagedDatabasePage, {
        source: { ...base, backups: null, backupsError: "io: 拒绝访问" },
        copy: async () => undefined,
      }),
    );
    expectEnglish(failed);
    expect(failed).toContain("Couldn&#x27;t list the backups: ");
  });

  it("deleted-project recovery panel", () => {
    const markup = render(
      createElement(DeletedBackupRecovery, { client, notify: vi.fn(), onProject: vi.fn() }),
    );
    expectEnglish(markup);
    expect(markup).toContain("Restore deleted projects from past backups");
    expect(markup).toContain('aria-label="Restore deleted projects from past backups"');
  });
});

function seed(entries: Array<[readonly unknown[], unknown]>): QueryClient {
  const queryClient = new QueryClient();
  for (const [key, value] of entries) queryClient.setQueryData(key, value);
  return queryClient;
}
