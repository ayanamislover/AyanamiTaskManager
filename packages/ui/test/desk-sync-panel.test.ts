import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, DeskRound, DeskStatus } from "@ayanami-task/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SkippedNote } from "../src/features/desk-sync-enabled.js";
import { DeskSyncPanel } from "../src/features/desk-sync-panel.js";
import { DeskHostCode } from "../src/features/desk-sync-setup.js";
import {
  DESK_PEER_AWAY_MS,
  deskCloudNearFull,
  deskDelivery,
  deskLamp,
  deskPeerAway,
  deskPendingUpload,
  deskRoundLabel,
  deskRoundProblem,
  deskSkipped,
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
const onMac = () =>
  vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)" });
afterEach(() => vi.unstubAllGlobals());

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
    link: null,
    hosting: false,
    addresses: [],
    port: 8790,
    address: null,
    peers: [],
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

const seen = (ago = 0) => new Date(Date.now() - ago).toISOString();
const OFFLINE: DeskRound = { ok: false, code: "DESK_HOST_OFFLINE", error: "连不上主机" };

/** 经自建中继开着同步。 */
const enabled = (overrides: Partial<DeskStatus> = {}) =>
  deskStatus({
    enabled: true,
    link: "relay",
    peers: [{ site: 2, name: "Laptop", lastSeen: null }],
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

/** 局域网直连：这台是 Windows，主机是 0 号机。 */
const connected = (overrides: Partial<DeskStatus> = {}) =>
  enabled({
    link: "lan",
    address: "mac-mini.local",
    peers: [{ site: 0, name: "Mac mini", lastSeen: seen() }],
    pendingUpload: 0,
    staged: 0,
    ...overrides,
  });

/** 局域网直连：这台是主机。 */
const hosting = (overrides: Partial<DeskStatus> = {}) =>
  connected({
    hosting: true,
    site: 0,
    address: null,
    addresses: ["Mac-mini.local", "192.168.1.20"],
    peers: [{ site: 1, name: "Study-PC", lastSeen: seen() }],
    ...overrides,
  });

/** `failed`：手上有一份状态，之后再读没读到。 */
function render(status: DeskStatus, lang: "zh-CN" | "en" = "zh-CN", failed = false): string {
  const queryClient = new QueryClient();
  queryClient.setQueryData(["desk-status"], status);
  if (failed)
    queryClient
      .getQueryCache()
      .find({ queryKey: ["desk-status"] })
      ?.setState({ status: "error", error: new Error("忙") });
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
  it("Windows 未开启：地址和码两格、一个主操作「连接」；自建中继收着，照旧能用", () => {
    const markup = render(deskStatus());
    expect(markup).toContain('class="atm-panel atm-settings-desk"');
    expect(markup).toMatch(/data-state="off"[^>]*>未开启</u);
    expect(markup).toContain('<label for="desk-address">Mac 上显示的地址</label>');
    expect(markup).toContain('<label for="desk-code">Mac 上显示的码</label>');
    expect(markup.match(/class="atm-button primary"/gu)).toHaveLength(1);
    expect(markup).toMatch(/<button class="atm-button primary" type="submit">连接<\/button>/u);
    expect(buttons(markup)).not.toContain(zh.t.deskSync.actions.host);
    // 收着：`<details>` 不带 open。
    const relay = /<details[^>]*>[\s\S]*<\/details>/u.exec(markup)?.[0] ?? "";
    expect(relay).toMatch(/^<details class="[^"]*"><summary>.*?>改用自建中继<\/span><\/summary>/u);
    expect(relay).toContain("先在「手机同步」里保存中继地址和 token");
    expect(relay).toMatch(/disabled="">开启同步<\/button>/u);
    expect(relay).toContain('<label for="desk-pairing-code">配对码</label>');
    expect(relay).toMatch(/<button class="atm-button" type="submit">加入<\/button>/u);
    // 补充说明在 info 图标的悬停提示里，不是常驻段落。
    for (const tip of [zh.t.deskSync.connect.tip, zh.t.deskSync.setup.joinTip]) {
      expect(markup).toContain(`title="${tip}"`);
      expect(markup).not.toContain(`>${tip}<`);
    }
    expect(markup).not.toMatch(/<select(?:\s|>)/u);
    // 码是秘密：还没点之前屏幕上没有。
    expect(markup).not.toContain("atm-desk-pairing");
  });

  it("中继已就绪：开启按钮可点，不再提示去手机同步；退出过的一样能重新开始", () => {
    for (const status of [
      deskStatus({ relayReady: true }),
      deskStatus({ relayReady: true, state: "PAUSED" }),
    ]) {
      const markup = render(status);
      expect(markup).toMatch(/<button class="atm-button" type="button">开启同步<\/button>/u);
      expect(markup).not.toContain("先在「手机同步」里保存");
      expect(markup).toMatch(/type="submit">连接</u);
      expect(markup).toMatch(/type="submit">加入</u);
    }
  });

  it("Mac 未开启：只有「让另一台电脑连到这台」，没有连接表单，也没有自建中继", () => {
    onMac();
    const markup = render(deskStatus({ relayReady: true }));
    expect(buttons(markup)).toEqual(["让另一台电脑连到这台"]);
    expect(markup).toContain(`title="${zh.t.deskSync.host.tip}"`);
    expect(markup).not.toMatch(/desk-address|desk-code|desk-pairing-code|自建中继/u);
  });

  it("主机等人连：灯是安静的等待；地址先写电脑名，IP 排在后面；能停止", () => {
    onMac();
    const markup = render(deskStatus({ hosting: true, addresses: ["Mac-mini.local", "10.0.0.2"] }));
    expect(markup).toMatch(/data-state="connecting"[^>]*>等待连接</u);
    expect(markup).toContain("在另一台电脑的「设置 → 多台电脑」里填地址和码");
    expect(markup).toContain("<code>Mac-mini.local</code>");
    expect(markup).toContain("连不上时改填 10.0.0.2");
    expect(markup).toMatch(/class="atm-button danger"[^>]*>停止</u);
    expect(markup).not.toMatch(/role="alert"/u);
  });

  it("地址和码各有自己的复制按钮；码还没取回来时先只有地址，没有别的地址就不提", () => {
    const details = (code: string | null, addresses = ["mac.local"]) =>
      renderToStaticMarkup(createElement(DeskHostCode, { addresses, code, onCopy: vi.fn() }));
    const markup = details("1WP3P-77WY9-3N2HA-YEWX4");
    expect(markup).toContain("<code>1WP3P-77WY9-3N2HA-YEWX4</code>");
    expect(markup).toContain('aria-label="复制地址"');
    expect(markup).toContain('aria-label="复制码"');
    expect(markup).not.toContain("连不上时改填");
    expect(details(null)).not.toContain("复制码");
  });

  it("连上主机：对方叫什么、地址、什么时候见过；都到了就说可以关机", () => {
    const markup = render(connected());
    expect(markup).toMatch(/data-state="ok"[^>]*>正常</u);
    expect(markup).toMatch(
      /data-tone="success"[^>]*>.*?Mac mini 已收到全部修改，可以关掉这台电脑/u,
    );
    expect(markup).toMatch(/<dt>另一台电脑<\/dt><dd title="Mac mini">Mac mini<\/dd>/u);
    expect(markup).toContain(">局域网 · mac-mini.local</dd>");
    expect(markup).toContain("<dt>上次在线</dt><dd>刚刚</dd>");
    expect(markup).not.toContain("等待中的修改");
    expect(buttons(markup)).toEqual(["修改地址", "退出同步", "立即同步"]);
    const sending = render(connected({ pendingUpload: 3, vault: { items: 1, pending: 1 } }));
    expect(sending).toContain("还有 4 处修改正在传给 Mac mini");
    expect(sending).not.toContain("可以关掉");
  });

  it("最近一次没读到状态：不照旧的那份说能关机、说正常", () => {
    const markup = render(connected(), "zh-CN", true);
    expect(markup).toContain(">Mac mini</dd>");
    expect(markup).not.toMatch(/已收到全部修改|data-state="ok"/u);
  });

  it("对方关机是常态：中性的灯和一句话，不报错；没传完就说还差几处", () => {
    for (const code of ["DESK_HOST_OFFLINE", "DESK_ADDRESS_NOT_FOUND"]) {
      const last: DeskRound = { ok: false, code, error: "原话" };
      const markup = render(connected({ last, pendingUpload: 2 }));
      expect(markup).toMatch(/data-state="away"[^>]*>对方不在线</u);
      expect(markup).toContain("还有 2 处修改没传到 Mac mini，它连上后会自动传");
      expect(markup).not.toMatch(/role="alert"|最近一次同步失败/u);
    }
    // 都传完了再关的：照样可以关这台。之后新建的项目也算在待传数里（native/sync/tests/lan.rs）。
    expect(render(connected({ last: OFFLINE }))).toContain("Mac mini 已收到全部修改");
    // 这次启动后还没见过它：第一次连接可能停在半路，不下「都到了」的结论。
    const never = render(
      connected({ last: OFFLINE, peers: [{ site: 0, name: "Mac mini", lastSeen: null }] }),
    );
    expect(never).toContain("现在连不上 Mac mini");
    expect(never).not.toContain("已收到全部修改");
  });

  it("这台是主机：不回答能不能关，能再看地址和码，没有「修改地址」", () => {
    const markup = render(hosting());
    expect(markup).toContain(">局域网 · 本机是主机</dd>");
    expect(markup).toContain(">Study-PC</dd>");
    expect(markup).not.toMatch(/可以关掉|没传到|正在传/u);
    expect(buttons(markup)).toEqual(["查看地址和码", "退出同步", "立即同步"]);
    const away = render(
      hosting({ peers: [{ site: 1, name: "Study-PC", lastSeen: seen(DESK_PEER_AWAY_MS + 1) }] }),
    );
    expect(away).toMatch(/data-state="away"/u);
    expect(render(hosting({ peers: [] }))).toContain("还没有加入");
  });

  it("经自建中继：最近同步与结果、等待中的修改，三个操作，同步中的项目只列 ACTIVE 的", () => {
    const markup = render(enabled());
    expect(markup).toMatch(/data-state="ok"[^>]*>正常</u);
    expect(markup).toContain('<dt>本机</dt><dd title="1 号机">Study-PC</dd>');
    expect(markup).toContain("<dd>自建中继</dd>");
    expect(markup).toContain('<dt>最近同步</dt><dd title="上传 3 · 收到 5">刚刚</dd>');
    // 经中继只知道传上去了没有，不替另一台说话。
    expect(markup).toContain("还有 2 处修改没传上去");
    expect(render(enabled({ pendingUpload: 0 }))).toContain("全部修改已上传，可以关掉这台电脑");
    expect(markup).toMatch(/等待中的修改<span class="atm-info-tip"[^>]*title="[^"]*编号[^"]*"/u);
    expect(markup).toMatch(/等待中的修改.*?<\/dt><dd>1<\/dd>/u);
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
    expect(markup).not.toMatch(/desk-pairing-code|desk-address/u);
  });

  it("云端已满：专门的提示，不再重复成「最近一次同步失败」；其它失败按码出文字", () => {
    const full = render(
      enabled({ last: { ok: false, code: "DESK_QUOTA_FULL", error: "云端存储已满……" } }),
    );
    expect(full).toContain("云端存储已满，本机的修改暂时传不上去");
    expect(full).not.toContain("最近一次同步失败");
    expect(full).toMatch(/data-state="error"/u);
    // 局域网直连时说的是主机的磁盘，不提中继和云端。
    const lan = render(
      connected({ last: { ok: false, code: "DESK_QUOTA_FULL", error: "主机磁盘满了" } }),
    );
    expect(lan).toContain("最近一次同步失败：主机磁盘满了");
    expect(lan).not.toMatch(/云端|中继/u);
    const relay = enabled({ last: { ok: false, code: "DESK_RELAY_FAILED", error: "中继限流" } });
    expect(deskRoundProblem(relay, zh)).toBe("最近一次同步失败：中继限流");
    expect(deskRoundProblem(relay, en)).toBe(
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
    expect(markup).toContain("这些没有同步，两台各是各的：");
    expect(markup).toContain("<li><strong>PB</strong> · 本机已有同一个项目</li>");
    expect(markup).toContain("<li><strong>知识库</strong> · 本机知识库已有内容</li>");
  });

  it("主机在后台自动加入：没接上的项目照状态说，写明怎么接上；没有就不提", () => {
    const code = [{ code: "RELAY", reason: "SAME_CODE_OTHER_ID" }];
    const markup = render(hosting({ skipped: code }));
    expect(markup).toContain("<strong>RELAY</strong>");
    expect(markup).toContain("这台的不要了就永久删除，会自动接上另一台的");
    for (const none of [hosting(), hosting({ skipped: [] })])
      expect(render(none)).not.toContain("两台各是各的");
    // 加入的回执只在当时说一次：之后处理掉了，照新的状态。
    const joined = [...code, { code: "PB", reason: "SAME_ID_LOCAL" }];
    const codes = (status: DeskStatus) => deskSkipped(status, joined).map((item) => item.code);
    expect(codes(connected({ skipped: code }))).toEqual(["RELAY", "PB"]);
    expect(codes(connected({ skipped: [] }))).toEqual(["PB"]);
  });

  it("英文：每种状态渲染出来都没有中文", () => {
    for (const status of [
      deskStatus(),
      deskStatus({ hosting: true, addresses: ["Mac-mini.local", "10.0.0.2"] }),
      connected(),
      connected({ pendingUpload: 1 }),
      connected({ last: OFFLINE, pendingUpload: 1 }),
      connected({ last: OFFLINE, peers: [] }),
      hosting(),
      hosting({ skipped: [{ code: "RELAY", reason: "SAME_CODE_OTHER_ID" }] }),
      enabled({ paused: true }),
      enabled({ cloud: { documents: 4500, bytes: 0, maxDocuments: 5000, maxBytes: null } }),
      enabled({ last: { ok: false, code: "DESK_QUOTA_FULL", error: "满了" } }),
      deskStatus({ state: "ACTIVE", problem: { code: "DESK_CREDENTIALS_MISSING", message: "缺" } }),
    ]) {
      const markup = render(status, "en");
      expect(markup.match(new RegExp(CJK.source, "gu")) ?? []).toEqual([]);
    }
    expect(render(enabled(), "en")).toContain(">Multiple computers<");
    onMac();
    expect(render(deskStatus(), "en")).toContain(`>${en.t.deskSync.actions.host}<`);
  });

  it("配对码和主机的码只活在面板自己的 state 里：不经 react-query 的 mutation、不写日志", () => {
    expect(source).not.toMatch(/useMutation\(|setQueryData|console\./u);
    expect(source).toMatch(/setHostCode\(\(await client\.hostDesk\(\)\)\.code\)/u);
    expect(source).toMatch(/client\.enableDesk\(\)/u);
    expect(source).toMatch(/client\.createDeskPairing\(\)/u);
  });
});

describe("多台电脑的纯逻辑", () => {
  it("状态灯：问题 > 未开启 > 暂停 > 还没同步过 > 对方在不在 > 最近一轮的结果", () => {
    expect(deskLamp(enabled({ problem: { code: "X", message: "" } }), zh).state).toBe("error");
    expect(deskLamp(deskStatus(), zh).state).toBe("off");
    expect(deskLamp(deskStatus({ hosting: true }), zh).label).toBe("等待连接");
    expect(deskLamp(enabled({ paused: true }), zh).state).toBe("paused");
    expect(deskLamp(enabled({ last: null }), zh).state).toBe("connecting");
    expect(deskLamp(enabled(), zh).state).toBe("ok");
    expect(deskLamp(enabled({ last: { ok: false, code: "X", error: "" } }), zh).state).toBe(
      "error",
    );
  });

  it("对方在不在：连过去的看最近一轮的错误码，主机看多久没见到；经中继的不知道", () => {
    expect(deskPeerAway(connected())).toBe(false);
    expect(deskPeerAway(connected({ last: OFFLINE }))).toBe(true);
    // 别的失败是真的出错：码不对了、存满了，要让人看见。
    const refused = connected({ last: { ok: false, code: "DESK_CODE_INVALID", error: "" } });
    expect(deskPeerAway(refused)).toBe(false);
    expect(deskLamp(refused, zh).state).toBe("error");
    expect(deskPeerAway(enabled({ last: OFFLINE }))).toBe(false);
    const at = (ago: number) => hosting({ peers: [{ site: 1, name: "PC", lastSeen: seen(ago) }] });
    expect(deskPeerAway(at(DESK_PEER_AWAY_MS - 5_000))).toBe(false);
    expect(deskPeerAway(at(DESK_PEER_AWAY_MS + 5_000))).toBe(true);
    expect(deskPeerAway(hosting({ peers: [] }))).toBe(true);
  });

  it("能不能关这台：说不准时不下结论", () => {
    expect(deskDelivery(connected())).toBe("delivered");
    expect(deskDelivery(connected({ pendingUpload: 1 }))).toBe("sending");
    expect(deskDelivery(connected({ last: OFFLINE, pendingUpload: 1 }))).toBe("waiting");
    expect(deskDelivery(connected({ last: OFFLINE, peers: [] }))).toBe("away");
    for (const unsure of [
      deskStatus(),
      connected({ last: null }),
      connected({ paused: true }),
      connected({ problem: { code: "X", message: "" } }),
      connected({ last: { ok: false, code: "DESK_CODE_INVALID", error: "" } }),
      hosting(),
    ]) {
      expect(deskDelivery(unsure)).toBeNull();
    }
  });

  it("没传上去的修改含密钥库待传的条目；结果一行", () => {
    expect(deskPendingUpload({ pendingUpload: 2, vault: { items: 5, pending: 3 } })).toBe(5);
    expect(deskPendingUpload({ pendingUpload: 2, vault: null })).toBe(2);
    expect(deskPendingUpload({ pendingUpload: 2 })).toBe(2);
    expect(deskRoundLabel(null, zh)).toBe("还没有同步过");
    expect(deskRoundLabel(okRound, en)).toBe("3 up · 5 down");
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
      /try \{\s*await copyToClipboard\(desktop, text\);\s*notify\(done\);/u,
    );
    expect(copyBlock).toContain("notify(t.copyFailed(i18n.errorText(error)))");
  });
});
