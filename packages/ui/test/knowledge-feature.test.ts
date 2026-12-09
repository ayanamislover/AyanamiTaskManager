import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { KnowledgePage } from "../src/features/knowledge.js";
import { KnowledgeBackupPanel } from "../src/features/knowledge-backup-panel.js";
import { catalogs } from "../src/i18n/index.js";
import {
  displayList,
  listValue,
  mergeImportedFileSource,
} from "../src/features/knowledge-support.js";

const featurePath = join(process.cwd(), "packages", "ui", "src", "features", "knowledge.tsx");
const supportPath = join(
  process.cwd(),
  "packages",
  "ui",
  "src",
  "features",
  "knowledge-support.ts",
);
const detailPath = join(process.cwd(), "packages", "ui", "src", "features", "knowledge-detail.tsx");
const editorPath = join(process.cwd(), "packages", "ui", "src", "features", "knowledge-editor.tsx");
const stylePath = join(process.cwd(), "packages", "ui", "src", "styles", "features-knowledge.css");

function client(): AyanamiClient {
  return {
    knowledge: {
      search: vi.fn(),
      get: vi.fn(),
      history: vi.fn(),
      save: vi.fn(),
      update: vi.fn(),
      archive: vi.fn(),
      previewRecord: vi.fn(),
    },
    backups: { list: vi.fn(), createKnowledge: vi.fn(), restore: vi.fn() },
    data: { importSources: vi.fn(), previewImport: vi.fn(), applyImport: vi.fn() },
  } as unknown as AyanamiClient;
}

function renderCatalog(): string {
  const queryClient = new QueryClient();
  queryClient.setQueryData(["knowledge", "search", "", "", false, 0], {
    pages: [
      {
        hits: [
          {
            id: "knowledge-1",
            revision: 2,
            version: 2,
            slug: "sqlite-paths",
            title: "SQLite 路径约定",
            summary: "用于 Windows 路径校验。",
            useWhen: "迁移时",
            tags: ["sqlite"],
            appliesTo: ["Windows"],
            createdAt: "2026-09-14T00:00:00.000Z",
            archived: false,
          },
        ],
        hasMore: true,
        nextCursor: "k1.next.digest",
      },
    ],
    pageParams: [undefined],
  });
  return renderToStaticMarkup(
    createElement(
      QueryClientProvider,
      { client: queryClient },
      createElement(KnowledgePage, { client: client(), notify: vi.fn() }),
    ),
  );
}

describe("Knowledge feature", () => {
  it("round-trips list separators without consuming the editor's raw input", () => {
    expect(listValue("sqlite、windows\nportable, desktop，server")).toEqual([
      "sqlite",
      "windows",
      "portable",
      "desktop",
      "server",
    ]);
    // 显示用的分隔符随语言变（中文顿号、英文逗号），输入时两种都认。
    for (const t of [catalogs["zh-CN"], catalogs.en]) {
      expect(listValue(displayList(["sqlite", "windows"], t))).toEqual(["sqlite", "windows"]);
    }
    expect(displayList(["sqlite", "windows"], catalogs["zh-CN"])).toBe("sqlite、windows");
    expect(displayList(["sqlite", "windows"], catalogs.en)).toBe("sqlite, windows");
    expect(listValue("sqlite,")).toEqual(["sqlite"]);
  });

  it("preserves full source metadata and reports duplicate imports", () => {
    const empty = mergeImportedFileSource([], "guide.md");
    expect(empty.outcome).toBe("added");
    expect(empty.sourceRefs).toEqual([{ type: "file", reference: "guide.md" }]);

    const sources = Array.from({ length: 30 }, (_, index) => ({
      type: "manual" as const,
      reference: `source-${index}`,
    }));
    const full = mergeImportedFileSource(sources, "guide.md");
    expect(full.outcome).toBe("at-capacity");
    expect(full.sourceRefs).toEqual(sources);

    const twentyNine = mergeImportedFileSource(sources.slice(0, 29), "guide.md");
    expect(twentyNine.outcome).toBe("added");
    expect(twentyNine.sourceRefs).toHaveLength(30);
    expect(twentyNine.sourceRefs.at(-1)).toEqual({ type: "file", reference: "guide.md" });

    const duplicate = mergeImportedFileSource(twentyNine.sourceRefs, "guide.md");
    expect(duplicate.outcome).toBe("duplicate");
    expect(duplicate.sourceRefs).toEqual(twentyNine.sourceRefs);
  });

  it("keeps save-time navigation and history pagination contracts explicit", () => {
    const pageSource = readFileSync(featurePath, "utf8");
    const editorSource = readFileSync(editorPath, "utf8");
    const detailSource = readFileSync(detailPath, "utf8");
    expect(editorSource).toContain("<fieldset disabled={pending}");
    expect(pageSource).toContain("navigationEpoch");
    expect(pageSource).toContain("operation !== navigationEpoch.current");
    expect(pageSource).toContain("nextRevision");
    expect(pageSource).toContain("fetchNextPage()");
    expect(detailSource).toContain("t.loadEarlier");
    expect(catalogs["zh-CN"].knowledge.detail.loadEarlier).toBe("加载更早修订");
  });

  it("renders a global catalog with Markdown actions and no native select or HTML injection", () => {
    const markup = renderCatalog();
    expect(markup).toContain("知识库");
    expect(markup).toContain("SQLite 路径约定");
    expect(markup).toContain("导入 Markdown");
    expect(markup).toContain("导出 Markdown");
    expect(markup).toContain("加载更多知识");
    expect(markup).not.toMatch(/<select(?:\s|>)/u);
    expect(readFileSync(featurePath, "utf8")).not.toContain("dangerouslySetInnerHTML");
  });

  it("keeps knowledge page source contracts and visual styles", () => {
    const source = [featurePath, supportPath, detailPath, editorPath]
      .map((path) => readFileSync(path, "utf8"))
      .join("\n");
    const styles = readFileSync(stylePath, "utf8");
    for (const contract of [
      "client.knowledge.search",
      "readFullEntry",
      "sourceVersion",
      "t.save",
      "t.history",
      "t.loadRevision",
      "t.copyReference",
      "JSON.stringify(metadata, null, 2)",
      "results.fetchNextPage()",
      "saveOperation",
    ]) {
      expect(source).toContain(contract);
    }
    // 按钮文字来自目录（ADR-018），中文叫法照旧。
    const { editor, detail } = catalogs["zh-CN"].knowledge;
    expect([editor.save, detail.history, detail.loadRevision, detail.copyReference]).toEqual([
      "确认保存修订",
      "修订历史",
      "载入为新修订",
      "复制引用",
    ]);
    expect(styles).toContain(".atm-knowledge-layout");
    expect(styles).toContain(".atm-knowledge-markdown");
    expect(styles).toContain(".atm-knowledge-body-editor");
  });

  it("lists whole-store backups as restorable knowledge backups instead of an empty state that never fills", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(
      ["backups", "knowledge"],
      [
        {
          id: "store-1",
          scope: "STORE",
          reason: "DAILY",
          sizeBytes: 4096,
          createdAt: "2026-10-09T00:00:00.000Z",
          verifiedAt: "2026-10-09T00:00:01.000Z",
        },
        // 只带 `kind` 的行（3.0 备份列表的原始形状）与什么都没带的行。
        { id: "store-2", scope: "STORE", kind: "PRE_RESTORE", sizeBytes: 1024, createdAt: "" },
        { id: "store-3", scope: "STORE", sizeBytes: 1024, createdAt: "" },
      ],
    );
    const markup = renderToStaticMarkup(
      createElement(
        QueryClientProvider,
        { client: queryClient },
        createElement(KnowledgeBackupPanel, { client: client(), notify: vi.fn() }),
      ),
    );
    // peer W5 r2：3.0 的备份是整库的（STORE），按知识库范围恢复；文案对 2.0、3.0 都成立。
    // 种类按 `backupKindLabel` 出叫法：不显示原始枚举，没有种类时不冒充「手动备份」。
    expect(markup).toContain("整库备份 · 每日备份 · 4.0 KB");
    expect(markup).toContain("整库备份 · 恢复前的备份 · 1.0 KB");
    expect(markup).toContain("整库备份 · 备份 · 1.0 KB");
    expect(markup).not.toContain("DAILY");
    expect(markup).not.toContain("手动备份");
    expect(markup).toContain(">恢复<");
    expect(markup).not.toContain("没有知识库备份");
    expect(markup).toContain("备份包含本地共享知识库");
    expect(markup).not.toContain("仅备份本地共享知识数据库");
  });

  it("lists 2.x knowledge backups with a merge entry and nothing else from the legacy catalog", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["backups", "knowledge"], []);
    queryClient.setQueryData(["import-sources"], {
      packages: [],
      legacyBackups: [
        {
          id: "lb-k",
          scope: "KNOWLEDGE",
          importable: "AS_KNOWLEDGE",
          reason: "KNOWLEDGE_DAILY",
          sizeBytes: 2048,
          createdAt: "2026-09-01T00:00:00.000Z",
        },
        {
          id: "lb-p",
          scope: "PROJECT",
          importable: "AS_PROJECT",
          reason: "DAILY",
          sizeBytes: 4096,
          createdAt: "2026-09-01T00:00:00.000Z",
        },
      ],
    });
    const markup = renderToStaticMarkup(
      createElement(
        QueryClientProvider,
        { client: queryClient },
        createElement(KnowledgeBackupPanel, { client: client(), notify: vi.fn() }),
      ),
    );
    expect(markup).toContain("2.x 知识库备份");
    expect(markup).toContain("KNOWLEDGE_DAILY");
    expect(markup).toContain(">合并进知识库<");
    expect(markup).not.toContain(">DAILY ·");
    const source = readFileSync(
      join(process.cwd(), "packages", "ui", "src", "features", "knowledge-backup-panel.tsx"),
      "utf8",
    );
    // 合并前先预览、确认，提示新增与保持不变的条数。
    expect(source).toContain("client.data.previewImport(source)");
    expect(source).toContain("dialogs.confirm(");
    expect(source).toContain("client.data.applyImport(source)");
  });

  it("exposes the global KNOWLEDGE backup and restore entry in settings", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(
      ["backups", "knowledge"],
      [
        {
          id: "backup-1",
          scope: "KNOWLEDGE",
          reason: "MANUAL",
          sizeBytes: 2048,
          createdAt: "2026-09-14T00:00:00.000Z",
          verifiedAt: "2026-09-14T00:00:01.000Z",
        },
      ],
    );
    const markup = renderToStaticMarkup(
      createElement(
        QueryClientProvider,
        { client: queryClient },
        createElement(KnowledgeBackupPanel, { client: client(), notify: vi.fn() }),
      ),
    );
    expect(markup).toContain('data-testid="knowledge-backup-panel"');
    expect(markup).toContain("知识库备份");
    expect(markup).toContain("手动备份 · 2.0 KB");
    expect(markup).toContain("恢复");
    const backupSource = readFileSync(
      join(process.cwd(), "packages", "ui", "src", "features", "knowledge-backup-panel.tsx"),
      "utf8",
    );
    expect(backupSource).toContain('scope === "KNOWLEDGE"');
    expect(backupSource).toContain("createKnowledge");
    expect(backupSource).toContain("t.showAll");
  });
});
