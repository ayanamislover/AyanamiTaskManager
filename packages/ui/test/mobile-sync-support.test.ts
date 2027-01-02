import { describe, expect, it } from "vitest";
import type { DispatchRunView } from "@ayanami-task/client";
import {
  claudeReadiness,
  DEVICE_ONLINE_WINDOW_MS,
  describeRelayTest,
  deviceKindLabel,
  deviceOnline,
  DISPATCH_ACTIVE_REFRESH_MS,
  dispatchFailureReason,
  dispatchLedgerNotice,
  dispatchRefetchInterval,
  dispatchRunError,
  featureAbsent,
  featureUnavailable,
  formatCountdown,
  formatLatency,
  latestRunFor,
  modelInput,
  PERMISSION_MODES,
  pollingLabel,
  problemText,
  relativeTime,
  relayUrlProblem,
  runWindow,
  shortSessionId,
  syncConfigPatch,
  syncDraftProblem,
  syncLamp,
  taskAcceptsDispatch,
} from "../src/features/mobile-sync-support.js";
import { i18nFor } from "../src/i18n/index.js";
import { ATM_QUERY_REFRESH_INTERVAL_MS } from "../src/query-policy.js";

// 这些纯函数显式接收语言（ADR-018 第 1 节）；既有用例钉中文，英文另见文末。
const zh = i18nFor("zh-CN");
const en = i18nFor("en");

const NOW = Date.parse("2026-09-30T12:00:00.000Z");
const ago = (ms: number) => new Date(NOW - ms).toISOString();

function run(overrides: Partial<DispatchRunView>): DispatchRunView {
  return {
    run: "r1",
    project: "ATM",
    key: "ATM-T-1",
    title: "任务",
    origin: "desktop",
    state: "succeeded",
    sessionId: "0f5e7c1a-1111-2222-3333-444455556666",
    createdAt: ago(60_000),
    ...overrides,
  };
}

describe("同步状态灯", () => {
  it("未启用、连接中、正常、出错各有中文说法，出错带原因", () => {
    expect(syncLamp({ enabled: false, state: "online", lastError: null }, zh)).toMatchObject({
      state: "off",
      label: "未启用",
    });
    expect(syncLamp({ enabled: true, state: "connecting", lastError: null }, zh).label).toBe(
      "连接中",
    );
    expect(syncLamp({ enabled: true, state: "online", lastError: null }, zh)).toMatchObject({
      state: "ok",
      label: "正常",
      reason: null,
    });
    expect(
      syncLamp({ enabled: true, state: "error", lastError: "中继拒绝了 token" }, zh),
    ).toMatchObject({ state: "error", label: "出错", reason: "中继拒绝了 token" });
    expect(syncLamp({ enabled: true, state: "error", lastError: null }, zh).reason).toBe(
      "原因未知",
    );
  });

  it("宿主没有这项功能（404）和读失败分开处理", () => {
    expect(featureUnavailable({ status: 404, message: "当前 ATM 宿主没有启用 Claude 派单" })).toBe(
      true,
    );
    expect(featureUnavailable({ status: 500 })).toBe(false);
    expect(featureUnavailable(new Error("断网"))).toBe(false);
    expect(featureUnavailable(null)).toBe(false);
  });

  it("宿主压根不带的（NOT_ENABLED）整块不画；起不来、正在退出也是 404，照旧要说一声", () => {
    expect(featureAbsent({ status: 404, reason: "NOT_ENABLED" })).toBe(true);
    expect(featureAbsent({ status: 404, reason: "START_FAILED" })).toBe(false);
    expect(featureAbsent({ status: 404, reason: null })).toBe(false);
    expect(featureAbsent({ status: 500, reason: "NOT_ENABLED" })).toBe(false);
    expect(featureAbsent(null)).toBe(false);
  });

  it("错误可能是一句话，也可能是 {code, message}", () => {
    expect(problemText("断网", zh)).toBe("断网");
    expect(problemText({ code: "UNAUTHORIZED", message: "token 无效" }, zh)).toBe("token 无效");
    expect(problemText(null, zh)).toBeNull();
    expect(problemText("", zh)).toBeNull();
  });
});

describe("测试连接与状态文案", () => {
  it("延迟、长轮询与服务身份拼成一行", () => {
    expect(formatLatency(42.4, zh.t)).toBe("42 ms");
    expect(formatLatency(1530, zh.t)).toBe("1.5 s");
    expect(formatLatency(null, zh.t)).toBe("未知");
    expect(
      describeRelayTest(
        {
          ok: true,
          latencyMs: 42,
          longPoll: true,
          server: { name: "atm-relay", version: "1.0.0" },
        },
        zh,
      ),
    ).toBe("连接正常 · 延迟 42 ms · 支持长轮询 · atm-relay 1.0.0");
    expect(describeRelayTest({ ok: true, latencyMs: 80, longPoll: false }, zh)).toBe(
      "连接正常 · 延迟 80 ms · 不支持长轮询，将每 4 秒轮询一次",
    );
    expect(
      describeRelayTest(
        {
          ok: false,
          latencyMs: null,
          longPoll: false,
          error: { code: "UNAUTHORIZED", message: "中继拒绝了 token" },
        },
        zh,
      ),
    ).toBe("连接失败：中继拒绝了 token");
  });

  it("轮询方式、相对时间与设备类型", () => {
    expect(pollingLabel(null, zh.t)).toBe("尚未连上");
    expect(pollingLabel(true, zh.t)).toContain("长轮询");
    expect(pollingLabel(false, zh.t)).toContain("每 4 秒");
    expect(relativeTime(null, zh, NOW)).toBe("从未");
    expect(relativeTime(ago(10_000), zh, NOW)).toBe("刚刚");
    expect(relativeTime(ago(5 * 60_000), zh, NOW)).toBe("5 分钟前");
    expect(relativeTime(ago(3 * 3_600_000), zh, NOW)).toBe("3 小时前");
    expect(deviceKindLabel("android", zh.t)).toBe("Android 手机");
    expect(deviceKindLabel("toaster", zh.t)).toBe("其他设备");
  });

  it("设备在线：状态为 online 且 7 分钟内写过", () => {
    expect(deviceOnline({ state: "online", at: ago(60_000) }, NOW)).toBe(true);
    expect(deviceOnline({ state: "online", at: ago(DEVICE_ONLINE_WINDOW_MS + 1) }, NOW)).toBe(
      false,
    );
    expect(deviceOnline({ state: "offline", at: ago(1000) }, NOW)).toBe(false);
  });
});

describe("中继表单校验", () => {
  const draft = {
    relayUrl: "https://relay.example.com",
    appId: "atm",
    token: "secret",
    deviceName: "书房电脑",
  };

  it("中继地址必须 https，只有本机回环可以用 http", () => {
    expect(relayUrlProblem("https://relay.example.com", zh.t)).toBeNull();
    expect(relayUrlProblem("http://127.0.0.1:8790", zh.t)).toBeNull();
    expect(relayUrlProblem("http://localhost:8790", zh.t)).toBeNull();
    expect(relayUrlProblem("http://192.168.1.5:8790", zh.t)).toContain("https://");
    expect(relayUrlProblem("relay.example.com", zh.t)).toBe("中继地址不是有效的网址");
    expect(relayUrlProblem(" ", zh.t)).toBe("请填写中继地址");
  });

  it("token 已保存时可留空；测试连接不要求本机名称", () => {
    expect(syncDraftProblem(draft, false, zh.t)).toBeNull();
    expect(syncDraftProblem({ ...draft, token: "" }, false, zh.t)).toBe("请填写中继 token");
    expect(syncDraftProblem({ ...draft, token: "" }, true, zh.t)).toBeNull();
    expect(syncDraftProblem({ ...draft, appId: "ATM!" }, true, zh.t)).toContain("应用 ID");
    expect(syncDraftProblem({ ...draft, deviceName: " " }, true, zh.t)).toBe("请填写本机名称");
    expect(syncDraftProblem({ ...draft, deviceName: " " }, true, zh.t, true)).toBeNull();
  });

  it("留空的 token 不发出去（空串会被服务端当成清除）", () => {
    expect(syncConfigPatch({ ...draft, token: "  " }, true)).toEqual({
      relayUrl: "https://relay.example.com",
      appId: "atm",
      deviceName: "书房电脑",
      enabled: true,
    });
    expect(syncConfigPatch({ ...draft, token: " new " })).toMatchObject({ token: "new" });
    expect(syncConfigPatch(draft)).not.toHaveProperty("enabled");
  });
});

describe("派单", () => {
  it("请求账本提示：读不出来、丢过数据各一句；正常或旧版宿主没给字段时不提示", () => {
    expect(dispatchLedgerNotice(undefined, zh)).toBeNull();
    expect(
      dispatchLedgerNotice({ lostBefore: null, lostUntil: null, unavailable: false }, zh),
    ).toBeNull();
    const unreadable = dispatchLedgerNotice(
      { lostBefore: null, lostUntil: null, unavailable: true },
      zh,
    );
    expect(unreadable).toContain("暂时读不出来");
    expect(unreadable).toContain("在电脑上直接派单不受影响");
    const lost = dispatchLedgerNotice(
      { lostBefore: ago(0), lostUntil: ago(-9 * 86_400_000), unavailable: false },
      zh,
    )!;
    expect(lost).toContain("派单记录损坏过");
    expect(lost).toContain("及之前从手机发出");
    expect(lost).toContain("在手机上重新「交给 Claude」即可");
    expect(lost).toContain("自动消失");
    // 时间按界面统一格式显示，不把 ISO 原文甩给用户。
    expect(lost).not.toContain("T12:00:00.000Z");
  });

  it.each(["READY", "BACKLOG", "IN_PROGRESS"])(
    "%s：没人领着就能交给 Claude，有有效领取、归别的电脑的不行",
    (status) => {
      expect(taskAcceptsDispatch({ status }, NOW)).toBe(true);
      expect(taskAcceptsDispatch({ status, claimedBySessionId: null }, NOW)).toBe(true);
      const claimed = { status, claimedBySessionId: "s1" };
      expect(taskAcceptsDispatch({ ...claimed, claimLeaseUntil: ago(-60_000) }, NOW)).toBe(false);
      expect(taskAcceptsDispatch(claimed, NOW)).toBe(false);
      // 租约已过期的领取不算有效领取；进行中的例外，那个会话可能还在写代码。
      expect(taskAcceptsDispatch({ ...claimed, claimLeaseUntil: ago(60_000) }, NOW)).toBe(
        status !== "IN_PROGRESS",
      );
      // 归别的电脑的，服务端不派；第一台电脑的机器号是 0。
      const on = (here: boolean) => ({ status, assignedTo: { site: 0, name: "Mac mini", here } });
      expect(taskAcceptsDispatch(on(false), NOW)).toBe(false);
      expect(taskAcceptsDispatch(on(true), NOW)).toBe(true);
    },
  );

  it("在等人、在验证、已结束的任务不能交给 Claude", () => {
    for (const status of [
      "CLAIMED",
      "BLOCKED",
      "WAITING_USER",
      "WAITING_AGENT",
      "VERIFYING",
      "DONE",
      "CANCELLED",
    ]) {
      expect(taskAcceptsDispatch({ status }, NOW), status).toBe(false);
    }
  });

  it("同一任务取最近一次派单；运行中才加快刷新", () => {
    const runs = [
      run({ run: "old", createdAt: ago(3_600_000), state: "failed" }),
      run({ run: "new", createdAt: ago(60_000), state: "running" }),
      run({ run: "other", key: "ATM-T-2", createdAt: ago(1000) }),
    ];
    expect(latestRunFor(runs, "ATM", "ATM-T-1")?.run).toBe("new");
    expect(latestRunFor(runs, "ATM", "ATM-T-9")).toBeNull();
    expect(dispatchRefetchInterval({ runs })).toBe(DISPATCH_ACTIVE_REFRESH_MS);
    expect(dispatchRefetchInterval({ runs: [run({ state: "succeeded" })] })).toBe(
      ATM_QUERY_REFRESH_INTERVAL_MS,
    );
    expect(dispatchRefetchInterval(undefined)).toBe(ATM_QUERY_REFRESH_INTERVAL_MS);
  });

  it("Claude Code 一行：没找到、未登录、查不出、已登录四种说法", () => {
    // 路径用正斜杠写，compactPath 统一换成反斜杠并只留最后两段。
    const base = { found: true, path: "C:/Users/me/.local/bin/claude.exe", version: "2.1.93" };
    const shortPath = String.raw`…\bin\claude.exe`;
    expect(claudeReadiness({ found: false, path: null, loggedIn: null }, zh)).toMatchObject({
      tone: "warning",
      label: "未找到",
      needsLogin: false,
    });
    expect(claudeReadiness({ ...base, loggedIn: false }, zh)).toEqual({
      tone: "warning",
      label: "未登录",
      detail: `${shortPath} · 2.1.93`,
      needsLogin: true,
    });
    // null 与旧版 daemon 缺字段一样：不下结论。
    for (const claude of [{ ...base, loggedIn: null }, base]) {
      expect(claudeReadiness(claude, zh)).toEqual({
        tone: "success",
        label: "已找到 · 2.1.93",
        detail: shortPath,
        needsLogin: false,
      });
    }
    expect(claudeReadiness({ ...base, loggedIn: true, authMethod: "claude.ai" }, zh).detail).toBe(
      `${shortPath} · 已登录（claude.ai）`,
    );
  });

  it("只有失败的派单带原因，空白原因不算", () => {
    expect(dispatchFailureReason({ state: "failed", error: " 登录过期 " }, zh)).toBe("登录过期");
    expect(dispatchFailureReason({ state: "failed", error: "  " }, zh)).toBeNull();
    expect(dispatchFailureReason({ state: "failed" }, zh)).toBeNull();
    expect(dispatchFailureReason({ state: "cancelled", error: "用户结束" }, zh)).toBeNull();
  });

  it("模型名留空跟随默认，非法字符拒绝；权限模式里只有 bypass 标成有风险", () => {
    expect(modelInput("  ", zh.t)).toEqual({ model: null, problem: null });
    expect(modelInput(" claude-opus-5-5 ", zh.t)).toEqual({
      model: "claude-opus-5-5",
      problem: null,
    });
    expect(modelInput("opus; rm -rf", zh.t).problem).toContain("模型名");
    expect(PERMISSION_MODES.map((mode) => mode.value)).toEqual([
      "auto",
      "acceptEdits",
      "bypassPermissions",
      "plan",
    ]);
    expect(PERMISSION_MODES.filter((mode) => mode.risky).map((mode) => mode.value)).toEqual([
      "bypassPermissions",
    ]);
    expect(zh.t.dispatch.permission[PERMISSION_MODES[0]!.value].label).toContain("推荐");
  });

  it("会话 ID、倒计时与起止时间", () => {
    expect(shortSessionId("0f5e7c1a-1111-2222")).toBe("0f5e7c1a…");
    expect(shortSessionId("abc")).toBe("abc");
    expect(formatCountdown(120_000)).toBe("2:00");
    expect(formatCountdown(61_001)).toBe("1:02");
    expect(formatCountdown(-5)).toBe("0:00");
    expect(runWindow({ createdAt: ago(0) }, zh)).toMatch(/^提交 /u);
    expect(runWindow({ createdAt: ago(0), startedAt: ago(0), endedAt: ago(0) }, zh)).toMatch(
      /^开始 .+ · 结束 /u,
    );
  });
});

describe("English", () => {
  it("lamp, relay test, polling and relative time come from the English catalog", () => {
    expect(syncLamp({ enabled: true, state: "online", lastError: null }, en).label).toBe(
      "Connected",
    );
    // 带码的原因按码出英文；只有一句话、没有码的原因是诊断原话，标出来交给界面放进详情区。
    expect(
      syncLamp(
        {
          enabled: true,
          state: "error",
          lastError: { code: "NETWORK_ERROR", message: "断网" } as never,
        },
        en,
      ),
    ).toMatchObject({ state: "error", label: "Error", diagnostic: false });
    expect(syncLamp({ enabled: true, state: "error", lastError: "io: reset" }, en)).toMatchObject({
      reason: "io: reset",
      diagnostic: true,
    });
    expect(describeRelayTest({ ok: true, latencyMs: 80, longPoll: false }, en)).toBe(
      "Connected · Latency 80 ms · No long polling; will poll every 4 seconds",
    );
    expect(pollingLabel(null, en.t)).toBe("Not connected yet");
    expect(relativeTime(ago(60_000), en, NOW)).toBe("1 minute ago");
    expect(relativeTime(ago(5 * 60_000), en, NOW)).toBe("5 minutes ago");
    expect(deviceKindLabel("toaster", en.t)).toBe("Other device");
    expect(relayUrlProblem(" ", en.t)).toBe("Enter the relay address");
    expect(modelInput("opus; rm -rf", en.t).problem).toContain("model name");
    expect(runWindow({ createdAt: ago(0) }, en)).toMatch(/^Submitted /u);
  });

  it("dispatch run reasons go by errorCode in English and keep the raw text elsewhere", () => {
    const launch = { error: "启动失败：spawn ENOENT", errorCode: "LAUNCH_FAILED" };
    expect(dispatchFailureReason({ state: "failed", ...launch }, zh)).toBe(launch.error);
    expect(dispatchFailureReason({ state: "failed", ...launch }, en)).toBe(
      en.t.errors.dispatchRun.LAUNCH_FAILED,
    );
    // 原文比主句多出的诊断尾巴单独给出，界面放进 data-diagnostic 详情区；没有尾巴时不给。
    expect(dispatchRunError(launch, en)).toEqual({
      text: en.t.errors.dispatchRun.LAUNCH_FAILED,
      diagnostic: launch.error,
    });
    expect(dispatchRunError({ error: "用户取消", errorCode: "CANCELLED_BY_USER" }, en)).toEqual({
      text: en.t.errors.dispatchRun.CANCELLED_BY_USER,
      diagnostic: null,
    });
    // 认不出的码与没有码的原因（Claude 自己的 result 文本）照旧显示原文。
    expect(dispatchFailureReason({ state: "failed", error: "Tests failed" }, en)).toBe(
      "Tests failed",
    );
    expect(
      dispatchFailureReason({ state: "failed", error: "x", errorCode: "SOMETHING_NEW" }, en),
    ).toBe("x");
    expect(claudeReadiness({ found: false, path: null, loggedIn: null }, en).label).toBe(
      "Not found",
    );
    expect(
      dispatchLedgerNotice({ lostBefore: null, lostUntil: null, unavailable: true }, en),
    ).toContain("can't be read right now");
  });
});
