import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type {
  AyanamiClient,
  VaultItemView,
  VaultProjectAccess,
  VaultStatus,
} from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { VaultPage } from "../src/features/vault.js";
import { ProjectVaultAccess, VaultAccessPanel } from "../src/features/vault-access.js";
import { applyVaultChoice, VaultScopeModal } from "../src/features/vault-scope.js";
import {
  groupVaultItems,
  matchesVaultItem,
  VAULT_ACCESS_KEY,
  VAULT_ITEMS_KEY,
  VAULT_QUERY_KEY,
} from "../src/features/vault-parts.js";
import { i18nFor, LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { CJK } from "./i18n-guard.js";

const read = (name: string) =>
  readFileSync(join(process.cwd(), "packages", "ui", "src", "features", name), "utf8");
const client = {
  getVaultStatus: vi.fn(),
  listVaultItems: vi.fn(),
  listVaultAccess: vi.fn(),
  projects: { list: vi.fn() },
} as unknown as AyanamiClient;
const notify = vi.fn();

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
    group: null,
    ...overrides,
  };
}

const ATM = { id: "p1", code: "ATM", name: "Task Manager", lifecycle: "ACTIVE" };
const WEB = { id: "p2", code: "WEB", name: "Website", lifecycle: "ACTIVE" };
const OLD = { id: "p3", code: "OLD", name: "Archived", lifecycle: "ARCHIVED" };

function access(code: string, overrides: Partial<VaultProjectAccess> = {}): VaultProjectAccess {
  return {
    projectId: code,
    code,
    name: code,
    grantedAt: "2026-12-19T00:00:00.000Z",
    enabled: true,
    scope: "ALL",
    itemIds: [],
    groups: [],
    ...overrides,
  };
}

function render(
  element: ReactElement,
  data: {
    items?: VaultItemView[];
    access?: VaultProjectAccess[];
    states?: VaultStatus["states"];
    lang?: "zh-CN" | "en";
  } = {},
): string {
  const queryClient = new QueryClient();
  queryClient.setQueryData([...VAULT_QUERY_KEY, "status"], {
    ...status,
    states: data.states ?? status.states,
  });
  if (data.items) queryClient.setQueryData([...VAULT_ITEMS_KEY], data.items);
  if (data.access) queryClient.setQueryData([...VAULT_ACCESS_KEY], data.access);
  queryClient.setQueryData(["projects"], [ATM, WEB, OLD]);
  const lang = data.lang ?? "zh-CN";
  const language: LanguageState = { preference: lang, resolved: lang, source: "preference" };
  return renderToStaticMarkup(
    createElement(
      LanguageProvider,
      { bridge: { language } },
      createElement(QueryClientProvider, { client: queryClient }, element),
    ),
  );
}
const page = () => createElement(VaultPage, { client, notify });

describe("密钥库页", () => {
  it("还没传上去的标「待上传」，传上去的才标「已同步」，只在本机的标「仅本机」（评审 R1-5）", () => {
    const items = [
      item("WAITING", { pending: true }),
      item("DONE"),
      item("MINE", { state: "LOCAL" }),
    ];
    const html = render(page(), { items });
    expect(html).toMatch(
      /data-vault-item="WAITING"[\s\S]*?data-vault-state="pending"[^>]*>待上传</u,
    );
    expect(html).toMatch(/data-vault-item="DONE"[\s\S]*?data-vault-state="synced"[^>]*>已同步</u);
    expect(html).toMatch(/data-vault-item="MINE"[\s\S]*?data-vault-state="local"[^>]*>仅本机</u);
    // 没开同步时不标。
    expect(render(page(), { items, states: ["VAULT_OK"] })).not.toContain("data-vault-state");
    const en = render(page(), { items, lang: "en" });
    expect(en).toContain(">Waiting to upload<");
    expect(en).toContain(">Synced<");
    expect(en).not.toMatch(CJK);
  });

  it("左边按分组列出个数：分组按名字排，未分组在最后", () => {
    const items = [
      item("A"),
      item("B", { group: "网站" }),
      item("C", { group: "服务器" }),
      item("D", { group: "服务器" }),
    ];
    expect(groupVaultItems(items).map((g) => [g.name, g.items.map((i) => i.name)])).toEqual([
      ["服务器", ["C", "D"]],
      ["网站", ["B"]],
      [null, ["A"]],
    ]);
    const html = render(page(), { items });
    const rail = html.slice(html.indexOf("atm-vault-groups"), html.indexOf("vault-items-title"));
    expect(
      [...rail.matchAll(/title="([^"]+)"[^>]*>[^<]*<\/span><span[^>]*>(\d+)</gu)]
        .map((m) => [m[1], m[2]])
        .slice(0, 4),
    ).toEqual([
      ["全部", "4"],
      ["服务器", "2"],
      ["网站", "1"],
      ["未分组", "1"],
    ]);
    expect(matchesVaultItem(items[1]!, " b ")).toBe(true);
    expect(matchesVaultItem(items[1]!, "网")).toBe(true);
    expect(matchesVaultItem(items[0]!, "网")).toBe(false);
  });

  it("文本密钥有显示与复制，不是文本的没有；默认看不到值", () => {
    const html = render(page(), {
      items: [item("TEXT"), item("cert.der", { kind: "file", binary: true })],
    });
    expect(html).toContain('aria-label="显示 TEXT"');
    expect(html).toContain('aria-label="复制 TEXT"');
    expect(html).not.toMatch(/(显示|复制) cert\.der/u);
    expect(html).toContain('aria-label="删除 cert.der"');
    expect(html).not.toContain("atm-vault-value");
  });

  it("值不经 react-query：新建、编辑、显示、复制都直接调客户端（它会把参数与响应留在缓存里，评审 R1-4）", () => {
    const editor = read("vault-editor.tsx");
    const items = read("vault-items.tsx");
    expect(editor).toMatch(/await client\.createVaultItem\(/u);
    expect(editor).toMatch(/await client\.updateVaultItem\(/u);
    expect(editor).not.toMatch(/@tanstack|console\./u);
    expect(items).toMatch(/await client\.revealVaultItem\(item\.id\)/u);
    expect(items).toMatch(/await client\.copyVaultItem\(item\.id\)/u);
    const cached = items.match(/use(?:Mutation|Query)\(\{[\s\S]*?\n {2}\}\);/gu) ?? [];
    expect(cached.length).toBe(2);
    for (const block of cached) expect(block).not.toMatch(/reveal|copyVaultItem|value/u);
    // 不走网页的剪贴板接口：那样会进剪贴板历史与云剪贴板。
    expect(items).not.toMatch(
      /mutateAsync|console\.|navigator\.clipboard|copyToClipboard|copyText/u,
    );
  });
});

describe("宿主没有密钥库（Mac）", () => {
  const none = { ...status, states: ["VAULT_UNAVAILABLE"], reason: "VAULT_NOT_CONFIGURED" };
  it("项目页不画开关：授权表照样读得到，不能凭它判断", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData([...VAULT_QUERY_KEY, "access"], [access("WEB")]);
    const draw = () =>
      renderToStaticMarkup(
        createElement(
          QueryClientProvider,
          { client: queryClient },
          createElement(ProjectVaultAccess, { client, project: WEB, notify }),
        ),
      );
    queryClient.setQueryData([...VAULT_QUERY_KEY, "status"], status);
    expect(draw()).toContain("atm-vault-pill");
    queryClient.setQueryData([...VAULT_QUERY_KEY, "status"], none);
    expect(draw()).toBe("");
  });

  it("直接打开密钥库页：说明这个宿主没有，不拿 Windows 账户的提醒吓人", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData([...VAULT_QUERY_KEY, "status"], none);
    const markup = renderToStaticMarkup(
      createElement(
        QueryClientProvider,
        { client: queryClient },
        createElement(VaultPage, { client, notify }),
      ),
    );
    expect(markup).toContain(i18nFor("zh-CN").t.vault.hostWithout);
    expect(markup).not.toContain("Windows");
  });
});

describe("按项目授权", () => {
  const pill = (rows: VaultProjectAccess[] | undefined, lang?: "en") =>
    render(createElement(ProjectVaultAccess, { client, project: WEB, notify }), {
      ...(rows ? { access: rows } : {}),
      ...(lang ? { lang } : {}),
    });

  it("项目页的开关照实显示：没授权、关掉的、全部、仅几项；还没读到时不画", () => {
    expect(pill(undefined)).toBe("");
    for (const rows of [
      [],
      [access("ATM")],
      [access("WEB", { enabled: false, scope: "SELECTED", itemIds: ["a"] })],
    ]) {
      const html = pill(rows);
      expect(html).toContain('aria-checked="false"');
      expect(html).not.toContain("atm-vault-pill-scope");
    }
    expect(pill([access("WEB")])).toMatch(/atm-vault-pill-scope">全部<[\s\S]*aria-checked="true"/u);
    const some = [access("WEB", { scope: "SELECTED", itemIds: ["a", "b"] })];
    expect(pill(some)).toContain('atm-vault-pill-scope">2 项<');
    expect(pill(some, "en")).not.toMatch(CJK);
    const whole = [access("WEB", { scope: "SELECTED", itemIds: ["a"], groups: ["服务器"] })];
    expect(pill(whole)).toContain('atm-vault-pill-scope">1 组 + 1 项<');
  });

  it("密钥库页列出全部活动项目，开着的在前；归档的只在还开着时列", () => {
    const panel = (rows: VaultProjectAccess[]) =>
      [
        ...render(createElement(VaultAccessPanel, { client, notify }), { access: rows }).matchAll(
          /data-vault-project="(\w+)"[\s\S]*?aria-checked="(\w+)"/gu,
        ),
      ].map((m) => `${m[1]} ${m[2]}`);
    expect(panel([access("WEB")])).toEqual(["WEB true", "ATM false"]);
    expect(panel([access("OLD")])).toEqual(["OLD true", "ATM false", "WEB false"]);
    expect(panel([access("OLD", { enabled: false })])).toEqual(["ATM false", "WEB false"]);
  });

  it("范围弹窗记得上次的选择；删掉的、不是文本的不算数；一个都没选时不能授权", () => {
    const modal = (current?: VaultProjectAccess, lang?: "en", loaded = true) =>
      render(
        createElement(VaultScopeModal, {
          client,
          project: WEB,
          current,
          pending: false,
          error: null,
          close: vi.fn(),
          onSave: vi.fn(),
        }),
        {
          ...(loaded
            ? {
                items: [
                  item("A", { group: "服务器" }),
                  item("B", { group: "服务器" }),
                  item("bin", { binary: true }),
                ],
              }
            : {}),
          ...(lang ? { lang } : {}),
        },
      );
    // 还没读到有哪些密钥时不说「0 项」，也不能授权（评审 r1 R1-4）。
    const loading = modal(undefined, undefined, false);
    expect(loading).not.toMatch(/现有的/u);
    expect(loading).toMatch(/<button[^>]*primary"[^>]*disabled=""[^>]*>授权</u);
    expect(modal()).toMatch(/aria-checked="true"[^>]*>全部</u);
    expect(modal()).toContain("现有的 2 项");
    const picked = modal(access("WEB", { scope: "SELECTED", itemIds: ["id-A", "gone", "id-bin"] }));
    expect(picked).toContain("已选 1 项");
    expect(picked).toContain(">1/2<");
    expect(picked).not.toContain(">bin<");
    expect(picked).toMatch(/<button[^>]*primary"[^>]*>保存</u);
    expect(picked).not.toContain("包括以后进组的");
    // 勾了整组：组里的都算选中，写明之后进组的也在内；现在空着的分组也看得见、取消得了。
    const whole = modal(access("WEB", { scope: "SELECTED", groups: ["服务器", "空的"] }));
    expect(whole).toContain("已选 2 项");
    expect(whole).toContain(">2/2<");
    expect(whole).toContain('aria-label="整组：空的"');
    expect(whole.match(/包括以后进组的/gu)).toHaveLength(2);
    expect(whole).toMatch(/<button[^>]*primary"[^>]*>保存</u);
    const none = modal(access("WEB", { enabled: false, scope: "SELECTED", itemIds: ["gone"] }));
    expect(none).toMatch(/<button[^>]*primary"[^>]*disabled=""[^>]*>授权</u);
    expect(modal(access("WEB"), "en")).not.toMatch(CJK);
  });

  it("改动套在服务端当时的选择上：没动过的原样留着，看不到的分组不提交", () => {
    const items = [item("A", { group: "g" }), item("B", { group: "g" }), item("C")];
    const saved = { groups: ["g"], itemIds: ["id-C", "id-A", "gone"] };
    const none = { groups: new Map<string, boolean>(), items: new Map<string, boolean>() };
    // 单独勾过的 A 后来进了已授权的分组：保存别的改动不会丢掉它（评审 r1 R1-1）。
    expect(applyVaultChoice(saved, none, items)).toEqual({
      groups: ["g"],
      itemIds: ["id-A", "id-C"],
    });
    const apart = {
      groups: new Map([["g", false]]),
      items: new Map([
        ["id-A", false],
        ["id-B", true],
      ]),
    };
    expect(applyVaultChoice(saved, apart, items)).toEqual({
      groups: [],
      itemIds: ["id-B", "id-C"],
    });
    const whole = { ...none, groups: new Map([["g", true]]) };
    expect(applyVaultChoice(undefined, whole, items)).toEqual({ groups: ["g"], itemIds: [] });
    // 新勾的分组在编辑途中空了：不提交；原来就授权的空分组留着（评审 r1 R1-2）。
    expect(applyVaultChoice({ groups: ["空的"], itemIds: [] }, whole, [])).toEqual({
      groups: ["空的"],
      itemIds: [],
    });
  });
});
