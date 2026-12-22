import { createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, RegisteredProject } from "@ayanami-task/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CommandPalette } from "../src/features/command-palette.js";
import { OverviewPage, TasksAcrossProjectsView } from "../src/features/overview.js";
import { NeedsYouList } from "../src/features/overview-inbox.js";
import { ProjectWizard, ProjectsPage } from "../src/features/projects.js";
import { QuickPage } from "../src/features/quick.js";
import { LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { AppShell } from "../src/shell/app-shell.js";
import { ServiceStatus } from "../src/shell/service-status.js";
import { CJK } from "./i18n-guard.js";

// ADR-018 第 5 节「英文渲染不漏中文」：第 1 批（外壳、总览、项目、临时任务、全局搜索）在 en 下用 ASCII 夹具渲染，
// 输出的文字与属性里不得有汉字或全角标点。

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
  expect(markup.match(new RegExp(CJK.source, "gu")) ?? []).toEqual([]);
}

function project(overrides: Partial<RegisteredProject> = {}): RegisteredProject {
  return {
    id: "project-id",
    code: "ATM",
    name: "AyanamiTaskManager",
    description: "",
    lifecycle: "ACTIVE",
    sourcePaths: [],
    version: 1,
    ...overrides,
  } as RegisteredProject;
}

const client = {
  overview: vi.fn(),
  settings: { list: vi.fn(async () => []) },
  quick: { list: vi.fn(), create: vi.fn(), patch: vi.fn(), promote: vi.fn() },
  tasks: { pageForUi: vi.fn() },
  projects: { list: vi.fn(), trashed: vi.fn() },
  search: vi.fn(),
  status: vi.fn(),
} as unknown as AyanamiClient;

const settled = (items: unknown[]) => ({
  owner: "ATM",
  items,
  hasMore: false,
  loading: false,
  error: null,
  cursor: undefined,
  seenCursors: [],
});

describe("第 1 批英文渲染", () => {
  beforeEach(() => {
    vi.stubGlobal("window", {
      localStorage: { getItem: vi.fn(() => null), setItem: vi.fn() },
    });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("外壳：侧栏、顶栏、服务状态灯", () => {
    const markup = render(
      createElement(AppShell, {
        route: "project:ATM",
        onRoute: vi.fn(),
        projects: [project({ name: "A very long ASCII project name for the sidebar" })],
        title: "Overview",
        theme: "light",
        statusSlot: createElement(ServiceStatus, {
          error: new Error("connect ECONNREFUSED 127.0.0.1:4394"),
          loading: false,
        }),
        content: null,
        onSearch: vi.fn(),
        onToggleTheme: vi.fn(),
        onCreate: vi.fn(),
      }),
    );
    expectEnglish(markup);
    expect(markup).toContain('aria-label="Main navigation"');
    expect(markup).toContain("<span>Workspace</span>");
    expect(markup).toContain('aria-label="Active projects"');
    expect(markup).toContain("Search tasks, records, and projects<kbd>Ctrl K</kbd>");
    expect(markup).toContain('aria-label="Switch to dark mode"');
    expect(markup).toContain("New task<kbd>Ctrl N</kbd>");
    expect(markup).toContain("Local service</span>Error<");
    // 没有码的错误在英文下走带码的兜底（ADR-018 第 3 节），前缀照样来自目录。
    expect(markup).toContain('title="Couldn&#x27;t read the project list: ');
    // 英文界面下长 ASCII 名称是常态，不提示「建议改用简洁中文名称」。
    expect(markup).toContain('title="A very long ASCII project name for the sidebar"');
  });

  it("总览：页头结论、概况、项目提醒、临时任务与项目卡片", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["overview"], {
      sequence: 42,
      projects: [
        project({
          active_count: 2,
          blocked_count: 1,
          waiting_user_count: 1,
          waiting_agent_count: 0,
          overdue_count: 3,
          stale_claim_count: 1,
          unowned_count: 2,
          active_agent_count: 1,
          last_project_update_at: null,
          health: "AT_RISK",
          progress: 40,
          progress_source: "CHECKLIST",
          last_activity_at: "2026-08-28T00:00:00.000Z",
        } as Partial<RegisteredProject>),
      ],
      quick: { blocked: 0 },
      recentEvents: [],
      lastBackup: { type: "backup.failed" },
    });
    queryClient.setQueryData(
      ["quick"],
      [{ id: "q-1", key: "Q-1", title: "Check logs", status: "OPEN", version: 1 }],
    );
    queryClient.setQueryData(
      ["projects", "trash"],
      [project({ code: "OLD", lifecycle: "TRASHED", restoreRequest: { requestedBy: "codex" } })],
    );
    queryClient.setQueryData(["tasks", "all", "ui", "open", "ATM", "ATM"], {
      ATM: settled([{ key: "ATM-T-1", title: "Pick a name", status: "WAITING_USER" }]),
    });
    const markup = render(
      createElement(OverviewPage, {
        client,
        onProject: vi.fn(),
        onQuick: vi.fn(),
        notify: vi.fn(),
        TimelineEventRow: () => null,
      }),
      queryClient,
    );
    expectEnglish(markup);
    expect(markup).toContain("<h1>Overview</h1><p>1 item needs you. 2 tasks are in progress.</p>");
    expect(markup).toContain("Tasks in progress");
    expect(markup).toContain("seq 42");
    expect(markup).toContain("AyanamiTaskManager: 3 items are overdue");
    expect(markup).toContain("AyanamiTaskManager: 1 stale agent claim");
    expect(markup).toContain("AyanamiTaskManager: 2 in-progress tasks are unattended");
    // 没发过项目更新不是要用户处理的事，不进提醒。
    expect(markup).not.toContain("no project update published yet");
    expect(markup).toContain("codex asked to restore AyanamiTaskManager from the Trash");
    expect(markup).toContain("The last automatic backup failed");
    expect(markup).toContain("No events yet");
    expect(markup).toContain('aria-label="Complete Check logs"');
    expect(markup).toContain("No milestone set");
    expect(markup).toContain("From checklist");
    expect(markup).toContain("Last activity ");
  });

  it("等你处理、跨项目任务表与它们的空态", () => {
    const inbox = render(
      createElement(NeedsYouList, {
        tasks: [
          {
            project: "ATM",
            key: "ATM-T-1",
            title: "Pick a name",
            status: "VERIFYING",
            reason: "",
            updatedAt: "2026-08-28T00:00:00.000Z",
          },
        ],
        onTask: vi.fn(),
      }),
    );
    expectEnglish(inbox);
    expect(inbox).toContain("<b>In review</b>");
    expectEnglish(render(createElement(NeedsYouList, { tasks: [], onTask: vi.fn() })));

    const entry = (items: unknown[]) => ({
      key: "ATM",
      items,
      loadedCount: items.length,
      hasMore: false,
      isLoading: false,
      isFetchingNextPage: false,
      error: null,
    });
    const table = render(
      createElement(TasksAcrossProjectsView, {
        entries: [entry([{ key: "ATM-T-2", title: "Ship it", status: "IN_PROGRESS" }])],
        projects: [project()],
        mode: "active",
        onTask: vi.fn(),
        onRetry: vi.fn(),
      }),
    );
    expectEnglish(table);
    expect(table).toContain("<th>Assignee</th>");
    expect(table).toContain('aria-label="Open task ATM-T-2: Ship it"');
    expect(table).toContain("Unassigned");
    const empty = render(
      createElement(TasksAcrossProjectsView, {
        entries: [entry([])],
        projects: [project()],
        mode: "blocked",
        onTask: vi.fn(),
        onRetry: vi.fn(),
      }),
    );
    expectEnglish(empty);
    expect(empty).toContain("Nothing blocked or waiting");
  });

  it("项目页：列表、垃圾箱里的恢复请求、新建项目向导", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["projects"], [project()]);
    queryClient.setQueryData(
      ["projects", "trash"],
      [
        project({
          id: "old",
          code: "OLD",
          name: "Old project",
          lifecycle: "TRASHED",
          restoreRequest: {
            id: "r-1",
            requestedBy: "codex",
            sourceCwd: null,
            updatedAt: "2026-08-28T00:00:00.000Z",
            requestCount: 3,
          },
        } as Partial<RegisteredProject>),
      ],
    );
    const page = render(
      createElement(ProjectsPage, { client, onProject: vi.fn(), notify: vi.fn() }),
      queryClient,
    );
    expectEnglish(page);
    expect(page).toContain("No description yet");
    expect(page).toContain("Trash (1)");
    expect(page).toContain("1 agent restore request is waiting for your approval");
    expect(page).toContain("codex asked to restore this project");
    expect(page).toContain("requested 3 times");
    expect(page).toContain('aria-label="Approve restoring Old project"');
    const wizard = render(
      createElement(ProjectWizard, {
        client,
        close: vi.fn(),
        notify: vi.fn(),
        onCreated: vi.fn(),
      }),
    );
    expectEnglish(wizard);
    expect(wizard).toContain("Objective &amp; milestone");
    expect(wizard).toContain("Collaboration mode");
  });

  it("临时任务页与全局搜索", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["projects"], [project()]);
    queryClient.setQueryData(
      ["quick"],
      [
        {
          id: "q-1",
          key: "Q-1",
          title: "Check logs",
          status: "OPEN",
          version: 1,
          updatedAt: "2026-08-28T00:00:00.000Z",
        },
      ],
    );
    const quick = render(createElement(QuickPage, { client, notify: vi.fn() }), queryClient);
    expectEnglish(quick);
    expect(quick).toContain('placeholder="Add a quick task"');
    expect(quick).toContain("Promote");
    expect(quick).toContain("Q-1 · Updated ");
    const palette = render(
      createElement(CommandPalette, {
        client,
        projects: [],
        close: vi.fn(),
        onProject: vi.fn(),
        onTask: vi.fn(),
        onRecord: vi.fn(),
        onQuick: vi.fn(),
      }),
    );
    expectEnglish(palette);
    expect(palette).toContain('placeholder="Search projects, tasks, records, and quick tasks"');
  });
});
