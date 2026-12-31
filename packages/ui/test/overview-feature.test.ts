import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement, type ComponentType } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, RegisteredProject } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import {
  OverviewPage,
  TasksAcrossProjects,
  TasksAcrossProjectsView,
} from "../src/features/overview.js";
import {
  NeedsYouList,
  NeedsYouPanel,
  needsYouHeadline,
  needsYouState,
  needsYouTasks,
} from "../src/features/overview-inbox.js";
import { catalogs } from "../src/i18n/index.js";
import { PROJECT_ORDER_SETTING } from "../src/project-order.js";
import { uiCssText } from "./css-source-graph.js";

const zh = catalogs["zh-CN"];

const sourcePath = join(process.cwd(), "packages", "ui", "src", "features", "overview.tsx");

function client(): AyanamiClient {
  return {
    overview: vi.fn(),
    settings: {
      list: vi.fn(async () => []),
    },
    quick: {
      list: vi.fn(),
      patch: vi.fn(),
    },
    tasks: {
      pageForUi: vi.fn(),
    },
  } as unknown as AyanamiClient;
}

function project(): RegisteredProject {
  return {
    id: "project-id",
    code: "ATM",
    name: "AyanamiTaskManager",
    lifecycle: "ACTIVE",
  } as RegisteredProject;
}

function renderWithClient(
  queryClient: QueryClient,
  child: ReturnType<typeof createElement>,
): string {
  return renderToStaticMarkup(createElement(QueryClientProvider, { client: queryClient }, child));
}

/**
 * 总览首屏要等「等你处理」各项目的任务和垃圾箱都有结果才换上。静态渲染不跑 queryFn，
 * 这里把它们按读完的样子放进缓存；没放的（垃圾箱已由用例自己放）保持原样。
 */
function seedFirstScreen(queryClient: QueryClient, tasks: Record<string, unknown[]> = {}) {
  const overview = queryClient.getQueryData<{ projects: RegisteredProject[] }>(["overview"]);
  const codes = (overview?.projects ?? [])
    .filter((item) => item.lifecycle === "ACTIVE")
    .map((item) => item.code);
  queryClient.setQueryData(
    ["tasks", "all", "ui", "open", ...codes, codes.join("\u0000")],
    Object.fromEntries(
      codes.map((code) => [
        code,
        {
          owner: code,
          items: tasks[code] ?? [],
          hasMore: false,
          loading: false,
          error: null,
          cursor: undefined,
          seenCursors: [],
        },
      ]),
    ),
  );
  if (queryClient.getQueryData(["projects", "trash"]) === undefined)
    queryClient.setQueryData(["projects", "trash"], []);
}

function missingOverviewContracts(source: string): string[] {
  const contracts = [
    'queryKey: ["overview"]',
    'queryKey: ["quick"]',
    'queryClient.invalidateQueries({ queryKey: ["quick"] })',
    'queryClient.invalidateQueries({ queryKey: ["overview"] })',
    '.filter((project) => project.lifecycle === "ACTIVE")',
    "client.tasks.pageForUi(project.code, {",
    "limit: 100",
    '["tasks", "all", "ui", "open", ...sources.map((source) => source.key)]',
    '["CLAIMED", "IN_PROGRESS", "VERIFYING"]',
    '["BLOCKED", "WAITING_USER", "WAITING_AGENT"]',
    "onTask(task.project, task.key)",
  ];
  return contracts.filter((contract) => !source.includes(contract));
}

describe("Overview feature", () => {
  it("保持 overview 聚合、attention、项目、时间线与临时任务 DOM", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["overview"], {
      sequence: 42,
      projects: [
        {
          ...project(),
          active_count: 2,
          blocked_count: 1,
          waiting_user_count: 1,
          waiting_agent_count: 0,
          overdue_count: 0,
          stale_claim_count: 0,
          active_agent_count: 1,
          last_project_update_at: "2026-08-28T00:00:00.000Z",
          current_milestone: "桌面 UI",
          next_target_date: "2026-09-01",
          health: "ON_TRACK",
          progress: 75,
          progress_source: "STATUS_WEIGHTED",
          last_activity_at: "2026-08-28T00:00:00.000Z",
        },
      ],
      quick: { blocked: 1 },
      recentEvents: [{ id: "event-1", type: "work.started", title: "开始实现" }],
    });
    queryClient.setQueryData(
      ["quick"],
      [{ id: "quick-1", key: "Q-1", title: "临时检查", status: "READY", version: 1 }],
    );
    const TimelineRow: ComponentType<{ event: Record<string, unknown> }> = ({ event }) =>
      createElement("div", { "data-testid": "timeline-row" }, String(event.title));

    const render = () =>
      renderWithClient(
        queryClient,
        createElement(OverviewPage, {
          client: client(),
          onProject: vi.fn(),
          onQuick: vi.fn(),
          notify: vi.fn(),
          TimelineEventRow: TimelineRow,
        }),
      );

    // 总览已经回来、各项目任务还没读完：整页仍是骨架，不先渲染一版「正在汇总…」再换。
    const pending = render();
    expect(pending).toContain("atm-skeleton");
    expect(pending).not.toContain("正在汇总等你处理的事");
    expect(pending).not.toContain("进行中项目");

    seedFirstScreen(queryClient, {
      ATM: [{ key: "ATM-T-0001", title: "等你拍板", status: "WAITING_USER" }],
    });
    const markup = render();
    expect(markup).toContain("<h1>总览</h1><p>1 件事等你处理，2 个任务正在推进。</p>");
    expect(markup).toContain("进行中项目");
    // 等你回复、受阻已逐条列在「等你处理」里，「项目提醒」不再按项目重复计数。
    expect(markup).not.toContain("项等待用户");
    expect(markup).not.toContain("项阻塞");
    expect(markup).toContain("AyanamiTaskManager");
    expect(markup).toContain("seq 42");
    expect(markup).toContain('data-testid="timeline-row"');
    expect(markup).toContain("临时检查");
  });

  // ATM-T-0494：Agent 等着授权的恢复请求要在首屏被看见，不然请求挂着没人知道。
  it("垃圾箱里有 Agent 恢复请求时进入「项目提醒」", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["overview"], {
      sequence: 45,
      projects: [{ ...project(), last_project_update_at: "2026-08-28T00:00:00.000Z" }],
      quick: { blocked: 0 },
      recentEvents: [],
    });
    queryClient.setQueryData(["quick"], []);
    queryClient.setQueryData(
      ["projects", "trash"],
      [
        {
          ...project(),
          code: "OLD",
          lifecycle: "TRASHED",
          restoreRequest: { requestedBy: "codex" },
        },
        { ...project(), code: "QUIET", name: "QUIET", lifecycle: "TRASHED", restoreRequest: null },
      ],
    );
    seedFirstScreen(queryClient);
    const markup = renderWithClient(
      queryClient,
      createElement(OverviewPage, {
        client: client(),
        onProject: vi.fn(),
        onQuick: vi.fn(),
        notify: vi.fn(),
        TimelineEventRow: () => createElement("div"),
      }),
    );
    expect(markup).toContain("项目提醒");
    expect(markup).toContain(
      "codex 请求恢复垃圾箱里的 AyanamiTaskManager，请在项目 → 垃圾箱授权或拒绝",
    );
    expect(markup).not.toContain("QUIET");
  });

  // ATM-T-1192：停在进行中却没人领的任务以前谁也看不见，首屏要点名。
  it("有没人在做的进行中任务时进入「项目提醒」", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["overview"], {
      sequence: 47,
      projects: [
        { ...project(), last_project_update_at: "2026-08-28T00:00:00.000Z", unowned_count: 3 },
        {
          ...project(),
          code: "CALM",
          name: "CALM",
          last_project_update_at: "2026-08-28T00:00:00.000Z",
        },
        // 归档的不催，也不算进首屏的数。
        {
          ...project(),
          code: "PAST",
          name: "PAST",
          lifecycle: "ARCHIVED",
          unowned_count: 7,
          active_count: 90,
        },
      ],
      quick: { blocked: 0 },
      recentEvents: [],
    });
    queryClient.setQueryData(["quick"], []);
    queryClient.setQueryData(["projects", "trash"], []);
    seedFirstScreen(queryClient);
    const markup = renderWithClient(
      queryClient,
      createElement(OverviewPage, {
        client: client(),
        onProject: vi.fn(),
        onQuick: vi.fn(),
        notify: vi.fn(),
        TimelineEventRow: () => createElement("div"),
      }),
    );
    expect(markup).toContain("AyanamiTaskManager 有 3 个进行中的任务没人在做");
    expect(markup).not.toContain("CALM 有");
    expect(markup).not.toContain("PAST");
    expect(markup).not.toMatch(/<b>9\d<\/b>/u);
  });

  it("备份提醒看服务端给出的最近一次备份结果：失败后又成功过就不再提醒", () => {
    const render = (lastBackup: Record<string, unknown> | null) => {
      const queryClient = new QueryClient();
      queryClient.setQueryData(["overview"], {
        sequence: 46,
        projects: [{ ...project(), last_project_update_at: "2026-08-28T00:00:00.000Z" }],
        quick: { blocked: 0 },
        // 展示窗口里的备份事件与结论无关：提醒只看服务端给出的最近一次备份结果。
        recentEvents: [{ sequence: 30, type: "backup.failed", actor: "SYSTEM" }],
        lastBackup,
      });
      queryClient.setQueryData(["quick"], []);
      seedFirstScreen(queryClient);
      return renderWithClient(
        queryClient,
        createElement(OverviewPage, {
          client: client(),
          onProject: vi.fn(),
          onQuick: vi.fn(),
          notify: vi.fn(),
          TimelineEventRow: () => createElement("div"),
        }),
      );
    };
    const warning = "最近一次自动备份失败";
    const failed = { sequence: 40, type: "backup.failed", actor: "SYSTEM" };
    const created = { sequence: 44, type: "backup.created", actor: "SYSTEM" };
    expect(render(failed)).toContain(warning);
    expect(render(created)).not.toContain(warning);
    expect(render(null)).not.toContain(warning);
  });

  it("总览项目卡长名称最多两行并保留全称提示", () => {
    const longName = "Codex Agent Permission Preflight And Deployment Readiness Verification";
    const queryClient = new QueryClient();
    queryClient.setQueryData(["overview"], {
      sequence: 43,
      projects: [{ ...project(), name: longName }],
      quick: { blocked: 0 },
      recentEvents: [],
    });
    queryClient.setQueryData(["quick"], []);

    seedFirstScreen(queryClient);
    const markup = renderWithClient(
      queryClient,
      createElement(OverviewPage, {
        client: client(),
        onProject: vi.fn(),
        onQuick: vi.fn(),
        notify: vi.fn(),
        TimelineEventRow: () => createElement("div"),
      }),
    );
    const styles = uiCssText();

    expect(markup).toContain('class="atm-overview-project-name"');
    expect(markup).toContain(`title="${longName}\n名称较长，建议改用简洁中文名称。"`);
    expect(styles).toMatch(
      /\.atm-overview-project-name\s*\{[\s\S]*-webkit-box-orient:\s*vertical;[\s\S]*-webkit-line-clamp:\s*2;[\s\S]*overflow:\s*hidden;/u,
    );
  });

  // ATM-T-0421：client.overview 按 updated_at 排，总览卡片原先没过手动顺序，
  // 侧栏排好的顺序到了首屏就被最近一次改动打乱。
  it("总览项目卡片跟随侧栏与项目页的手动顺序，没排过的留在后面", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["overview"], {
      sequence: 44,
      projects: ["alpha", "beta", "gamma", "delta"].map((name) => ({
        ...project(),
        id: `id-${name}`,
        code: name.toUpperCase(),
        name: `项目${name}`,
      })),
      quick: { blocked: 0 },
      recentEvents: [],
    });
    queryClient.setQueryData(["quick"], []);
    queryClient.setQueryData(["settings", PROJECT_ORDER_SETTING], ["id-gamma", "id-alpha"]);

    seedFirstScreen(queryClient);
    const markup = renderWithClient(
      queryClient,
      createElement(OverviewPage, {
        client: client(),
        onProject: vi.fn(),
        onQuick: vi.fn(),
        notify: vi.fn(),
        TimelineEventRow: () => createElement("div"),
      }),
    );
    const names = [...markup.matchAll(/class="atm-overview-project-name">([^<]+)</gu)].map(
      (match) => match[1],
    );

    expect(names).toEqual(["项目gamma", "项目alpha", "项目beta", "项目delta"]);
  });

  it("保持跨项目 active/blocked 空态与局部分页入口", () => {
    const active = renderWithClient(
      new QueryClient(),
      createElement(TasksAcrossProjects, {
        client: client(),
        projects: [],
        mode: "active",
        onTask: vi.fn(),
      }),
    );
    const blocked = renderWithClient(
      new QueryClient(),
      createElement(TasksAcrossProjects, {
        client: client(),
        projects: [],
        mode: "blocked",
        onTask: vi.fn(),
      }),
    );

    expect(active).toContain("没有活动任务");
    expect(active).toContain("任务被领取或开始后会出现在这里。");
    expect(blocked).toContain("没有阻塞或等待");
    expect(blocked).toContain("当前没有需要外部处理的任务。");
  });

  it("跨项目任务的计数数的是表里显示的行，不是扫过的任务", () => {
    const entry = (overrides: Record<string, unknown> = {}) => ({
      key: "ATM",
      items: [
        { key: "ATM-T-1", title: "正在做", status: "IN_PROGRESS" },
        { key: "ATM-T-2", title: "还没开始", status: "READY" },
        { key: "ATM-T-3", title: "等用户", status: "WAITING_USER" },
      ],
      loadedCount: 3,
      hasMore: false,
      isLoading: false,
      isFetchingNextPage: false,
      error: null,
      ...overrides,
    });
    const render = (mode: "active" | "blocked", overrides?: Record<string, unknown>) =>
      renderToStaticMarkup(
        createElement(TasksAcrossProjectsView, {
          entries: [entry(overrides)],
          projects: [project()],
          mode,
          onTask: vi.fn(),
          onRetry: vi.fn(),
        }),
      );

    const active = render("active");
    expect(active).toContain("共 1 项");
    expect(active).not.toContain("已加载 3 项");
    expect(active.match(/<tr tabindex/g)).toHaveLength(1);
    expect(render("blocked")).toContain("共 1 项");
    expect(render("active", { hasMore: true })).toContain("已找到 1 项，还有任务未加载");
    expect(render("active", { error: new Error("断了"), hasMore: true })).toContain(
      "已找到 1 项，部分任务读取失败",
    );
  });

  it("过滤后为空但还没完整读完（读失败、有剩页）时不下「没有」的结论", () => {
    const ready = {
      key: "ATM",
      items: [{ key: "ATM-T-2", title: "还没开始", status: "READY" }],
      loadedCount: 1,
      hasMore: false,
      isLoading: false,
      isFetchingNextPage: false,
      error: null as unknown,
    };
    const render = (other: Record<string, unknown>) =>
      renderToStaticMarkup(
        createElement(TasksAcrossProjectsView, {
          entries: [ready, { ...ready, key: "SEARCH", items: [], loadedCount: 0, ...other }],
          projects: [project()],
          mode: "active",
          onTask: vi.fn(),
          onRetry: vi.fn(),
        }),
      );
    for (const other of [{ error: new Error("断了"), hasMore: true }, { hasMore: true }]) {
      const markup = render(other);
      expect(markup).not.toContain("<strong>没有活动任务</strong>");
      expect(markup).toContain("<strong>结果还不完整</strong>");
      expect(markup).toContain("已读到的部分里没有活动任务");
    }
    // 全部完整读完、确实没有匹配项，才是确定性的空态。
    const complete = render({});
    expect(complete).toContain("<strong>没有活动任务</strong>");
    expect(complete).not.toContain("结果还不完整");
  });

  describe("页头与「等你处理」同源", () => {
    const entry = (overrides: Record<string, unknown> = {}) => ({
      key: "ATM",
      items: [] as any[],
      isLoading: false,
      isFetchingNextPage: false,
      hasMore: false,
      error: null as unknown,
      ...overrides,
    });
    const panel = (state: ReturnType<typeof needsYouState>) =>
      renderToStaticMarkup(createElement(NeedsYouPanel, { state, onTask: vi.fn() }));

    it("只有待验收时页头、徽章、列表都是 1 件", () => {
      const state = needsYouState(
        ["ATM"],
        [entry({ items: [{ key: "ATM-T-1", title: "验收", status: "VERIFYING" }] })],
        vi.fn(),
      );
      expect(needsYouHeadline(state, 2, zh)).toBe("1 件事等你处理，2 个任务正在推进。");
      const markup = panel(state);
      expect(markup).toContain('<span class="atm-badge warning">1</span>');
      expect(markup.match(/data-kind=/g)).toHaveLength(1);
    });

    it("全部读完且为 0 才说没有", () => {
      const state = needsYouState(["ATM"], [entry()], vi.fn());
      expect(needsYouHeadline(state, 0, zh)).toBe("没有要你处理的事，眼下没有进行中的任务。");
      expect(panel(state)).toContain("没有等你处理的事");
    });

    it("还在读时不下结论，也不显示空态", () => {
      const state = needsYouState(["ATM", "MAPX"], [entry()], vi.fn());
      expect(needsYouHeadline(state, 1, zh)).toBe("正在汇总等你处理的事…");
      expect(panel(state)).not.toContain("没有等你处理的事");
    });

    it("首屏读失败：页头说明、面板报错并可重试，不显示空态", () => {
      const retry = vi.fn();
      const state = needsYouState(["ATM"], [entry({ error: new Error("503") })], retry);
      expect(needsYouHeadline(state, 1, zh)).toBe("等你处理的事没能全部读出来，可在下方重试。");
      const markup = panel(state);
      expect(markup).toContain('role="alert"');
      expect(markup).toContain("已找到 0 项，部分任务读取失败");
      expect(markup).toContain(">重试</button>");
      expect(markup).not.toContain("没有等你处理的事");
    });

    it("续页失败：保留已找到的行，同时提示不完整", () => {
      const state = needsYouState(
        ["ATM"],
        [
          entry({
            items: [{ key: "ATM-T-4", title: "受阻", status: "BLOCKED" }],
            hasMore: true,
            error: new Error("503"),
          }),
        ],
        vi.fn(),
      );
      const markup = panel(state);
      expect(markup).toContain("已找到 1 项，部分任务读取失败");
      expect(markup.match(/data-kind=/g)).toHaveLength(1);
      expect(needsYouHeadline(state, 0, zh)).toContain("没能全部读出来");
    });
  });

  it("等你处理按等你回复、受阻、待验收排序，只收这三类", () => {
    const tasks = needsYouTasks([
      {
        key: "ATM",
        items: [
          { key: "ATM-T-1", title: "验收", status: "VERIFYING", updatedAt: "2026-09-29T03:00:00Z" },
          { key: "ATM-T-2", title: "进行", status: "IN_PROGRESS" },
          {
            key: "ATM-T-3",
            title: "回复",
            status: "WAITING_USER",
            waitingFor: "包名",
            updatedAt: "2026-09-29T01:00:00Z",
          },
          { key: "ATM-T-4", title: "受阻", status: "BLOCKED", blockedReason: "缺真机" },
        ],
      },
    ]);
    expect(tasks.map((task) => task.key)).toEqual(["ATM-T-3", "ATM-T-4", "ATM-T-1"]);
    expect(tasks.map((task) => task.reason)).toEqual(["包名", "缺真机", ""]);
    const markup = renderToStaticMarkup(createElement(NeedsYouList, { tasks, onTask: vi.fn() }));
    expect(markup).toContain('data-kind="BLOCKED"');
    expect(markup).toContain("<b>等你回复</b>");
    expect(
      renderToStaticMarkup(createElement(NeedsYouList, { tasks: [], onTask: vi.fn() })),
    ).toContain("没有等你处理的事");
  });

  it("跨项目任务只拉未结束的任务", () => {
    const source = readFileSync(sourcePath, "utf8");
    expect(source).toMatch(/client\.tasks\.pageForUi\(project\.code, \{\s*closed: "0",/u);
  });

  it("query key、分页和状态集合守卫有阳性变异红灯", () => {
    const source = readFileSync(sourcePath, "utf8");
    expect(missingOverviewContracts(source)).toEqual([]);

    for (const contract of [
      'queryKey: ["overview"]',
      "limit: 100",
      '["BLOCKED", "WAITING_USER", "WAITING_AGENT"]',
    ]) {
      expect(missingOverviewContracts(source.replaceAll(contract, "MUTATED"))).toContain(contract);
    }
  });
});
