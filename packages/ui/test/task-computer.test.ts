import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, DeskStatus } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import {
  handoverDelivery,
  HandoverCode,
  HandoverWarning,
  TaskComputerBadge,
  TaskHandover,
  TaskHolder,
  type TaskComputer,
} from "../src/features/task-computer.js";
import { TaskDrawer } from "../src/features/task-drawer.js";
import { i18nFor, LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { AGENT_STEP } from "../src/i18n/zh-CN/tasks.js";
import { CJK } from "./i18n-guard.js";

// 第一台电脑的机器号是 0：处处都不能把它当成「没有」。
const MAC: TaskComputer = { site: 0, name: "Mac mini", here: false };
const PC: TaskComputer = { site: 1, name: "Study-PC", here: true };

function render(
  element: ReactElement,
  lang: "zh-CN" | "en" = "zh-CN",
  queryClient = new QueryClient(),
): string {
  const language: LanguageState = { preference: lang, resolved: lang, source: "preference" };
  return renderToStaticMarkup(
    createElement(
      LanguageProvider,
      { bridge: { language } },
      createElement(QueryClientProvider, { client: queryClient }, element),
    ),
  );
}

const handover = (computers: TaskComputer[], assignedTo: TaskComputer | null = null, lang?: "en") =>
  render(
    createElement(TaskHandover, {
      client: {} as AyanamiClient,
      project: "ATM",
      taskKey: "ATM-T-1",
      computers,
      assignedTo,
      onChanged: vi.fn(),
      notify: vi.fn(),
    }),
    lang,
  );
const labels = (markup: string) =>
  [...markup.matchAll(/<button[^>]*>([^<]*)<\/button>/gu)].map((match) => match[1]);

describe("任务归哪台电脑", () => {
  it("标牌只在归别的电脑时出现", () => {
    const badge = render(createElement(TaskComputerBadge, { assignedTo: MAC }));
    expect(badge).toContain('title="由 Mac mini 来做"');
    expect(badge).toContain("<span>Mac mini</span>");
    for (const assignedTo of [PC, null, undefined]) {
      expect(render(createElement(TaskComputerBadge, { assignedTo }))).toBe("");
    }
  });

  it("负责人一格：归别的电脑时带上是哪台，没人领就只写电脑名，不写「未分配」", () => {
    const holder = (task: Record<string, unknown>) =>
      render(createElement(TaskHolder, { task, unassigned: "未分配" }));
    expect(holder({ assigneeAgentId: null, assignedTo: null })).toBe("未分配");
    expect(holder({ assigneeAgentId: "codex", assignedTo: PC })).toBe("codex");
    expect(holder({ assigneeAgentId: "USER" })).toBe("桌面用户");
    const both = holder({ assigneeAgentId: "codex", assignedTo: MAC });
    expect(both).toContain("<span>codex</span>");
    expect(both).toContain("Mac mini");
    const unclaimed = holder({ assigneeAgentId: null, assignedTo: MAC });
    expect(unclaimed).toContain("Mac mini");
    expect(unclaimed).not.toContain("未分配");
  });

  it("有别的电脑才给按钮；归它时换成「拿回本机」；三台时各一个", () => {
    expect(handover([])).toBe("");
    expect(handover([PC])).toBe("");
    expect(labels(handover([MAC, PC]))).toEqual(["交给 Mac mini"]);
    expect(labels(handover([MAC, PC], PC))).toEqual(["交给 Mac mini"]);
    expect(labels(handover([MAC, PC], MAC))).toEqual(["拿回本机"]);
    const laptop = { site: 2, name: "Laptop", here: false };
    expect(labels(handover([MAC, PC, laptop]))).toEqual(["交给 Mac mini", "交给 Laptop"]);
  });

  it("抽屉里：归别的电脑的任务不给「交给 Claude」，服务端一定会拒绝", () => {
    const drawer = (assignedTo: TaskComputer | null) => {
      const queryClient = new QueryClient();
      queryClient.setQueryData(["dispatch-status"], { enabled: true, runs: [] });
      queryClient.setQueryData(["task", "ATM", "ATM-T-1", "full"], {
        title: "任务",
        status: "READY",
        phase: "READY",
        checklist: [],
        relations: [],
        acceptance: [],
        computers: [MAC, PC],
        assignedTo,
      });
      return labels(
        render(
          createElement(TaskDrawer, {
            client: { tasks: {}, projects: {} } as unknown as AyanamiClient,
            project: "ATM",
            taskKey: "ATM-T-1",
            close: vi.fn(),
            notify: vi.fn(),
          }),
          "zh-CN",
          queryClient,
        ),
      );
    };
    expect(drawer(null)).toEqual(expect.arrayContaining(["交给 Claude", "交给 Mac mini"]));
    const away = drawer(MAC);
    expect(away).toContain("拿回本机");
    expect(away).not.toContain("交给 Claude");
  });

  it("英文里没有中文", () => {
    const markup =
      handover([MAC, PC], null, "en") +
      handover([MAC, PC], MAC, "en") +
      render(createElement(TaskComputerBadge, { assignedTo: MAC }), "en");
    expect(markup).toContain("Hand to Mac mini");
    expect(markup).toContain("Take back");
    expect(markup.match(new RegExp(CJK.source, "gu")) ?? []).toEqual([]);
  });
});

describe("有代码没带过去", () => {
  const warning = (text: string, lang: "zh-CN" | "en" = "zh-CN") =>
    render(createElement(HandoverWarning, { warning: text }), lang);

  it("下一步写成界面上能做的，不把说给 Agent 的 assign 给用户看", () => {
    const facts = "1 处改动没提交、有提交没推送，另一台拿不到";
    expect(warning(facts + AGENT_STEP)).toBe(
      `<p>${facts}</p><p>提交并推送后，拿回本机再交一次。</p>`,
    );
    const english = warning(facts + AGENT_STEP, "en");
    expect(english).toContain(`<code data-diagnostic="">${facts}</code>`);
    expect(english).toContain("Commit and push, then take the task back and hand it over again.");
    expect(english).not.toContain("assign");
  });

  it("服务端没叫 Agent 再交一次时，原话照旧", () => {
    const left = "没带过去：.env（像密钥）。那台要用就另外带过去";
    expect(warning(left)).toBe(`<p>${left}</p>`);
    expect(warning(left, "en")).not.toContain("Commit and push");
  });

  it("换掉的正是服务端现在写的那句", () => {
    const root = join(process.cwd(), "apps", "desktop", "native", "service", "src");
    const written = readdirSync(root, { recursive: true, encoding: "utf8" })
      .filter((file) => file.endsWith(".rs"))
      .map((file) => readFileSync(join(root, file), "utf8"))
      .filter((source) => source.includes("再发一次这个 assign"));
    expect(written.length).toBeGreaterThan(0);
    for (const source of written) expect(source).toContain(AGENT_STEP.slice(1));
  });
});

describe("代码带上了没有", () => {
  const said = (assigned: { code?: string; clean_dir?: string }, lang: "zh-CN" | "en" = "zh-CN") =>
    render(createElement(HandoverCode, { assigned }), lang);

  it("带上了只说一句；没有要带的写明看的是哪个目录；没看过代码就不提", () => {
    expect(said({ code: "3 处改动没提交随任务带过去" })).toBe(
      "<p>没推送的代码会随任务一起带过去。</p>",
    );
    const clean = { code: "没有要带的：R:/app 里都已提交并推送", clean_dir: "R:/app" };
    expect(said(clean)).toBe("<p>没有要带的代码：R:/app 里都已提交并推送。</p>");
    expect(said(clean, "en")).toBe(
      "<p>No code to take along: everything in R:/app is committed and pushed.</p>",
    );
    expect(said({})).toBe("");
  });
});

describe("交出去之后到了没有", () => {
  const status = (overrides: Partial<DeskStatus>) =>
    ({
      enabled: true,
      link: "lan",
      hosting: false,
      paused: false,
      problem: null,
      pendingUpload: 0,
      vault: null,
      last: { ok: true, uploaded: 1, received: 0, applied: 0, staged: 0, failed: 0, paused: false },
      peers: [{ site: 0, name: "Mac mini", lastSeen: new Date().toISOString() }],
      ...overrides,
    }) as DeskStatus;

  it("连着主机：传完才说到了；连不上、还有没传完的都是等它", () => {
    const offline = { ok: false, code: "DESK_HOST_OFFLINE", error: "" } as const;
    expect(handoverDelivery(status({}))).toBe("reached");
    expect(handoverDelivery(status({ pendingUpload: 1 }))).toBe("waiting");
    expect(handoverDelivery(status({ last: offline, pendingUpload: 1 }))).toBe("waiting");
  });

  it("这台是主机、或经自建中继：不知道对方取走了没有，不说「已经传到」", () => {
    expect(handoverDelivery(status({ hosting: true }))).toBe("soon");
    expect(handoverDelivery(status({ hosting: true, peers: [] }))).toBe("waiting");
    expect(handoverDelivery(status({ link: "relay" }))).toBe("waiting");
  });

  it("一句话说清交给谁、带了几个子任务、到了没有", () => {
    const { handed } = i18nFor("zh-CN").t.tasks.computer;
    expect(handed("Mac mini", 0, "reached")).toBe("已交给 Mac mini，已经传到");
    expect(handed("Mac mini", 2, "waiting")).toBe(
      "已交给 Mac mini，连同 2 个子任务，它连上后会自动收到",
    );
  });
});
