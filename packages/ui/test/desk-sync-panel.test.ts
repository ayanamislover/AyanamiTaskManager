import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, DeskRound, DeskStatus } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { DeskSyncPanel, SkippedNote } from "../src/features/desk-sync-panel.js";
import {
  deskCloudNearFull,
  deskLamp,
  deskLeftBefore,
  deskPending,
  deskRoundLabel,
  deskRoundProblem,
} from "../src/features/desk-sync-support.js";
import { copyToClipboard } from "../src/features/mobile-sync-support.js";
import type { DesktopBridge } from "../src/contracts.js";
import { i18nFor, LanguageProvider, type LanguageState } from "../src/i18n/index.js";
import { CJK } from "./i18n-guard.js";

const zh = i18nFor("zh-CN");
const en = i18nFor("en");
const source = readFileSync(
  join(process.cwd(), "packages", "ui", "src", "features", "desk-sync-panel.tsx"),
  "utf8",
);
const client = { getDeskStatus: vi.fn() } as unknown as AyanamiClient;

const okRound: DeskRound = {
  ok: true,
  uploaded: 3,
  received: 5,
  applied: 5,
  staged: 0,
  failed: 0,
  paused: false,
};

function deskStatus(overrides: Partial<DeskStatus> = {}): DeskStatus {
  return {
    enabled: false,
    problem: null,
    name: "Study-PC",
    relayReady: false,
    spaceId: null,
    site: null,
    state: null,
    projects: [],
    pendingUpload: 0,
    staged: 0,
    paused: false,
    polling: false,
    last: null,
    lastAt: null,
    ...overrides,
  };
}

const enabled = (overrides: Partial<DeskStatus> = {}) =>
  deskStatus({
    enabled: true,
    relayReady: true,
    spaceId: "0123456789abcdef01234567",
    site: 1,
    state: "ACTIVE",
    projects: [
      { code: "ATM", state: "ACTIVE" },
      { code: "OLD", state: "DETACHED" },
      { code: "", state: "ACTIVE" },
    ],
    pendingUpload: 2,
    staged: 1,
    polling: true,
    last: okRound,
    lastAt: new Date().toISOString(),
    ...overrides,
  });

function render(status: DeskStatus, lang: "zh-CN" | "en" = "zh-CN"): string {
  const queryClient = new QueryClient();
  queryClient.setQueryData(["desk-status"], status);
  const language: LanguageState = { preference: lang, resolved: lang, source: "preference" };
  const element: ReactElement = createElement(DeskSyncPanel, { client, notify: vi.fn() });
  return renderToStaticMarkup(
    createElement(
      LanguageProvider,
      { bridge: { language } },
      createElement(QueryClientProvider, { client: queryClient }, element),
    ),
  );
}

const buttons = (markup: string) =>
  [...markup.matchAll(/<button[^>]*>([^<]*)<\/button>/gu)].map((m) => m[1]);

describe("多台电脑面板", () => {
  it("未开启、手机同步没存中继：开启按钮不可点并给出原因；加入有配对码输入框；灯是空心的未开启", () => {
    const markup = render(deskStatus());
    expect(markup).toContain('class="atm-panel atm-settings-desk"');
    expect(markup).toMatch(/data-state="off"[^>]*>未开启</u);
    expect(markup).toContain("先在「手机同步」里保存中继地址和 token");
    expect(markup).toMatch(
      /<button class="atm-button primary" type="button" disabled="">开启同步<\/button>/u,
    );
    expect(markup).toContain('<label for="desk-pairing-code">配对码</label>');
    expect(markup).toMatch(/<button class="atm-button" type="submit">加入<\/button>/u);
    // 补充说明在 info 图标的悬停提示里，不是常驻段落。
    expect(markup).toContain(`title="${zh.t.deskSync.setup.joinTip}"`);
    expect(markup).not.toContain(`>${zh.t.deskSync.setup.joinTip}<`);
    expect(markup).not.toMatch(/<select(?:\s|>)/u);
    // 配对码是秘密：还没点之前屏幕上没有。
    expect(markup).not.toContain("atm-desk-pairing");
  });

  it("未开启、中继已就绪：开启按钮可点，不再提示去手机同步", () => {
    const markup = render(deskStatus({ relayReady: true }));
    expect(markup).toMatch(/<button class="atm-button primary" type="button">开启同步<\/button>/u);
    expect(markup).not.toContain("先在「手机同步」里保存");
  });

  it("退出过：说明暂时不能重新加入，开启与加入都不可点", () => {
    const markup = render(deskStatus({ state: "PAUSED", relayReady: true }));
    expect(markup).toContain("这台电脑退出过同步，暂时不能重新加入");
    expect(markup).toMatch(/disabled="">开启同步</u);
    expect(markup).toMatch(/disabled="">加入</u);
  });

  it("已开启：本机、最近同步、结果、等待中的修改，三个操作，同步中的项目只列 ACTIVE 的", () => {
    const markup = render(enabled());
    expect(markup).toMatch(/data-state="ok"[^>]*>正常</u);
    expect(markup).toContain('<dt>本机</dt><dd title="1 号机">Study-PC</dd>');
    expect(markup).toContain("<dd>刚刚</dd>");
    expect(markup).toContain("<dd>成功 · 上传 3 · 收到 5</dd>");
    expect(markup).toMatch(/等待中的修改<span class="atm-info-tip"[^>]*title="[^"]*编号[^"]*"/u);
    expect(markup).toContain("<dd>3</dd>");
    expect(buttons(markup)).toEqual(["获取配对码", "退出同步", "立即同步"]);
    expect(markup).toContain('<div class="atm-row-title">ATM</div>');
    expect(markup).not.toContain(">OLD<");
    expect(markup).toMatch(/<h3>同步中的项目<\/h3><span class="atm-badge">1<\/span>/u);
  });

  it("出站整体暂停：警示色的灯，一句说明带 info 提示，「继续同步」按钮", () => {
    const markup = render(enabled({ paused: true }));
    expect(markup).toMatch(/data-state="paused"[^>]*>已暂停</u);
    expect(markup).toContain("检测到库被外部修改，已暂停上传");
    expect(markup).toContain(`title="${zh.t.deskSync.pausedTip}"`);
    expect(buttons(markup)[0]).toBe("继续同步");
  });

  it("凭据缺失：明确提示，只给「退出同步」，不显示开启与加入", () => {
    const markup = render(
      deskStatus({
        state: "ACTIVE",
        problem: { code: "DESK_CREDENTIALS_MISSING", message: "服务端原话" },
      }),
    );
    expect(markup).toMatch(/data-state="error"[^>]*>出错</u);
    expect(markup).toContain("找不到同步密钥");
    expect(buttons(markup)).toEqual(["退出同步"]);
    expect(markup).not.toContain("desk-pairing-code");
  });

  it("云端已满：专门的提示，不再重复成「最近一次同步失败」；其它失败按码出文字", () => {
    const full = render(
      enabled({ last: { ok: false, code: "DESK_QUOTA_FULL", error: "云端存储已满……" } }),
    );
    expect(full).toContain("云端存储已满，本机的修改暂时传不上去");
    expect(full).not.toContain("最近一次同步失败");
    expect(full).toMatch(/data-state="error"/u);
    const relay = enabled({ last: { ok: false, code: "DESK_RELAY_FAILED", error: "中继限流" } });
    expect(deskRoundProblem(relay.last, zh)).toBe("最近一次同步失败：中继限流");
    expect(deskRoundProblem(relay.last, en)).toBe(
      "The last sync failed: The relay couldn't be reached or refused the request. Try again later.",
    );
  });

  it("云端用量到上限的 80%：一句提示，说明放进 info 提示；没到、没给上限、旧宿主都不提示", () => {
    const cloud = (documents: number, maxDocuments: number | null, bytes = 0, maxBytes = null) => ({
      cloud: { documents, bytes, maxDocuments, maxBytes },
    });
    expect(deskCloudNearFull(cloud(3999, 5000))).toBeNull();
    expect(deskCloudNearFull(cloud(4000, 5000))).toBe(0.8);
    expect(deskCloudNearFull(cloud(9_000_000, null))).toBeNull();
    expect(
      deskCloudNearFull({ cloud: { documents: 1, bytes: 90, maxDocuments: 5000, maxBytes: 100 } }),
    ).toBe(0.9);
    expect(deskCloudNearFull({ cloud: null })).toBeNull();
    expect(deskCloudNearFull({})).toBeNull();
    const near = render(enabled(cloud(4600, 5000)));
    expect(near).toContain("云端存储已用 92%，快到中继的上限了");
    expect(near).toContain("ATM_RELAY_MAX_DOCUMENTS");
    expect(render(enabled(cloud(100, 5000)))).not.toContain("云端存储已用");
    // 已经满了：只显示「已满」那一句。
    const full = render(
      enabled({ ...cloud(5000, 5000), last: { ok: false, code: "DESK_QUOTA_FULL", error: "满" } }),
    );
    expect(full).toContain("云端存储已满");
    expect(full).not.toContain("云端存储已用");
    // 用量到了上限、上一轮却是成功的（还没新建文档撞上 507）：说已满，不说「快到」（评审 sync-tail R2-4）。
    const atLimit = render(enabled({ ...cloud(5000, 5000), last: okRound }));
    expect(atLimit).toContain("云端存储已满：已到中继的上限");
    expect(atLimit).not.toContain("快到中继的上限");
    expect(render(enabled(cloud(5000, 5000)), "en")).toContain(
      "Cloud storage is full: it has reached",
    );
  });

  it("加入结果里只留在本机的项目：一句话加列表，知识库用叫法，原因按码翻译", () => {
    const markup = renderToStaticMarkup(
      createElement(SkippedNote, {
        i18n: zh,
        skipped: [
          { code: "PB", reason: "SAME_ID_LOCAL" },
          { code: "", reason: "KB_NOT_EMPTY" },
        ],
      }),
    );
    expect(markup).toContain("这些只保留在本机，没有加入同步：");
    expect(markup).toContain("<li><strong>PB</strong> · 本机已有同一个项目</li>");
    expect(markup).toContain("<li><strong>知识库</strong> · 本机知识库已有内容</li>");
  });

  it("英文：每种状态渲染出来都没有中文", () => {
    for (const status of [
      deskStatus(),
      deskStatus({ state: "PAUSED" }),
      enabled({ paused: true }),
      enabled({ cloud: { documents: 4500, bytes: 0, maxDocuments: 5000, maxBytes: null } }),
      enabled({ last: { ok: false, code: "DESK_QUOTA_FULL", error: "满了" } }),
      deskStatus({ state: "ACTIVE", problem: { code: "DESK_CREDENTIALS_MISSING", message: "缺" } }),
    ]) {
      const markup = render(status, "en");
      expect(markup.match(new RegExp(CJK.source, "gu")) ?? []).toEqual([]);
    }
    expect(render(enabled(), "en")).toContain(">Multiple computers<");
  });

  it("配对码只活在面板自己的 state 里：不经 react-query 的 mutation、不写日志", () => {
    expect(source).not.toMatch(/useMutation\(|console\./u);
    expect(source).toContain("PAIRING_VISIBLE_MS");
    expect(source).toMatch(/client\.enableDesk\(\)/u);
    expect(source).toMatch(/client\.createDeskPairing\(\)/u);
  });
});

describe("多台电脑的纯逻辑", () => {
  it("状态灯：问题 > 未开启 > 暂停 > 还没同步过 > 最近一轮的结果", () => {
    expect(deskLamp(enabled({ problem: { code: "X", message: "" } }), zh).state).toBe("error");
    expect(deskLamp(deskStatus(), zh).state).toBe("off");
    expect(deskLamp(enabled({ paused: true }), zh).state).toBe("paused");
    expect(deskLamp(enabled({ last: null }), zh).state).toBe("connecting");
    expect(deskLamp(enabled(), zh).state).toBe("ok");
    expect(deskLamp(enabled({ last: { ok: false, code: "X", error: "" } }), zh).state).toBe(
      "error",
    );
  });

  it("等待中的修改是待上传加暂存；结果一行；退出过的判断", () => {
    expect(deskPending({ pendingUpload: 2, staged: 4 })).toBe(6);
    expect(deskRoundLabel(null, zh)).toBe("还没有同步过");
    expect(deskRoundLabel(okRound, en)).toBe("OK · 3 up · 5 down");
    expect(deskLeftBefore({ enabled: false, state: "PAUSED" })).toBe(true);
    expect(deskLeftBefore({ enabled: false, state: null })).toBe(false);
    expect(deskLeftBefore({ enabled: true, state: "ACTIVE" })).toBe(false);
  });
});

describe("复制配对码（评审 R1-6）", () => {
  it("宿主回 false（剪贴板被占用）当成失败，调用方给出复制失败而不是已复制", async () => {
    const refused = { copyText: vi.fn().mockResolvedValue(false) } as unknown as DesktopBridge;
    const error = await copyToClipboard(refused, "atmd1:x").then(
      () => null,
      (caught: unknown) => caught,
    );
    expect(error).not.toBeNull();
    expect(zh.errorText(error)).toBe(zh.t.errors.override.ATM_BRIDGE_FAILED);
    const ok = { copyText: vi.fn().mockResolvedValue(true) } as unknown as DesktopBridge;
    await expect(copyToClipboard(ok, "atmd1:x")).resolves.toBeUndefined();
  });

  it("面板在复制失败时走 copyFailed，不提示已复制", () => {
    const copyBlock = /const copy = async[\s\S]*?\n {2}\};/u.exec(source)?.[0] ?? "";
    expect(copyBlock).toMatch(
      /try \{\s*await copyToClipboard\(desktop, code\);\s*notify\(t\.pairing\.copied\);/u,
    );
    expect(copyBlock).toContain("notify(t.copyFailed(i18n.errorText(error)))");
  });
});
