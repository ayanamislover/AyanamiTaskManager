import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { ProjectSummary } from "../src/features/project-summary.js";

const summaryPath = join(process.cwd(), "packages", "ui", "src", "features", "project-summary.tsx");

it("管理摘要与上方任务区保留统一模块间距", () => {
  const source = readFileSync(summaryPath, "utf8");
  const css = readFileSync(
    join(process.cwd(), "packages/ui/src/styles/features-primary.css"),
    "utf8",
  );
  expect(source).toContain("atm-management-grid atm-project-management");
  expect(css.match(/\.atm-project-management\s*\{([^}]+)\}/u)?.[1]).toContain("margin-top: 18px");
});
const diagnosticsPath = join(
  process.cwd(),
  "packages",
  "ui",
  "src",
  "features",
  "project-diagnostics.tsx",
);
const reconcilePath = join(
  process.cwd(),
  "packages",
  "ui",
  "src",
  "features",
  "project-reconcile.tsx",
);

function client(): AyanamiClient {
  return {
    projects: {
      brief: vi.fn(),
      agents: vi.fn(),
      updates: vi.fn(),
      reconciliation: vi.fn(),
      engineeringMetrics: vi.fn(),
    },
    overview: vi.fn(),
  } as unknown as AyanamiClient;
}

function renderSummary() {
  const queryClient = new QueryClient();
  queryClient.setQueryData(["brief", "ATM"], {
    objective: "完成稳定版",
    milestone: "UI 模块化",
  });
  queryClient.setQueryData(["overview"], {
    projects: [
      {
        code: "ATM",
        health: "ON_TRACK",
        last_activity_at: "2026-08-28T00:00:00.000Z",
        progress: 64,
        progress_source: "TASKS",
        next_target_date: "2026-08-29",
        last_project_update_at: "2026-08-28T01:00:00.000Z",
      },
    ],
  });
  queryClient.setQueryData(
    ["agents", "ATM"],
    [
      {
        id: "session-1",
        displayName: "Codex UI",
        connectionState: "ONLINE",
        currentTaskKey: "ATM-T-0261",
        git: {
          branch: "ayanamislover/complete-implementation",
          worktreeRoot: "R:/Project_All/ATM",
        },
      },
    ],
  );
  queryClient.setQueryData(
    ["project-updates", "ATM"],
    [
      {
        status: "PUBLISHED",
        summary: "UI 模块化按计划推进",
        health: "ON_TRACK",
        publishedAt: "2026-08-28T01:00:00.000Z",
      },
    ],
  );
  queryClient.setQueryData(["reconciliation", "ATM"], {
    attentionCount: 1,
    items: [
      {
        taskKey: "ATM-T-0261",
        title: "提取 Project Summary",
        classification: "STALLED",
        ageSeconds: 3600,
        session: null,
        evidencePaths: ["packages/ui/src/features/project-summary.tsx"],
        suggestedAction: "检查最新进度",
      },
    ],
  });
  const workItems = [
    {
      id: "in-progress",
      key: "ATM-T-0261",
      title: "提取 Project Summary",
      status: "IN_PROGRESS",
      progress: 64,
      claimedBySessionId: "session-1",
    },
    { id: "ready", key: "ATM-T-0262", title: "提取任务视图", status: "READY", priority: "HIGH" },
    {
      id: "blocked",
      key: "ATM-T-0263",
      title: "提取 Task Drawer",
      status: "BLOCKED",
      blockedReason: "等待上游",
    },
    // 搁置的哪张卡片都不提（ATM-T-1336）。
    ...["READY", "BLOCKED", "IN_PROGRESS"].map((status) => ({
      id: `shelved-${status}`,
      key: `ATM-T-09-${status}`,
      title: "先放一边",
      status,
      shelvedAt: "2026-08-28T00:00:00.000Z",
    })),
  ];
  return renderToStaticMarkup(
    createElement(
      QueryClientProvider,
      { client: queryClient },
      createElement(ProjectSummary, {
        client: client(),
        projectCode: "ATM",
        workItems,
        openTask: vi.fn(),
      }),
    ),
  );
}

function projectFeatureSource() {
  return [summaryPath, diagnosticsPath, reconcilePath]
    .map((path) => readFileSync(path, "utf8"))
    .join("\n");
}

function missingProjectContracts(source: string): string[] {
  const contracts = [
    'queryKey: ["brief", projectCode]',
    'queryKey: ["overview"]',
    'queryKey: ["agents", projectCode]',
    'queryKey: ["project-updates", projectCode]',
    'queryKey: ["reconciliation", projectCode]',
    "useState(true)",
    "<EngineeringMetricsPanel",
    "aria-label={s.managementAria}",
    "aria-label={r.aria}",
    "aria-label={r.toggle(collapsed)}",
  ];
  return contracts.filter((contract) => !source.includes(contract));
}

describe("Project summary feature", () => {
  it("搁置的任务不进当前进行、阻塞与等待、下一步", () => {
    expect(renderSummary()).not.toContain("先放一边");
  });

  it("保持项目指标与管理卡 DOM；排障面板不再平铺在项目摘要里", () => {
    const markup = renderSummary();

    for (const text of [
      "当前目标",
      "完成稳定版",
      "当前里程碑",
      "UI 模块化",
      "项目进度",
      "64%",
      "当前进行",
      "阻塞与等待",
      "Agent 与领取",
      "Codex UI",
      "最近项目更新",
      "UI 模块化按计划推进",
    ]) {
      expect(markup).toContain(text);
    }
    expect(markup).toContain('aria-label="项目管理摘要"');
    for (const moved of ["数据投影", 'aria-label="任务对账"', 'aria-label="工程统计"'])
      expect(markup).not.toContain(moved);
  });

  it("保持摘要/Reconcile 查询、Metrics 组合与模块边界；投影面板已随单库删除（00 §6）", () => {
    const source = projectFeatureSource();
    expect(missingProjectContracts(source)).toEqual([]);
    expect(source).not.toMatch(/projection/iu);
    expect(source).not.toMatch(/from\s+["']\.\.\/app\.js["']/u);
    expect(readFileSync(summaryPath, "utf8").split(/\r?\n/u).length).toBeLessThan(600);
    expect(readFileSync(reconcilePath, "utf8").split(/\r?\n/u).length).toBeLessThan(600);
  });

  it("关键项目摘要契约有阳性变异红灯", () => {
    const source = projectFeatureSource();
    for (const contract of [
      'queryKey: ["overview"]',
      'queryKey: ["reconciliation", projectCode]',
      "useState(true)",
      "<EngineeringMetricsPanel",
    ]) {
      expect(missingProjectContracts(source.replaceAll(contract, "MUTATED"))).toContain(contract);
    }
  });
});
