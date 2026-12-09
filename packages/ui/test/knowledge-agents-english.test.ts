import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, KnowledgeEntry } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { AgentIntegrationCard } from "../src/features/agent-integration-card.js";
import { AgentsLoading, AgentsPage } from "../src/features/agents.js";
import { KnowledgePage } from "../src/features/knowledge.js";
import { KnowledgeDetail } from "../src/features/knowledge-detail.js";
import { KnowledgeEditor } from "../src/features/knowledge-editor.js";
import {
  emptyForm,
  KnowledgeProblem,
  knowledgeErrorText,
  knowledgeNoticeText,
  sourceLabel,
  type KnowledgeNotice,
} from "../src/features/knowledge-support.js";
import { McpBridgeObservationView, McpBridgePanel } from "../src/mcp-bridge-panel.js";
import type { AgentIntegrationReport, McpBridgeObservation } from "../src/contracts.js";
import { i18nFor, LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { CJK } from "./i18n-guard.js";

/**
 * ADR-018 第 5 节「英文渲染不漏中文」：知识库与 Agent（第 4 批）——知识目录、详情、编辑器与提示条，
 * Agent 页、设置页的 Agent 接入卡片与 MCP bridge 观测，在 `en` 下用 ASCII 夹具渲染，
 * 输出里（文字与属性）不得有汉字或全角标点。
 */
const english: LanguageState = { preference: "en", resolved: "en", source: "preference" };
const en = i18nFor("en");
const zh = i18nFor("zh-CN");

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

function knowledgeClient(): AyanamiClient {
  return {
    knowledge: {
      search: vi.fn(),
      get: vi.fn(),
      history: vi.fn(),
      save: vi.fn(),
      archive: vi.fn(),
    },
  } as unknown as AyanamiClient;
}

const entry = {
  id: "knowledge-1",
  revisionId: "rev-2",
  revision: 2,
  version: 2,
  slug: "sqlite-paths",
  title: "SQLite paths",
  summary: "How Windows paths are checked.",
  useWhen: "",
  tags: ["sqlite", "windows"],
  aliases: [],
  appliesTo: [],
  bodyMarkdown: "# Paths\n\nUse long paths.",
  sourceRefs: [
    { type: "project_record", reference: "ATM-R-1", recordId: "r-1", sourceVersion: 3 },
    { type: "file", reference: "guide.md" },
  ],
  archived: true,
  createdAt: "2026-09-14T00:00:00.000Z",
  toc: [{ id: "paths", title: "Paths", level: 1 }],
} as unknown as KnowledgeEntry & { toc: Array<{ id: string; title: string; level: number }> };

describe("知识库与 Agent 的英文渲染", () => {
  it("知识目录：页头、搜索、条目元信息、加载更多都是英文", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["knowledge", "search", "", "", false, 0], {
      pages: [
        {
          hits: [
            { ...entry, tags: ["sqlite", "windows"] },
            { ...entry, id: "knowledge-2", tags: [], archived: false },
          ],
          hasMore: true,
          nextCursor: "k1.next",
        },
      ],
      pageParams: [undefined],
    });
    const markup = render(
      createElement(KnowledgePage, { client: knowledgeClient(), notify: vi.fn() }),
      queryClient,
    );
    expect(markup).toContain("Knowledge base");
    expect(markup).toContain("Import Markdown");
    expect(markup).toContain("sqlite, windows · v2 · Archived");
    expect(markup).toContain("No tags · v2");
    expect(markup).toContain("Load more entries");
    expectNoChinese(markup);
  });

  it("知识目录为空时的空态", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["knowledge", "search", "", "", false, 0], {
      pages: [{ hits: [], hasMore: false, nextCursor: null }],
      pageParams: [undefined],
    });
    const markup = render(
      createElement(KnowledgePage, { client: knowledgeClient(), notify: vi.fn() }),
      queryClient,
    );
    expect(markup).toContain("No matching entries");
    expect(markup).toContain("Select an entry");
    expectNoChinese(markup);
  });

  it("详情：徽章、字段、来源、目录、修订历史与界面自己发现的错误", () => {
    const markup = render(
      createElement(KnowledgeDetail, {
        entry,
        showHistory: true,
        history: [
          {
            ...entry,
            revision: 1,
            revisionId: "rev-1",
            title: "SQLite paths",
            summary: "First draft",
          },
        ],
        historyLoading: false,
        historyLoadingMore: false,
        historyHasMore: true,
        historyError: null,
        onEdit: vi.fn(),
        onArchive: vi.fn(),
        onCopyReference: vi.fn(),
        onToggleHistory: vi.fn(),
        onLoadMoreHistory: vi.fn(),
        onLoadRevision: vi.fn(),
        archivePending: false,
        archiveError: new KnowledgeProblem("missingRevision"),
        notice: knowledgeNoticeText({ kind: "revisionLoaded", revision: 1 }, en.t),
      }),
    );
    expect(markup).toContain("Revision v2 · Updated Sep 14,");
    expect(markup).toContain("Restore entry");
    expect(markup).toContain("Project · ATM-R-1 · v3");
    expect(markup).toContain("Contents (1)");
    expect(markup).toContain("Load earlier revisions");
    expect(markup).toContain(en.t.knowledge.problems.missingRevision);
    expectNoChinese(markup);
  });

  it("编辑器：超限、待加入的导入文件、放弃草稿提示与字段名", () => {
    const sources = Array.from({ length: 31 }, (_, index) => ({
      type: "manual" as const,
      reference: `source-${index}`,
    }));
    const markup = render(
      createElement(KnowledgeEditor, {
        form: { ...emptyForm(), id: "k-1", version: 4, title: "T", sourceRefs: sources },
        pending: false,
        onChange: vi.fn(),
        onDirty: vi.fn(),
        onSave: vi.fn(),
        onRemoveSource: vi.fn(),
        pendingFileSource: "guide.md",
        onAddFileSource: vi.fn(),
        onCancel: vi.fn(),
        error: new KnowledgeProblem("inconsistentPage"),
        notice: knowledgeNoticeText({ kind: "unsaved", action: "select" }, en.t),
        discardPrompt: true,
        onKeepDraft: vi.fn(),
        onDiscardDraft: vi.fn(),
      }),
    );
    expect(markup).toContain("Edit entry");
    expect(markup).toContain("Sources (31/30)");
    expect(markup).toContain('aria-label="Remove source manual · source-0"');
    expect(markup).toContain("Discard draft and continue");
    expect(markup).toContain("Save revision");
    expectNoChinese(markup);
    const draft = render(
      createElement(KnowledgeEditor, {
        form: emptyForm(),
        pending: true,
        onChange: vi.fn(),
        onDirty: vi.fn(),
        onSave: vi.fn(),
        onRemoveSource: vi.fn(),
        onCancel: vi.fn(),
        error: null,
        notice: "",
        discardPrompt: false,
        onKeepDraft: vi.fn(),
        onDiscardDraft: vi.fn(),
      }),
    );
    expect(draft).toContain("New entry draft");
    expect(draft).toContain("No sources yet.");
    expectNoChinese(draft);
  });

  it("提示条存的是描述，按语言出文字；界面自己发现的问题两种语言都取目录", () => {
    const notices: KnowledgeNotice[] = [
      { kind: "fromRecord" },
      { kind: "newDraft" },
      { kind: "fileSourceAdded" },
      { kind: "fileSourceDuplicate" },
      { kind: "kept" },
      { kind: "unsaved", action: "select" },
      { kind: "unsaved", action: "create" },
      { kind: "unsaved", action: "import" },
      { kind: "unsaved", action: "revision" },
      { kind: "imported", outcome: "added" },
      { kind: "imported", outcome: "duplicate" },
      { kind: "imported", outcome: "overLimit", count: 31 },
      { kind: "imported", outcome: "kept", count: 30 },
      { kind: "revisionLoaded", revision: 3 },
    ];
    for (const notice of notices) {
      const text = knowledgeNoticeText(notice, en.t);
      expect(text).not.toBe("");
      expectNoChinese(text);
      expect(knowledgeNoticeText(notice, zh.t)).toMatch(CJK);
    }
    expect(knowledgeNoticeText(null, en.t)).toBe("");
    expect(knowledgeNoticeText({ kind: "imported", outcome: "kept", count: 30 }, zh.t)).toBe(
      "Markdown 已载入草稿；原有 30 条来源已完整保留，可直接保存。本次导入文件仅作提示，未加入来源。",
    );
    const problem = new KnowledgeProblem("cursorRepeated");
    expect(knowledgeErrorText(problem, en)).toBe(en.t.knowledge.problems.cursorRepeated);
    expect(knowledgeErrorText(problem, zh)).toBe("知识正文分页游标重复，已停止读取");
    expect(sourceLabel({ type: "project_record", reference: "R-1" }, en.t)).toBe("Project · R-1");
  });

  it("Agent 页：冲突警告、项目分组、会话卡片与历史清单", () => {
    const projects = [{ id: "id-ATM", code: "ATM", name: "ATM", lifecycle: "ACTIVE" }] as any[];
    const now = Date.now();
    const session = (id: string, agentId: string, extra: Record<string, unknown>) => ({
      id,
      agentId,
      connectionState: "ONLINE",
      role: "PRIMARY",
      lastSeenAt: new Date(now - 60_000).toISOString(),
      startedAt: new Date(now - 3_600_000).toISOString(),
      git: {
        available: true,
        dirty: true,
        branch: "main",
        worktreeRoot: "C:\\work\\atm",
        head: "abcdef1234567",
      },
      ...extra,
    });
    const queryClient = new QueryClient();
    queryClient.setQueryData(["agents", "all", "ATM", "ATM"], {
      ATM: {
        owner: "ATM",
        items: [
          session("s-1", "codex", { displayName: "Codex", workState: "WORKING" }),
          session("s-2", "claude", { git: { available: false }, workState: "WAITING" }),
          session("s-3", "claude", { connectionState: "CLOSED" }),
          session("s-4", "codex", { workState: "editing" }),
          session("s-old", "old-agent", {
            connectionState: "CLOSED",
            lastSeenAt: new Date(now - 30 * 86_400_000).toISOString(),
          }),
        ],
        hasMore: false,
        loading: false,
        error: null,
        cursor: undefined,
        seenCursors: [],
      },
    });
    const markup = render(
      createElement(AgentsPage, { client: {} as AyanamiClient, projects }),
      queryClient,
    );
    expect(markup).toContain("Agents");
    expect(markup).toContain("active sessions are using the same Git branch: main");
    expect(markup).toContain("2 agents");
    expect(markup).toContain("Primary agent");
    expect(markup).toContain("Agent history");
    expect(markup).toContain("1, inactive for more than 7 days");
    // 会话的工作状态按目录出叫法，不显示原始枚举。
    expect(markup).toMatch(/>(Working|Waiting)</u);
    expect(markup).not.toMatch(/>(WORKING|WAITING)</u);
    expectNoChinese(markup);
  });

  it("Agent 页：没有会话与加载占位", () => {
    const empty = render(createElement(AgentsPage, { client: {} as AyanamiClient, projects: [] }));
    expect(empty).toContain("No agent sessions");
    expectNoChinese(empty);
    expectNoChinese(render(createElement(AgentsLoading)));
  });

  it("Agent 接入卡片：各状态与修复失败", () => {
    const report = (extra: Partial<AgentIntegrationReport>): AgentIntegrationReport => ({
      client: "CODEX",
      mcpInstalled: true,
      repairError: null,
      sharesRuleAndSkillsWith: null,
      cliAvailable: true,
      rule: { state: "MODIFIED", path: "AGENTS.md", version: 1 },
      skills: {
        state: "INSTALLED",
        skills: [{ name: "atm-task", state: "INSTALLED", version: 1 }],
      },
      ...extra,
    });
    const cards = [
      report({ repairError: "AGENT_RULE_MODIFIED_REQUIRES_REPAIR" }),
      report({ client: "CLAUDE_CODE", cliAvailable: false, mcpInstalled: false }),
      report({ client: "KIMI_CODE", cliAvailable: false }),
      report({ client: "CLAUDE", sharesRuleAndSkillsWith: "CLAUDE" }),
    ].map((value) =>
      render(
        createElement(AgentIntegrationCard, { report: value, pending: false, onAction: vi.fn() }),
      ),
    );
    expect(cards[0]).toContain("Automatic repair failed:");
    expect(cards[0]).toContain(">Repair<");
    expect(cards[1]).toContain("Not found; install and uninstall are unavailable");
    expect(cards[2]).toContain("Not found. Install Kimi Code first.");
    expect(cards[3]).toContain("Shared with Claude Desktop");
    for (const card of cards) expectNoChinese(card);
  });

  it("MCP bridge 观测：折叠态、连接清单与默认的英文时间", () => {
    const observation: McpBridgeObservation = {
      sampledAt: "2026-08-27T03:02:03.000Z",
      metric: "PRIVATE_BYTES",
      totalPrivateBytes: 64 * 1024 * 1024,
      bridges: [
        {
          pid: 4101,
          ownerPid: 101,
          ownerName: "codex",
          startedAt: "2026-08-27T02:00:00.000Z",
          privateBytes: 31 * 1024 * 1024,
        },
        {
          pid: 4102,
          ownerPid: null,
          ownerName: "claude",
          startedAt: "2026-08-27T02:01:00.000Z",
          privateBytes: 33 * 1024 * 1024,
        },
      ],
    };
    const view = render(createElement(McpBridgeObservationView, { observation }));
    // 卡片标题说明是什么，值只写数字（英文带单位在三等分的卡片里放不下）。
    expect(view).toContain("<span>Connections</span><strong>2</strong>");
    expect(view).toContain("<span>Client processes</span><strong>2</strong>");
    expect(view).toContain("Parent process unreadable");
    expect(view).toContain("Sampled Aug 27, 2026");
    expectNoChinese(view);
    const panel = render(createElement(McpBridgePanel, { load: vi.fn() }));
    expect(panel).toContain('aria-label="Expand MCP bridge monitor"');
    expectNoChinese(panel);
  });
});
