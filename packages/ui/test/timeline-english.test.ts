import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { GlobalTimelinePage, TimelineEventRow } from "../src/features/timeline.js";
import { LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { CJK } from "./i18n-guard.js";

/**
 * ATM-T-1240：英文时间线保留用户数据。
 *
 * 向量来自真实服务（`apps/desktop/native/ui-bridge/tests/timeline.rs` 经界面路由取回，`present.rs` 每种专门句式
 * 各一条，带中英文用户数据）。英文下逐条断言整句文字：界面文字是英文、任务标题与 Agent 写的说明原样出现；
 * 用户数据包在 `data-user-content` 节点里，那里的中文是数据，不算界面漏译。中文下渲染与服务端正文一致，
 * `facts` 不影响中文。
 */
type Vector = {
  type: string;
  key: string | null;
  actor: string;
  title: string;
  detail: string;
  facts: Record<string, unknown>;
};

const vectors = JSON.parse(
  readFileSync(
    join(process.cwd(), "apps/desktop/native/ui-bridge/tests/data/ui-timeline-vectors.json"),
    "utf8",
  ),
) as Vector[];

const english: LanguageState = { preference: "en", resolved: "en", source: "preference" };

function inEnglish(element: ReactElement, queryClient = new QueryClient()): string {
  return renderToStaticMarkup(
    createElement(
      LanguageProvider,
      { bridge: { language: english } },
      createElement(QueryClientProvider, { client: queryClient }, element),
    ),
  );
}

function row(event: Record<string, unknown>, lang: "en" | "zh-CN"): string {
  const element = createElement(TimelineEventRow, { event });
  return lang === "en" ? inEnglish(element) : renderToStaticMarkup(element);
}

const USER_DATA = /<bdi data-user-content="">([\s\S]*?)<\/bdi>/gu;

/** 正文那一行的纯文字。 */
function summaryText(markup: string): string {
  const body = /<div class="atm-row-title atm-event-summary">([\s\S]*?)<\/div>/u.exec(markup)?.[1];
  return (body ?? "").replace(/<[^>]*>/gu, "");
}

/** 去掉用户数据之后，整段标记里（文字与属性）不得有汉字或全角标点。 */
function expectInterfaceEnglish(markup: string) {
  const outside = markup.replace(USER_DATA, "");
  expect(outside.match(new RegExp(CJK.source, "gu")) ?? []).toEqual([]);
}

function userData(markup: string): string[] {
  return [...markup.matchAll(USER_DATA)].map((m) => m[1]!);
}

/** 向量顺序与 `cases()` 一致：每条的英文整句与必须原样带出的用户数据。 */
const EXPECTED: [type: string, sentence: string, data: string[]][] = [
  ["work.created", "Created task K-T-0001 “拆分列表” as Ready", ["K-T-0001", "拆分列表"]],
  [
    "work.progressed",
    "Updated progress on K-T-0001 “Split the list” (40% → 50%): 做了一半 half done",
    ["K-T-0001", "Split the list", "做了一半 half done"],
  ],
  ["work.blocked", "Updated progress on K-T-0001 “拆分列表”: 等接口", ["拆分列表", "等接口"]],
  ["work.waiting", "K-T-0001 “拆分列表” is waiting: 等用户确认", ["拆分列表", "等用户确认"]],
  ["work.completed", "Completed task K-T-0001 “拆分列表”", ["拆分列表"]],
  ["work.started", "Started K-T-0001", ["K-T-0001"]],
  ["work.claimed", "Claimed task K-T-0001 “拆分列表”", ["拆分列表"]],
  ["work.released", "Released task K-T-0001 “拆分列表”", ["拆分列表"]],
  ["work.verification_requested", "Submitted K-T-0001 “拆分列表” for review", ["拆分列表"]],
  ["work.cancelled", "Cancelled task K-T-0001 “拆分列表”", ["拆分列表"]],
  ["work.reopened", "Reopened K-T-0001 “拆分列表”", ["拆分列表"]],
  ["work.moved", "Moved task K-T-0001 “拆分列表”", ["拆分列表"]],
  ["work.readied", "K-T-0001 “拆分列表” moved from Backlog to Ready", ["拆分列表"]],
  ["work.assigned", "Handed K-T-0001 “拆分列表” to 办公室", ["拆分列表", "办公室"]],
  ["work.assigned", "K-T-0001 “拆分列表” is no longer tied to a computer", ["拆分列表"]],
  [
    "work.relations_changed",
    "Changed relations of K-T-0001 “拆分列表”: depends on K-T-0002, K-T-0003; discovered from K-T-0009",
    ["K-T-0002", "K-T-0003", "K-T-0009"],
  ],
  [
    "work.relations_changed",
    "Changed relations of K-T-0001: dependencies cleared; source cleared",
    ["K-T-0001"],
  ],
  [
    "work.updated",
    "K-T-0001 “拆分列表” (edit), status In progress: 改了标题",
    ["拆分列表", "edit", "改了标题"],
  ],
  [
    "record.created",
    "Recorded decision K-D-001 “选 SQLite”: 单库更简单",
    ["K-D-001", "选 SQLite", "单库更简单"],
  ],
  ["record.created", "Added record K-F-002 “Port 9999”", ["K-F-002", "Port 9999"]],
  ["project.update.published", "Project summary: 本周完成拆分", ["本周完成拆分"]],
  ["project.update.drafted", "Project summary updated", []],
  ["checklist.updated", "Checklist item on K-T-0001 marked done", ["K-T-0001"]],
  ["checklist.batch_updated", "Updated checklist on K-T-0001: 3 items", ["K-T-0001"]],
  ["agent.joined", "codex joined as Reviewer", ["codex"]],
  ["agent.left", "codex ended the session: 复核完成", ["codex", "复核完成"]],
  ["agent.force_closed", "Desktop user ended the session", []],
  [
    "agent.git_context.updated",
    "Git context for claude: branch 功能/时间线, HEAD 01234567, uncommitted changes",
    ["claude", "功能/时间线", "01234567"],
  ],
  ["backup.created", "PROJECT backup (scheduled)", ["PROJECT", "scheduled"]],
  ["backup.failed", "Backup: IO_ERROR", ["IO_ERROR"]],
  ["objective.created", "Created objective “交付桌面体验”", ["交付桌面体验"]],
  ["milestone.created", "Created milestone “Beta”", ["Beta"]],
  ["quick.created", "买咖啡豆", ["买咖啡豆"]],
  ["custom.thing_done", "Project changed (AGG)", ["AGG"]],
];

function event(vector: Vector, sequence: number): Record<string, unknown> {
  return {
    ...vector,
    sequence,
    projectCode: "TML",
    projectName: "Timeline",
    created_at: "2026-10-05T00:00:00.000Z",
  };
}

function withoutFacts(value: Record<string, unknown>): Record<string, unknown> {
  const copy = { ...value };
  delete copy.facts;
  return copy;
}

describe("英文时间线保留用户数据（ATM-T-1240）", () => {
  it("向量覆盖 present.rs 的每种专门句式", () => {
    expect(vectors.map((v) => v.type)).toEqual(EXPECTED.map(([type]) => type));
    for (const v of vectors) expect(v.facts).toBeTypeOf("object");
  });

  it.each(EXPECTED.map((expected, i) => [i, ...expected] as const))(
    "%i %s：整句英文，用户数据原样带出",
    (i, type, sentence, data) => {
      const vector = vectors[i]!;
      expect(vector.type).toBe(type);
      const markup = row(event(vector, i + 1), "en");
      expect(summaryText(markup)).toBe(sentence);
      for (const value of data) expect(userData(markup)).toContain(value);
      expectInterfaceEnglish(markup);
      // 服务端的中文正文不出现在英文界面里（正文本身就是用户数据的那种除外）。
      if (!data.includes(vector.detail)) expect(markup).not.toContain(vector.detail);
    },
  );

  it("业务键写进英文正文后不在下一行重复；没写进的照常列出", () => {
    const created = row(event(vectors[0]!, 1), "en");
    expect(created.split("K-T-0001")).toHaveLength(2);
    const joined = row(event(vectors[22]!, 23), "en");
    expect(joined).toContain("<strong>AGG</strong>");
  });

  it("恢复撤销的事件在英文里带标注；总览的全局时间线同样按 facts 拼句", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["overview"], {
      recentEvents: [
        {
          ...event(vectors[0]!, 9),
          detail: `${vectors[0]!.detail}（已被恢复撤销）`,
          facts: { ...vectors[0]!.facts, undone: true },
        },
        event(vectors[1]!, 8),
      ],
    });
    const markup = inEnglish(
      createElement(GlobalTimelinePage, {
        client: { overview: vi.fn() } as unknown as AyanamiClient,
      }),
      queryClient,
    );
    expectInterfaceEnglish(markup);
    const text = markup.replace(/<[^>]*>/gu, "");
    expect(text).toContain("Created task K-T-0001 “拆分列表” as Ready (undone by a restore)");
    expect(text).toContain(
      "Updated progress on K-T-0001 “Split the list” (40% → 50%): 做了一半 half done",
    );
    expect(userData(markup)).toContain("做了一半 half done");
  });

  it("没有 facts 的事件（旧数据）退回事件叫法，不显示服务端中文", () => {
    const legacy = withoutFacts(event(vectors[1]!, 2));
    const markup = row(legacy, "en");
    expect(summaryText(markup)).toBe("Task progress updated");
    expectInterfaceEnglish(markup);
  });

  it("中文照旧显示服务端正文：facts 不改变中文渲染的任何字节", () => {
    vectors.forEach((vector, i) => {
      const withFacts = row(event(vector, i + 1), "zh-CN");
      const without = withoutFacts(event(vector, i + 1));
      expect(withFacts).toBe(row(without, "zh-CN"));
      expect(summaryText(withFacts)).toBe(vector.detail);
      expect(withFacts).not.toContain("data-user-content");
    });
  });
});
