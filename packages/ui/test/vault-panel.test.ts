import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, VaultItemView, VaultStatus } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { VaultPanel, clearIfSubmitted } from "../src/features/vault-panel.js";
import { VAULT_QUERY_KEY } from "../src/features/vault-parts.js";
import { deskPending } from "../src/features/desk-sync-support.js";
import { LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { CJK } from "./i18n-guard.js";

const source = readFileSync(
  join(process.cwd(), "packages", "ui", "src", "features", "vault-panel.tsx"),
  "utf8",
);
const client = {
  getVaultStatus: vi.fn(),
  listVaultItems: vi.fn(),
} as unknown as AyanamiClient;

const status: VaultStatus = {
  states: ["VAULT_OK", "VAULT_SYNC_ON"],
  reason: null,
  items: 3,
  historyRows: 0,
  lkVer: 1,
};

function item(name: string, overrides: Partial<VaultItemView> = {}): VaultItemView {
  return {
    id: `id-${name}`,
    name,
    kind: "env",
    size: 4,
    binary: false,
    state: "SYNCED",
    version: 1,
    updatedAt: "2026-12-14T00:00:00.000Z",
    lastUsedAt: null,
    syncedFrom: null,
    pending: false,
    ...overrides,
  };
}

const PROJECTS = [
  { id: "p1", code: "ATM", name: "Task Manager" },
  { id: "p2", code: "WEB", name: "Website" },
];

function render(items: VaultItemView[], lang: "zh-CN" | "en" = "zh-CN"): string {
  const queryClient = new QueryClient();
  queryClient.setQueryData([...VAULT_QUERY_KEY, "status"], status);
  queryClient.setQueryData([...VAULT_QUERY_KEY, "items"], items);
  queryClient.setQueryData(["projects"], PROJECTS);
  queryClient.setQueryData(
    [...VAULT_QUERY_KEY, "access"],
    [{ projectId: "p1", code: "ATM", name: "Task Manager", grantedAt: "2026-12-19T00:00:00.000Z" }],
  );
  const language: LanguageState = { preference: lang, resolved: lang, source: "preference" };
  return renderToStaticMarkup(
    createElement(
      LanguageProvider,
      { bridge: { language } },
      createElement(
        QueryClientProvider,
        { client: queryClient },
        createElement(VaultPanel, { client, notify: vi.fn() }),
      ),
    ),
  );
}

describe("密钥库面板", () => {
  it("还没传上去的标「待上传」，传上去的才标「已同步」，只在本机的标「仅本机」（评审 R1-5）", () => {
    const html = render([
      item("WAITING", { pending: true }),
      item("DONE"),
      item("MINE", { state: "LOCAL" }),
    ]);
    expect(html).toMatch(
      /data-vault-item="WAITING"[\s\S]*?data-vault-state="pending"[^>]*>待上传</u,
    );
    expect(html).toMatch(/data-vault-item="DONE"[\s\S]*?data-vault-state="synced"[^>]*>已同步</u);
    expect(html).toMatch(/data-vault-item="MINE"[\s\S]*?data-vault-state="local"[^>]*>仅本机</u);
    const en = render([item("WAITING", { pending: true }), item("DONE")], "en");
    expect(en).toContain(">Waiting to upload<");
    expect(en).toContain(">Synced<");
    expect(en).not.toMatch(CJK);
  });

  it("已授权的项目列出来能撤销，没选项目时不能授权", () => {
    const html = render([]);
    const access = html.slice(html.indexOf("可取用的项目"));
    expect(access).toMatch(/data-vault-access=""[\s\S]*Task Manager[\s\S]*aria-label="撤销 ATM"/u);
    expect(access).not.toContain('aria-label="撤销 WEB"');
    expect(access).toMatch(/<button[^>]*disabled=""[^>]*>授权</u);
  });

  it("新建的值不经 react-query 的 mutation（它会把参数留在缓存里，评审 R1-4）", () => {
    expect(source).toMatch(/await client\.createVaultItem\(\{ name, kind: "env", value \}\)/u);
    const mutations = source.match(/useMutation\(\{[\s\S]*?\n {2}\}\);/gu) ?? [];
    expect(mutations.length).toBeGreaterThan(0);
    for (const block of mutations) expect(block).not.toMatch(/createVaultItem|value/u);
    expect(source).not.toMatch(/mutateAsync|console\./u);
  });

  it("文本条目有显示与复制，不是文本的没有；默认看不到值", () => {
    const html = render([item("TEXT"), item("cert.der", { kind: "file", binary: true })]);
    expect(html).toContain('aria-label="显示 TEXT"');
    expect(html).toContain('aria-label="复制 TEXT"');
    expect(html).not.toMatch(/(显示|复制) cert\.der/u);
    expect(html).toContain('aria-label="删除 cert.der"');
    expect(html).not.toContain("atm-vault-value");
  });

  it("显示与复制直接调客户端，不经 react-query（响应会留在缓存里）", () => {
    expect(source).toMatch(/await client\.revealVaultItem\(item\.id\)/u);
    expect(source).toMatch(/await client\.copyVaultItem\(item\.id\)/u);
    const cached = source.match(/use(?:Mutation|Query)\(\{[\s\S]*?\n {2}\}\);/gu) ?? [];
    expect(cached.length).toBeGreaterThanOrEqual(3);
    for (const block of cached) expect(block).not.toMatch(/reveal|copyVaultItem/u);
    // 不走网页的剪贴板接口：那样会进剪贴板历史与云剪贴板。
    expect(source).not.toMatch(/navigator\.clipboard|copyToClipboard|copyText/u);
  });

  it("保存成功先清空这次提交的表单、再放开按钮与刷新；请求在路上时改过的字段不清（评审 R2-5）", () => {
    expect(clearIfSubmitted("A_TOKEN", "A_TOKEN")).toBe("");
    expect(clearIfSubmitted("B_TOKEN", "A_TOKEN")).toBe("B_TOKEN");
    expect(clearIfSubmitted("", "A_TOKEN")).toBe("");
    const body = source.slice(
      source.indexOf("const create = async"),
      source.indexOf("const remove"),
    );
    const order = ["saved();", "setCreating(false);", "await refresh();"].map((s) =>
      body.lastIndexOf(s),
    );
    expect(order.every((i) => i > 0)).toBe(true);
    expect([...order].sort((x, y) => x - y)).toEqual(order);
    expect(body).not.toMatch(/finally/u);
  });

  it("「等待中的修改」算上密钥库待传的条目", () => {
    expect(deskPending({ pendingUpload: 2, staged: 1, vault: { items: 5, pending: 3 } })).toBe(6);
    expect(deskPending({ pendingUpload: 2, staged: 1, vault: null })).toBe(3);
    expect(deskPending({ pendingUpload: 2, staged: 1 })).toBe(3);
  });
});
