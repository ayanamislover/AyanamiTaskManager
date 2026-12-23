import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, RegisteredProject } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { DialogProvider } from "../src/components/atm-dialogs.js";
import { needsYouTasks } from "../src/features/overview-inbox.js";
import { TasksAcrossProjectsView } from "../src/features/overview.js";
import {
  EMPTY_PROJECT_TASK_FILTERS,
  SHELVED_FILTER,
  filterProjectTasks,
} from "../src/features/project-task-controls.js";
import {
  runShelfAction,
  shelfOrder,
  toggleLine,
  wholeLines,
  type ShelfTask,
} from "../src/features/shelf-actions.js";
import { TaskDrawer } from "../src/features/task-drawer.js";
import { taskFromRoute } from "../src/routes/use-app-route.js";

const AT = "2026-12-23T00:00:00.000Z";

function task(key: string, more: Partial<ShelfTask> & Record<string, unknown> = {}): ShelfTask {
  return {
    project: "ATM",
    id: key,
    key,
    title: `标题 ${key}`,
    status: "BLOCKED",
    version: 3,
    updatedAt: AT,
    ...more,
  };
}

function patching(
  respond: (project: string, item: Record<string, unknown>) => void = () => {},
  latest: Record<string, Record<string, unknown>> = {},
) {
  const calls: Array<{ project: string; item: Record<string, unknown> }> = [];
  const client = {
    tasks: {
      getForUi: vi.fn(async (_: string, key: string) => latest[key]),
      patchAsUser: vi.fn(
        async (project: string, input: { items: Array<Record<string, unknown>> }) => {
          calls.push({ project, item: input.items[0]! });
          respond(project, input.items[0]!);
          return {};
        },
      ),
    },
  } as unknown as AyanamiClient;
  return { client, calls };
}

describe("搁置的任务让出位置", () => {
  const rows = [task("ATM-T-1"), task("ATM-T-2", { shelvedAt: AT })];

  it("不进「等你处理」，也不进跨项目的阻塞与等待", () => {
    expect(needsYouTasks([{ key: "ATM", items: rows }]).map((row) => row.key)).toEqual(["ATM-T-1"]);
    const markup = renderToStaticMarkup(
      createElement(TasksAcrossProjectsView, {
        entries: [
          {
            key: "ATM",
            items: rows,
            loadedCount: 2,
            hasMore: false,
            isLoading: false,
            isFetchingNextPage: false,
            error: null,
          },
        ],
        projects: [{ code: "ATM", name: "任务管理" } as RegisteredProject],
        mode: "blocked",
        onTask: vi.fn(),
        onRetry: vi.fn(),
      }),
    );
    expect(markup).toContain("ATM-T-1");
    expect(markup).not.toContain("ATM-T-2");
  });

  it("项目任务里平时不列，筛「已搁置」只列它们", () => {
    const keys = (status: string) =>
      filterProjectTasks(rows, { ...EMPTY_PROJECT_TASK_FILTERS, status }).map((row) => row.key);
    expect(keys("")).toEqual(["ATM-T-1"]);
    expect(keys("BLOCKED")).toEqual(["ATM-T-1"]);
    expect(keys(SHELVED_FILTER)).toEqual(["ATM-T-2"]);
  });
});

describe("批量处置搁置的任务", () => {
  const line = [
    task("P", { version: 7 }),
    task("C", { parentId: "P" }),
    task("G", { parentId: "C" }),
  ];

  it("完成从最里层开始，取消从最外层开始；父子成环也停得下来", () => {
    expect(shelfOrder(line, "complete").map((row) => row.key)).toEqual(["G", "C", "P"]);
    expect(shelfOrder([...line].reverse(), "cancel").map((row) => row.key)).toEqual([
      "P",
      "C",
      "G",
    ]);
    const loop = [task("A", { parentId: "B" }), task("B", { parentId: "A" })];
    expect(shelfOrder(loop, "cancel")).toHaveLength(2);
  });

  it("逐条发，哪条没成只记哪条，别的照样做完", async () => {
    const refused = new Error("还有检查项没完成");
    const { client, calls } = patching(
      (_, item) => {
        if (item.taskKey === "C") throw refused;
      },
      { C: { status: "READY", version: 9 }, P: { status: "READY", version: 11 } },
    );
    const other = task("ZB-T-1", { project: "ZB" });
    const outcome = await runShelfAction(client, "complete", [...line, other]);
    expect(outcome.done).toBe(3);
    expect(outcome.failed).toEqual([{ task: line[1], error: refused }]);
    expect(calls.filter((call) => call.project === "ATM").map((call) => call.item.taskKey)).toEqual(
      ["G", "C", "P"],
    );
    // 下面在同一批里完成过的，用重读到的版本（隔着没做成的一层也一样）；其余用屏上看到的。
    expect(
      Object.fromEntries(calls.map(({ item }) => [item.taskKey, item.expectedVersion])),
    ).toEqual({ G: 3, C: 9, P: 11, "ZB-T-1": 3 });
  });

  it("中间隔着没选中的一层，先后与版本照样按真实的父子关系算", async () => {
    const { client, calls } = patching(undefined, { P: { status: "READY", version: 11 } });
    await runShelfAction(client, "complete", [line[0]!, line[2]!], undefined, line);
    expect(calls.map(({ item }) => [item.taskKey, item.expectedVersion])).toEqual([
      ["G", 3],
      ["P", 11],
    ]);
  });

  it("跟着子任务自动完成了的父任务算处理成，不再发一次", async () => {
    const { client, calls } = patching(undefined, { C: { status: "DONE" }, P: { status: "DONE" } });
    const outcome = await runShelfAction(client, "complete", line);
    expect(outcome).toEqual({ done: 3, failed: [] });
    expect(calls.map((call) => call.item.taskKey)).toEqual(["G"]);
  });

  it("勾父任务带上整条线；再点一次或去掉其中一条，上下一起去掉，别的不动", () => {
    const on = { shelvedAt: AT };
    const open = [
      task("P", on),
      // 有会话正领着的中间层没有搁置，下面的照样算这条线的。
      task("C", { parentId: "P" }),
      task("G", { parentId: "C", ...on }),
      task("X", on),
      // 项目的副本：内部编号相同。
      { ...task("copy-G", { parentId: "C", project: "ZB", ...on }), id: "G" },
    ];
    const pick = (before: Iterable<string>, key: string) =>
      [
        ...wholeLines(
          open,
          toggleLine(open, new Set(before), open.find((row) => row.key === key)!),
        ),
      ].sort();
    expect(pick(["X"], "P")).toEqual(["G", "P", "X"]);
    expect(pick(["G", "P", "X"], "P")).toEqual(["X"]);
    expect(pick(["G", "P", "X"], "G")).toEqual(["X"]);
    expect(pick([], "G")).toEqual(["G"]);
    const loop = [task("A", { parentId: "B", ...on }), task("B", { parentId: "A", ...on })];
    expect(wholeLines(loop, toggleLine(loop, new Set(), loop[0]!)).size).toBe(2);
    // 勾上之后才读到的下一页：下面的自动跟着勾上。
    expect([...wholeLines([open[0]!], new Set(["P"]))]).toEqual(["P"]);
    expect([...wholeLines(open, new Set(["P"]))].sort()).toEqual(["G", "P"]);
  });

  it("取消带版本与原因；恢复什么都不多带", async () => {
    const { client, calls } = patching();
    await runShelfAction(client, "cancel", [line[0]!], "不做了");
    await runShelfAction(client, "unshelve", [line[0]!]);
    expect(calls.map((call) => call.item)).toEqual([
      { taskKey: "P", operation: "cancel", expectedVersion: 7, cancelReason: "不做了" },
      { taskKey: "P", operation: "unshelve" },
    ]);
  });
});

describe("任务抽屉", () => {
  const drawer = (data: Record<string, unknown>) => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["task", "ATM", "ATM-T-1", "full"], {
      ...task("ATM-T-1"),
      progress: 0,
      reportedProgress: null,
      progressSource: "STATUS",
      acceptance: [],
      checklist: [],
      relations: [],
      ...data,
    });
    return renderToStaticMarkup(
      createElement(
        QueryClientProvider,
        { client: queryClient },
        createElement(
          DialogProvider,
          null,
          createElement(TaskDrawer, {
            client: {
              tasks: {},
              projects: {},
            } as unknown as AyanamiClient,
            project: "ATM",
            taskKey: "ATM-T-1",
            close: vi.fn(),
            notify: vi.fn(),
          }),
        ),
      ),
    );
  };

  it("在等你回复时才有回复框", () => {
    const asking = drawer({ status: "WAITING_USER", waitingFor: "方案一还是方案二？" });
    expect(asking).toContain("方案一还是方案二？");
    expect(asking).toContain('aria-label="回复 Agent"');
    expect(drawer({ status: "IN_PROGRESS" })).not.toContain("回复 Agent");
  });

  it("没结束的能搁置，搁置着的能恢复，结束了的都没有", () => {
    expect(drawer({ status: "READY" })).toContain(">搁置</button>");
    const shelved = drawer({ status: "READY", shelvedAt: AT });
    expect(shelved).toContain("已搁置");
    expect(shelved).toContain(">恢复</button>");
    const done = drawer({ status: "DONE" });
    expect(done).not.toContain(">搁置</button>");
    expect(done).not.toContain(">恢复</button>");
  });
});

describe("点系统通知打开任务", () => {
  it("认得宿主发来的任务地址，别的地址照旧当页面", () => {
    expect(taskFromRoute("task:ATM:ATM-T-1330")).toEqual({ project: "ATM", key: "ATM-T-1330" });
    for (const route of ["quick", "settings", "project:ATM", "task:ATM", "task::x"])
      expect(taskFromRoute(route)).toBeNull();
  });
});
