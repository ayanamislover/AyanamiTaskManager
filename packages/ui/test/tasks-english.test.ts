import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { CreateRecordModal } from "../src/features/create-record-modal.js";
import { CreateTaskModal } from "../src/features/create-task-modal.js";
import {
  EMPTY_PROJECT_TASK_FILTERS,
  ProjectTaskControls,
  type ProjectTaskView,
} from "../src/features/project-task-controls.js";
import { ProjectTaskViews } from "../src/features/project-task-views.js";
import { TaskActivity } from "../src/features/task-drawer-parts.js";
import { TaskDrawer } from "../src/features/task-drawer.js";
import { LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { CJK } from "./i18n-guard.js";

/**
 * ADR-018 第 5 节「英文渲染不漏中文」：任务区（第 2 批）的抽屉、视图、筛选条与两个新建对话框
 * 在 `en` 下用 ASCII 夹具渲染，输出里（文字与属性）不得有汉字或全角标点。
 */
const english: LanguageState = { preference: "en", resolved: "en", source: "preference" };

function render(element: ReactElement, queryClient = new QueryClient()): string {
  return renderToStaticMarkup(
    createElement(
      LanguageProvider,
      { bridge: { language: english } },
      createElement(QueryClientProvider, { client: queryClient }, element),
    ),
  );
}

function expectNoChinese(markup: string) {
  expect(markup.match(new RegExp(CJK.source, "gu")) ?? []).toEqual([]);
}

const client = {
  tasks: {
    get: vi.fn(),
    getForUi: vi.fn(),
    patchAsUser: vi.fn(),
    checklistAsUser: vi.fn(),
    createAsUser: vi.fn(),
  },
  projects: {
    engineeringMetrics: vi.fn(),
    agentPage: vi.fn(),
    milestones: vi.fn(),
    objectives: vi.fn(),
  },
  savedViews: { list: vi.fn(), create: vi.fn(), remove: vi.fn() },
  recordAsUser: vi.fn(),
} as unknown as AyanamiClient;

const tasks = [
  {
    id: "t-1",
    key: "ATM-T-1",
    title: "Write docs",
    status: "BLOCKED",
    priority: "HIGH",
    assigneeAgentId: "USER",
    milestoneId: "m-1",
    progressSource: "REPORTED",
    blockedReason: "Waiting for API",
    updatedAt: "2026-08-28T01:00:00.000Z",
    progress: 20,
    parentId: null,
    discoveredCount: 2,
  },
  {
    id: "t-2",
    key: "ATM-T-2",
    title: "Child",
    status: "VERIFYING",
    priority: "NORMAL",
    assigneeAgentId: null,
    updatedAt: "2026-08-28T02:00:00.000Z",
    progress: 80,
    parentId: "t-1",
    discoveredFrom: "ATM-T-1",
  },
];

const records = [
  {
    id: "r-1",
    key: "ATM-R-1",
    kind: "DECISION",
    sourceType: "AGENT",
    title: "Use plain objects",
    topic: "i18n",
    subjectKey: "adr:18",
    summary: "No library",
    relatedRecords: ["ATM-R-0", "ATM-R-2"],
    detail: "Long form",
    updatedAt: "2026-08-28T03:00:00.000Z",
  },
];

function collection(items: unknown[]) {
  return {
    items,
    loadedCount: items.length,
    hasMore: false,
    isLoading: false,
    isFetchingNextPage: false,
    error: null,
    retry: vi.fn(),
  };
}

function renderView(view: ProjectTaskView, filtered: unknown[] = tasks, events: unknown[] = []) {
  return render(
    createElement(ProjectTaskViews, {
      view,
      tasks: collection(tasks),
      records: collection(records),
      events: { isLoading: false, data: { events }, error: null, refetch: vi.fn() },
      filteredTasks: filtered,
      sortedTasks: filtered.slice(0, 1),
      closedRows: filtered.slice(1),
      closedTasks: {
        items: tasks.slice(1),
        total: 5,
        hasMore: true,
        isLoading: false,
        isFetchingMore: false,
        error: null,
        loadMore: vi.fn(),
      },
      taskSort: { field: "status", direction: "asc" },
      onTaskSort: vi.fn(),
      onOpenTask: vi.fn(),
      onExtractKnowledge: vi.fn(),
    } as never),
  );
}

describe("task area renders in English", () => {
  it("task drawer: actions, progress, sessions, checklist, relations and metrics", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["task", "ATM", "ATM-T-1", "full"], {
      id: "t-1",
      key: "ATM-T-1",
      title: "Write docs",
      description: "",
      status: "IN_PROGRESS",
      phase: "IN_PROGRESS",
      waitingOn: "AGENT",
      waitingFor: "Review the draft",
      version: 1,
      progress: 40,
      reportedProgress: 50,
      progressSource: "CHECKLIST",
      targetDate: "2026-09-01",
      acceptance: [],
      checklist: [
        {
          id: "c-1",
          version: 1,
          title: "Run tests",
          status: "SKIPPED",
          evidenceRequired: true,
          evidence: ["ci green"],
          weight: 2,
        },
      ],
      relations: [
        { type: "BLOCKS", direction: "INCOMING", taskKey: "ATM-T-9" },
        { type: "DISCOVERED_FROM", direction: "INCOMING", taskKey: "ATM-T-8" },
        { type: "SOMETHING", direction: "OUTGOING", taskKey: "ATM-T-7" },
      ],
    });
    queryClient.setQueryData(["task", "ATM", "ATM-T-1", "execution-sessions"], {
      pages: [
        {
          items: [{ id: "s-1", agentId: "", connectionState: "ONLINE", git: null }],
          nextCursor: null,
        },
      ],
      pageParams: [null],
    });
    queryClient.setQueryData(["engineering-metrics", "ATM", "ATM-T-1"], {
      available: true,
      workItem: {
        metrics: {
          filesChanged: 1,
          filesCreated: 0,
          filesDeleted: 0,
          linesAdded: 3,
          linesDeleted: 1,
          netLines: 2,
          sourceLinesAdded: 3,
          testLinesAdded: 0,
          dependenciesAdded: ["react"],
        },
      },
    });
    const markup = render(
      createElement(TaskDrawer, {
        client,
        project: "ATM",
        taskKey: "ATM-T-1",
        close: vi.fn(),
        notify: vi.fn(),
      }),
      queryClient,
    );
    for (const text of [
      'aria-label="Task details"',
      'aria-label="Collapse task details"',
      "Block",
      "Submit for review",
      "Computed 40%",
      "From checklist",
      "1/1 stage · weight 2/2",
      "Agent reported: 50%",
      "<h3>Waiting</h3><p>Review the draft</p>",
      "Activity",
      "Target date",
      "Checklist",
      "Restore",
      "<dt>Depends on</dt>",
      "<dt>Discovered</dt>",
      "<dt>Related</dt>",
      "Code changes",
      "New dependencies: react",
    ]) {
      expect(markup).toContain(text);
    }
    expectNoChinese(markup);
    const activity = render(
      createElement(TaskActivity, {
        sessions: [
          { id: "s-1", agentId: "", connectionState: "ONLINE", git: null },
          { id: "s-2", agentId: "codex", connectionState: "CLOSED", git: { branch: "main" } },
        ],
        sessionsFailed: true,
        metrics: null,
      }),
    );
    for (const text of ["Agent sessions", "Unnamed agent", "Not a Git repo", "Branch", "HEAD"])
      expect(activity).toContain(text);
    expectNoChinese(activity);
  });

  it("controls, list, board, tree and records views", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["saved-views", "ATM"], []);
    queryClient.setQueryData(["milestones", "ATM"], [{ id: "m-1", title: "M1" }]);
    const controls = render(
      createElement(ProjectTaskControls, {
        client,
        project: "ATM",
        tasks,
        view: "list",
        onViewChange: vi.fn(),
        filters: { ...EMPTY_PROJECT_TASK_FILTERS, blockedOnly: true },
        onFiltersChange: vi.fn(),
        notify: vi.fn(),
      }),
      queryClient,
    );
    for (const text of [
      "Hierarchy",
      "Saved views",
      "All statuses",
      "Blocked only",
      "Clear filters",
    ])
      expect(controls).toContain(text);
    expectNoChinese(controls);

    const list = renderView("list");
    for (const text of [
      'aria-label="Sort by status"',
      "Sorted ascending. Click to reverse.",
      "Blocker / waiting",
      "Desktop user",
      "Unassigned",
      "Recently closed",
      "Showing 1 of 5",
      "4 more closed tasks not loaded",
      "Open task ATM-T-1: Write docs",
    ])
      expect(list).toContain(text);
    expectNoChinese(list);

    const board = renderView("board");
    expect(board).toContain("Not started");
    expect(board).toContain("Review &amp; done");
    expectNoChinese(board);

    const tree = renderView("tree");
    expect(tree).toContain("Found while working on ATM-T-1");
    expect(tree).toContain("Found 2");
    expectNoChinese(tree);

    const recordView = renderView("records");
    for (const text of [
      "Decision",
      "Topic: i18n",
      "Related records: ATM-R-0, ATM-R-2",
      "Draft a shared knowledge entry",
    ])
      expect(recordView).toContain(text);
    expectNoChinese(recordView);

    const empty = renderView("list", []);
    expect(empty).toContain("Results are incomplete");
    expectNoChinese(empty);
  });

  it("timeline empty state (the system-events toggle belongs to the timeline batch)", () => {
    const markup = renderView("timeline", tasks, [
      { id: "e-1", type: "backup.created", actor: "SYSTEM", createdAt: "2026-08-28T01:00:00Z" },
    ]);
    const emptyState = markup.slice(markup.indexOf('class="atm-empty"'));
    expect(emptyState).toContain("No project events");
    expect(emptyState).toContain("Only 1 system event.");
    expectNoChinese(emptyState);
  });

  it("new task and new record dialogs", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["objectives", "ATM"], [{ id: "o-1", status: "ACTIVE" }]);
    const task = render(
      createElement(CreateTaskModal, { client, project: "ATM", close: vi.fn(), notify: vi.fn() }),
      queryClient,
    );
    for (const text of ["New task", "Acceptance criteria", "One per line", "Create task", "Normal"])
      expect(task).toContain(text);
    expectNoChinese(task);

    const record = render(
      createElement(CreateRecordModal, { client, project: "ATM", close: vi.fn(), notify: vi.fn() }),
    );
    for (const text of ["New project record", "Subject key (optional)", "Decision", "Save record"])
      expect(record).toContain(text);
    expectNoChinese(record);
  });
});
