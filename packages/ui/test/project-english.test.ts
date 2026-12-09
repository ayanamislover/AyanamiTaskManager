import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, RegisteredProject } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { ProgressStripView } from "../src/features/project-progress-strip.js";
import { ProjectDiagnostics } from "../src/features/project-diagnostics.js";
import { ProjectReconcile } from "../src/features/project-reconcile.js";
import { ProjectSummary } from "../src/features/project-summary.js";
import { ProjectUpdateModal } from "../src/features/project-update-modal.js";
import { ProjectPage } from "../src/features/project.js";
import { GlobalTimelinePage, TimelineEventRow } from "../src/features/timeline.js";
import { i18nFor, LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { EngineeringMetricsPanel } from "../src/project-statistics-panel.js";
import { completionGateLines } from "../src/reconcile-actions.js";
import { CJK } from "./i18n-guard.js";

/**
 * ADR-018 第 5 节「英文渲染不漏中文」：项目页（第 3 批）的页头、摘要卡、进度条、诊断、对账、
 * 工程统计、项目更新对话框与时间线在 `en` 下用 ASCII 夹具渲染，输出里（文字与属性）不得有汉字或全角标点。
 * 服务端写下的中文说明（事件正文、对账建议、统计失败原因）是夹具的一部分：英文界面不得把它们显示出来，
 * 只有标了 `data-diagnostic` 的诊断原话例外。
 */
const english: LanguageState = { preference: "en", resolved: "en", source: "preference" };
const en = i18nFor("en");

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
  const visible = markup.replace(/<code[^>]*data-diagnostic[^>]*>[\s\S]*?<\/code>/gu, "");
  expect(visible.match(new RegExp(CJK.source, "gu")) ?? []).toEqual([]);
}

const client = {
  tasks: { pageForUi: vi.fn(), progressStripForUi: vi.fn(), patchAsUser: vi.fn() },
  projects: {
    recordPage: vi.fn(),
    archive: vi.fn(),
    restore: vi.fn(),
    trash: vi.fn(),
    brief: vi.fn(),
    agents: vi.fn(),
    updates: vi.fn(),
    reconciliation: vi.fn(),
    milestones: vi.fn(),
    engineeringMetrics: vi.fn(),
    draftUpdate: vi.fn(),
    publishUpdate: vi.fn(),
  },
  overview: vi.fn(),
  events: vi.fn(),
  savedViews: { list: vi.fn(), create: vi.fn(), remove: vi.fn() },
} as unknown as AyanamiClient;

const reconciliation = {
  attentionCount: 3,
  items: [
    {
      taskKey: "ATM-T-7",
      title: "Half done",
      status: "IN_PROGRESS",
      classification: "UNOWNED",
      reason: "in_flight_without_claim",
      ageSeconds: 3 * 86_400,
      session: null,
      suggestedAction: "没人在做：看最后进度与证据",
      evidencePaths: [],
      version: 5,
      hasEvidence: true,
      reportedProgress: 90,
      lastProgress: "Tests green, docs left",
    },
    {
      taskKey: "ATM-T-8",
      title: "Parent",
      status: "IN_PROGRESS",
      classification: "CLOSABLE_PARENT",
      reason: "all_children_closed",
      ageSeconds: 30,
      session: null,
      suggestedAction: "子任务都已结束",
      evidencePaths: [],
      version: 2,
      hasEvidence: false,
      reportedProgress: null,
      lastProgress: null,
    },
    {
      taskKey: "ATM-T-9",
      title: "Maybe done",
      status: "READY",
      classification: "POSSIBLY_COMPLETE",
      reason: "all_explicit_acceptance_paths_exist_and_never_claimed",
      ageSeconds: 7200,
      session: { displayName: "Codex", connectionState: "CLOSED" },
      suggestedAction: "人工核对产物内容与验收条件",
      evidencePaths: ["docs/a.md", "docs/b.md"],
      version: 1,
      hasEvidence: false,
      reportedProgress: null,
      lastProgress: null,
    },
  ],
};

function seeded(): QueryClient {
  const queryClient = new QueryClient();
  queryClient.setQueryData(["brief", "ATM"], { objective: "Ship 3.3", milestone: null });
  queryClient.setQueryData(["overview"], {
    projects: [
      {
        code: "ATM",
        health: "AT_RISK",
        last_activity_at: "2026-08-28T00:00:00.000Z",
        progress: 64,
        progress_source: "CHILDREN",
        next_target_date: null,
        last_project_update_at: null,
      },
    ],
    recentEvents: [],
  });
  queryClient.setQueryData(
    ["agents", "ATM"],
    [
      {
        id: "s-1",
        agentId: "codex",
        displayName: "Codex",
        connectionState: "ONLINE",
        currentTaskKey: null,
        git: { branch: null, worktreeRoot: "R:/work/atm" },
      },
    ],
  );
  queryClient.setQueryData(
    ["project-updates", "ATM"],
    [
      {
        id: "u-1",
        status: "PUBLISHED",
        summary: "On schedule",
        health: "ON_TRACK",
        publishedAt: "2026-08-28T01:00:00.000Z",
      },
    ],
  );
  queryClient.setQueryData(["reconciliation", "ATM"], reconciliation);
  queryClient.setQueryData(["saved-views", "ATM"], []);
  queryClient.setQueryData(["milestones", "ATM"], []);
  return queryClient;
}

const workItems = [
  {
    id: "a",
    key: "ATM-T-1",
    title: "Write docs",
    status: "IN_PROGRESS",
    progress: 40,
    claimedBySessionId: "s-1",
  },
  { id: "b", key: "ATM-T-2", title: "Next one", status: "READY", priority: "CRITICAL" },
  { id: "c", key: "ATM-T-3", title: "Stuck", status: "BLOCKED" },
];

describe("项目页英文渲染不漏中文（第 3 批）", () => {
  it("页头动作与摘要卡", () => {
    const project = {
      code: "ATM",
      name: "AyanamiTaskManager",
      description: "",
      lifecycle: "ARCHIVED",
    } as unknown as RegisteredProject;
    const page = render(
      createElement(ProjectPage, {
        client,
        project,
        notify: vi.fn(),
        openTask: vi.fn(),
        onExit: vi.fn(),
      }),
      seeded(),
    );
    expectNoChinese(page);
    for (const text of [
      "Workspace for project ATM.",
      "Publish update",
      "Data tools",
      "Start agent session",
      "Restore project",
      "Move to Trash",
      "New task",
      "Project diagnostics",
    ])
      expect(page).toContain(text);

    const summary = render(
      createElement(ProjectSummary, {
        client,
        projectCode: "ATM",
        workItems,
        openTask: vi.fn(),
      }),
      seeded(),
    );
    expectNoChinese(summary);
    for (const text of [
      "Current objective",
      "Ship 3.3",
      "Not set",
      "At risk",
      "From subtasks",
      "Last update None",
      "1 online",
      "Claimed tasks: 1",
      "Nothing claimed",
      "Not Git",
      "On track",
      "1 ready",
      "Critical",
      "No reason given",
    ])
      expect(summary).toContain(text);

    const incomplete = render(
      createElement(ProjectSummary, {
        client,
        projectCode: "ATM",
        workItems: [],
        tasksIncomplete: { reading: true, error: false },
        openTask: vi.fn(),
      }),
      new QueryClient(),
    );
    expectNoChinese(incomplete);
    expect(incomplete).toContain("Still loading tasks");
  });

  it("进度条、诊断条与对账列表；对账建议不用服务端的中文", () => {
    const strip = render(
      createElement(ProgressStripView, {
        counts: { since: "", done: 1, active: 2, waiting: 3, ready: 4 },
      }),
    );
    expectNoChinese(strip);
    expect(strip).toContain('aria-label="Done: 1, In progress: 2, Needs you: 3, Ready: 4"');
    expect(strip).toContain("done since launch");
    expectNoChinese(render(createElement(ProgressStripView, { counts: null })));

    const queryClient = seeded();
    const diagnostics = render(
      createElement(ProjectDiagnostics, {
        client,
        projectCode: "ATM",
        openTask: vi.fn(),
        diagnostics: {
          attention: false,
          atTop: false,
          open: true,
          setOpen: vi.fn(),
          reconciliationAttention: 3,
        },
      }),
      queryClient,
    );
    expectNoChinese(diagnostics);
    expect(diagnostics).toContain("3 tasks need reconciling");

    const list = render(
      createElement(ProjectReconcile, { client, projectCode: "ATM", openTask: vi.fn() }),
      queryClient,
    );
    expectNoChinese(list);
    for (const text of [
      "ATM-T-7 · In progress · for 3 days · Progress 90% · Has evidence",
      "for under a minute",
      "for 2 hours",
      "Session: Codex · Closed",
      "Artifacts found: docs/a.md, docs/b.md",
      'aria-label="Actions for ATM-T-7"',
      "Submit for review",
      "Back to Ready",
      "No one on it",
      "Ready to close",
      "Possibly done",
    ])
      expect(list).toContain(text);

    const empty = new QueryClient();
    empty.setQueryData(["reconciliation", "ATM"], { attentionCount: 0, items: [] });
    const none = render(
      createElement(ProjectReconcile, { client, projectCode: "ATM", openTask: vi.fn() }),
      empty,
    );
    expectNoChinese(none);
    expect(none).toContain("No tasks need reconciling right now");
  });

  it("完成闸门的原因说成英文", () => {
    const lines = completionGateLines(
      {
        code: "COMPLETION_GATE_FAILED",
        details: {
          reasons: [
            { code: "CHECKLIST_INCOMPLETE" },
            { code: "EVIDENCE_MISSING" },
            { code: "EVIDENCE_MISSING" },
            { code: "CHILD_INCOMPLETE", task_key: "ATM-T-2" },
            { code: "BLOCKER_ACTIVE", blocker_key: "ATM-B-1" },
            { code: "DEPENDENCY_INCOMPLETE", task_key: "ATM-T-3", cancelled: true },
            { code: "VERIFICATION_REQUIRED" },
            { code: "CURRENT_STATE_INVALID" },
          ],
          truncation: [{ predicate: "children", omitted: 2 }],
        },
      },
      en.t,
    );
    expect(lines).toEqual([
      "1 checklist item isn't done",
      "2 checklist items need evidence",
      "Subtask ATM-T-2 isn't finished",
      "Blocker ATM-B-1 isn't cleared",
      "Dependency ATM-T-3 was cancelled",
      "2 more subtasks aren't finished (not listed)",
      "This task has to be reviewed first",
      "It can't be completed from its current status",
    ]);
    expect(completionGateLines({ code: "COMPLETION_GATE_FAILED" }, en.t)).toEqual([
      "Some completion conditions aren't met",
    ]);
  });

  it("工程统计：指标与不可用说明；服务端的失败原话只进诊断区", () => {
    const metrics = new QueryClient();
    metrics.setQueryData(["engineering-metrics", "ATM"], {
      available: true,
      project: {
        sourceLoc: 12_345,
        testLoc: 678,
        fileCount: 90,
        dependencyCount: 12,
        netLoc7d: 6_000,
        netLoc30d: -40,
        largestFiles: [{ path: "src/a.ts", loc: 590 }],
        highChurnFiles: [{ path: "src/b.ts", churn: 14 }],
        head: "0123456789abcdef",
        capturedAt: "2026-08-28T00:00:00.000Z",
      },
    });
    const panel = render(
      createElement(EngineeringMetricsPanel, {
        client,
        projectCode: "ATM",
        formatCapturedAt: en.format.time,
      }),
      metrics,
    );
    expectNoChinese(panel);
    for (const text of [
      "Engineering stats",
      "12,345",
      "Net LOC (7d)",
      "A lot of code changed",
      "590 LOC",
      "High churn (30d)",
      "HEAD 0123456789 · Aug 28,",
    ])
      expect(panel).toContain(text);

    for (const [data, detail] of [
      [{ available: false, reason: "NO_SOURCE_PATH", message: "项目没有源码目录" }, "no source"],
      [{ available: false, reason: "NO_DATA", message: "还没有统计" }, "Refresh stats"],
      [
        { available: false, reason: "METRICS_FAILED", message: "GIT_METRICS_FAILED: 不是仓库" },
        "readable Git repository",
      ],
    ] as const) {
      const unavailable = new QueryClient();
      unavailable.setQueryData(["engineering-metrics", "ATM"], data);
      const markup = render(
        createElement(EngineeringMetricsPanel, {
          client,
          projectCode: "ATM",
          formatCapturedAt: en.format.time,
        }),
        unavailable,
      );
      expectNoChinese(markup);
      expect(markup).toContain(detail);
    }
  });

  it("项目更新对话框", () => {
    const markup = render(
      createElement(ProjectUpdateModal, {
        client,
        project: "ATM",
        close: vi.fn(),
        notify: vi.fn(),
      }),
      seeded(),
    );
    expectNoChinese(markup);
    for (const text of ["Publish project update", "Generate draft", "Recently published"])
      expect(markup).toContain(text);
  });

  it("时间线：事件正文按类型取英文，服务端的中文说明不显示", () => {
    const row = render(
      createElement(TimelineEventRow, {
        event: {
          sequence: 42,
          type: "work.progressed",
          title: "更新任务进度",
          detail: "ATM-T-0001「一」 更新进度（40% → 50%）：做了",
          projectName: "AyanamiTaskManager",
          key: "ATM-T-0001",
          actor: "USER",
          created_at: "2026-08-28T00:00:00.000Z",
        },
      }),
    );
    expectNoChinese(row);
    for (const text of ["Task progress updated", "ATM-T-0001", "Desktop user"])
      expect(row).toContain(text);
    const unknown = render(
      createElement(TimelineEventRow, {
        event: { seq: 1, type: "something.new", summary: "新东西", actor: "SYSTEM" },
      }),
    );
    expectNoChinese(unknown);
    expect(unknown).toContain("Project changed");
    expect(unknown).toContain("System");

    const timeline = new QueryClient();
    timeline.setQueryData(["overview"], {
      recentEvents: [{ seq: 2, type: "backup.created", detail: "创建备份", actor: "SYSTEM" }],
    });
    const global = render(createElement(GlobalTimelinePage, { client }), timeline);
    expectNoChinese(global);
    for (const text of ["Global timeline", "Show system events", "Only 1 recent system event"])
      expect(global).toContain(text);
  });
});
