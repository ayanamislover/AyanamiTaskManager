import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { TaskDrawer } from "../src/features/task-drawer.js";

const features = join(process.cwd(), "packages", "ui", "src", "features");
const drawerPath = join(features, "task-drawer.tsx");
/** 抽屉与它的分块（检查项、关系、执行记录）合起来看。 */
const drawerSource = () =>
  ["task-drawer.tsx", "task-drawer-parts.tsx"]
    .map((file) => readFileSync(join(features, file), "utf8"))
    .join("\n");

function client(): AyanamiClient {
  return {
    tasks: {
      get: vi.fn(),
      getForUi: vi.fn(),
      patchAsUser: vi.fn(),
      checklistAsUser: vi.fn(),
    },
    projects: { engineeringMetrics: vi.fn(), agentPage: vi.fn() },
  } as unknown as AyanamiClient;
}

const METRICS = {
  filesChanged: 2,
  filesCreated: 1,
  filesDeleted: 0,
  linesAdded: 120,
  linesDeleted: 20,
  netLines: 100,
  sourceLinesAdded: 80,
  testLinesAdded: 40,
  dependenciesAdded: [],
};

function renderDrawer(overrides: Record<string, unknown> = {}, metrics: unknown = METRICS) {
  const queryClient = new QueryClient();
  queryClient.setQueryData(["task", "ATM", "ATM-T-0263", "full"], {
    id: "task-263",
    key: "ATM-T-0263",
    title: "提取 TaskDrawer",
    description: "保持任务详情与操作行为等价",
    status: "READY",
    phase: "READY",
    version: 3,
    progress: 40,
    reportedProgress: 50,
    progressSource: "REPORTED",
    blockedReason: null,
    waitingFor: null,
    assigneeAgentId: null,
    claimLeaseUntil: null,
    acceptance: ["详情与检查项行为等价"],
    checklist: [
      {
        id: "check-1",
        version: 1,
        title: "附带证据",
        status: "TODO",
        evidenceRequired: true,
        evidence: ["focused 通过"],
        weight: 1,
      },
    ],
    relations: [
      { type: "PARENT", direction: "OUTGOING", taskKey: "ATM-T-0250" },
      { type: "DISCOVERED_FROM", direction: "OUTGOING", taskKey: "ATM-T-0248" },
    ],
    ...overrides,
  });
  queryClient.setQueryData(["engineering-metrics", "ATM", "ATM-T-0263"], {
    available: Boolean(metrics),
    workItem: { metrics },
  });
  return renderToStaticMarkup(
    createElement(
      QueryClientProvider,
      { client: queryClient },
      createElement(TaskDrawer, {
        client: client(),
        project: "ATM",
        taskKey: "ATM-T-0263",
        close: vi.fn(),
        notify: vi.fn(),
      }),
    ),
  );
}

function missingDrawerContracts(source: string): string[] {
  const contracts = [
    'queryKey: ["task", project, taskKey, "full"]',
    'client.tasks.get(project, taskKey, "full")',
    "client.tasks.getForUi(project, taskKey)",
    'queryKey: ["engineering-metrics", project, taskKey]',
    'queryKey: ["tasks", project]',
    'queryKey: ["reconciliation", project]',
    'queryKey: ["brief", project]',
    'queryKey: ["overview"]',
    "client.tasks.patchAsUser",
    "client.tasks.checklistAsUser",
    "workItemUiActions",
    "checklistToggleIntent",
    "evidenceText",
    "useDialogAccessibility(",
    // 收起按钮的读屏名字来自目录；渲染出的「收起任务详情」由上面的 DOM 用例断言。
    "aria-label={d.collapse}",
    'className="atm-drawer"',
  ];
  return contracts.filter((contract) => !source.includes(contract));
}

describe("TaskDrawer feature", () => {
  it("保持详情、操作、checklist/evidence、关系与工程变更 DOM", () => {
    const markup = renderDrawer();
    for (const text of [
      "提取 TaskDrawer",
      "保持任务详情与操作行为等价",
      "开始",
      "取消",
      "派生 40%",
      "Agent 报告：50%",
      "执行记录",
      "详情与检查项行为等价",
      "附带证据",
      "focused 通过",
      "添加证据",
      "跳过",
      "<dt>父任务</dt>",
      "ATM-T-0250",
      "<dt>发现于</dt>",
      "ATM-T-0248",
      "工程变更",
      "+120",
    ]) {
      expect(markup).toContain(text);
    }
    expect(markup).toContain('role="dialog"');
    expect(markup).toContain('aria-label="任务详情"');
    expect(markup).toContain('aria-label="收起任务详情"');
    expect(markup).not.toContain('aria-label="关闭"');
  });

  it("空着的详情不占地方，已完成的不再画进度条", () => {
    const empty = {
      description: "",
      acceptance: [],
      checklist: [],
      relations: [],
      progress: 0,
      reportedProgress: null,
    };
    const markup = renderDrawer(empty, null);
    for (const gone of ["<h3>", "atm-progress", "atm-drawer-more", "尚未填写"])
      expect(markup).not.toContain(gone);
    expect(renderDrawer({ status: "DONE" })).not.toContain("atm-progress");
  });

  it("卡在哪、要你答什么是唯一的色卡；状态已经说了在等你，不再重复", () => {
    const asking = renderDrawer({ status: "WAITING_USER", waitingFor: "先上哪个地区？" });
    expect(asking).toMatch(
      /data-kind="USER"[^>]*>\s*<h3>等你回复<\/h3><p>先上哪个地区？<\/p><form/u,
    );
    expect(asking).not.toContain("进行中 · 等待用户");
    const stuck = renderDrawer({ status: "BLOCKED", blockedReason: "对方接口还没上线" });
    expect(stuck).toContain('data-kind="BLOCKED"');
    expect(stuck).not.toContain("<form");
    expect(renderDrawer()).not.toContain("atm-drawer-ask");
  });

  it("往前推的操作在最前，取消在最后", () => {
    const markup = renderDrawer({ status: "IN_PROGRESS", phase: "IN_PROGRESS" });
    const at = (label: string) => markup.indexOf(`>${label}</button>`);
    expect(at("提交验收")).toBeGreaterThan(0);
    expect(at("提交验收")).toBeLessThan(at("搁置"));
    expect(at("搁置")).toBeLessThan(at("取消"));
  });

  it("保持 query/mutation/invalidation 与对话框可访问性契约", () => {
    const source = drawerSource();
    expect(missingDrawerContracts(source)).toEqual([]);
    expect(source).not.toMatch(/from\s+["']\.\.\/app\.js["']/u);
    expect(readFileSync(drawerPath, "utf8").split(/\r?\n/u).length).toBeLessThan(600);
  });

  it("关键 Drawer 契约逐项变异时守卫验红", () => {
    const source = drawerSource();
    for (const contract of [
      'queryKey: ["task", project, taskKey, "full"]',
      "client.tasks.patchAsUser",
      "client.tasks.checklistAsUser",
      "useDialogAccessibility(",
      "aria-label={d.collapse}",
    ]) {
      expect(missingDrawerContracts(source.replaceAll(contract, "MUTATED"))).toContain(contract);
    }
  });
});
