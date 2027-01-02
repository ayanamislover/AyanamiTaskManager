import type {
  DispatchClaudeStatus,
  DispatchEffort,
  DispatchLedgerStatus,
  DispatchOrigin,
  DispatchPermissionMode,
  DispatchRunView,
  DispatchState,
  SyncDeviceView,
  SyncRelayTestResult,
  SyncStatus,
} from "@ayanami-task/client";
import type { DesktopBridge, Notify } from "../contracts.js";
import { catalogs, errorInfo, type Catalog, type I18n } from "../i18n/index.js";
import { compactPath, formatTime } from "../presentation.js";
import { ATM_QUERY_REFRESH_INTERVAL_MS } from "../query-policy.js";

/**
 * 「手机同步」「Claude 自动开工」两个设置面板和任务抽屉按钮共用的纯逻辑：
 * 状态灯、文案、表单校验、派单资格。不碰 DOM，便于单测。
 * 要出文字的函数都显式接收当前语言的 `i18n`（或目录 `t`），不读全局的「当前目录」（ADR-018 第 1 节）。
 */

/** 同步状态每 5 秒刷新一次：只在设置页挂着面板时轮询。 */
export const SYNC_STATUS_REFRESH_MS = 5_000;
/** 有排队或运行中的派单时，状态 5 秒刷新一次；否则沿用全局 30 秒。 */
export const DISPATCH_ACTIVE_REFRESH_MS = 5_000;
/** 配对码在屏幕上最多停留 2 分钟。 */
export const PAIRING_VISIBLE_MS = 120_000;
/** 与手机端一致：设备的在线状态文档 7 分钟内写过才算在线（§5）。 */
export const DEVICE_ONLINE_WINDOW_MS = 7 * 60 * 1000;

export const SYNC_STATUS_QUERY_KEY = ["sync-status"] as const;
export const DISPATCH_STATUS_QUERY_KEY = ["dispatch-status"] as const;

/**
 * 宿主没有这项功能（独立 daemon 没注入派单控制器、或 daemon 是旧版本）时接口回 404：
 * 这不是「读失败」，面板说明一句就行，也不必再轮询。
 */
export function featureUnavailable(error: unknown): boolean {
  return (
    typeof error === "object" && error !== null && (error as { status?: unknown }).status === 404
  );
}

/** 这个宿主压根不带这项功能（Mac 上的手机同步、自动评审）：整块不画。起不来、正在退出也是 404，那时要说一声。 */
export function featureAbsent(error: unknown): boolean {
  return featureUnavailable(error) && (error as { reason?: unknown }).reason === "NOT_ENABLED";
}

export type SyncLampState = "ok" | "connecting" | "error" | "off";

/** 状态灯沿用侧栏「本地服务」那一盏：正常 / 连接中 / 出错，未启用时是灰灯。 */
export function syncLamp(
  status: Pick<SyncStatus, "enabled" | "state" | "lastError">,
  i18n: I18n,
): {
  state: SyncLampState;
  label: string;
  reason: string | null;
  /** 原因是同步服务原样给出的诊断文字（没有码），不翻译。 */
  diagnostic: boolean;
} {
  const { lamp } = i18n.t.mobileSync;
  if (!status.enabled || status.state === "disabled") {
    return { state: "off", label: lamp.off, reason: null, diagnostic: false };
  }
  if (status.state === "error") {
    const problem = problemOf(status.lastError, i18n);
    return {
      state: "error",
      label: lamp.error,
      reason: problem?.text ?? i18n.t.mobileSync.unknownReason,
      diagnostic: problem?.diagnostic ?? false,
    };
  }
  if (status.state === "online") {
    return { state: "ok", label: lamp.ok, reason: null, diagnostic: false };
  }
  return { state: "connecting", label: lamp.connecting, reason: null, diagnostic: false };
}

/**
 * 服务端的错误可能是一句话，也可能是 `{code, message}`、带码的错误对象（ADR-018 第 4 节）：
 * 带码的经 `errorText` 出文字（中文仍是服务端原话，英文按码）；只有一句话、没有码的是诊断文字，原样给出。
 */
export function problemOf(
  value: unknown,
  i18n: I18n,
): { text: string; diagnostic: boolean } | null {
  if (value === null || value === undefined || value === "") return null;
  if (typeof value === "string") return { text: value, diagnostic: true };
  if (typeof value === "object") {
    const info = errorInfo(value);
    if (info.code) return { text: i18n.errorText(value), diagnostic: false };
    if (info.message) return { text: info.message, diagnostic: true };
  }
  return { text: String(value), diagnostic: true };
}

export function problemText(value: unknown, i18n: I18n): string | null {
  return problemOf(value, i18n)?.text ?? null;
}

export function formatLatency(ms: number | null | undefined, t: Catalog): string {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms < 0) return t.mobileSync.latencyUnknown;
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(1)} s`;
}

export function pollingLabel(longPoll: boolean | null, t: Catalog): string {
  const { polling } = t.mobileSync;
  if (longPoll === null) return polling.never;
  return longPoll ? polling.longPoll : polling.interval;
}

export function serverLabel(server: SyncRelayTestResult["server"]): string | null {
  if (!server) return null;
  if (typeof server === "string") return server;
  return server.version ? `${server.name} ${server.version}` : server.name;
}

/** 「测试连接」结果的一行说明。 */
export function describeRelayTest(result: SyncRelayTestResult, i18n: I18n): string {
  const texts = i18n.t.mobileSync.relayTest;
  if (!result.ok) return texts.failed(problemText(result.error, i18n) ?? texts.noResponse);
  const server = serverLabel(result.server);
  return [
    texts.ok,
    texts.latency(formatLatency(result.latencyMs, i18n.t)),
    result.longPoll ? texts.longPoll : texts.noLongPoll,
    ...(server ? [server] : []),
  ].join(" · ");
}

export function relativeTime(
  value: string | null | undefined,
  i18n: I18n,
  now = Date.now(),
): string {
  const texts = i18n.t.mobileSync.relative;
  if (!value) return texts.never;
  const at = Date.parse(value);
  if (!Number.isFinite(at)) return value;
  const seconds = Math.round((now - at) / 1000);
  if (seconds < 0) return formatTime(value, i18n);
  if (seconds < 45) return texts.justNow;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return texts.minutes(minutes);
  const hours = Math.round(minutes / 60);
  if (hours < 24) return texts.hours(hours);
  return formatTime(value, i18n);
}

export function deviceKindLabel(kind: string, t: Catalog): string {
  // 按协议的设备类型核对目录覆盖：新增类型而目录没跟上时这里编译失败。
  const kinds: Record<SyncDeviceView["kind"], string> = t.mobileSync.devices.kind;
  return kinds[kind as SyncDeviceView["kind"]] ?? kinds.other;
}

export function deviceOnline(device: Pick<SyncDeviceView, "at" | "state">, now = Date.now()) {
  const at = Date.parse(device.at);
  return device.state === "online" && Number.isFinite(at) && now - at <= DEVICE_ONLINE_WINDOW_MS;
}

export type SyncDraft = { relayUrl: string; appId: string; token: string; deviceName: string };

/** 与中继、手机端的约束一致：http 只允许本机回环地址，其余必须 https。 */
export function relayUrlProblem(value: string, t: Catalog): string | null {
  const { problems } = t.mobileSync;
  const text = value.trim();
  if (!text) return problems.relayMissing;
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    return problems.relayInvalid;
  }
  if (url.protocol === "https:") return null;
  if (url.protocol === "http:" && ["127.0.0.1", "localhost", "[::1]"].includes(url.hostname)) {
    return null;
  }
  return problems.relayInsecure;
}

const APP_ID_PATTERN = /^[a-z0-9][a-z0-9_-]{0,63}$/u;

/**
 * 表单能不能提交；`tokenSaved` 为真时 token 可以留空（沿用已保存的）。
 * 「测试连接」只探测中继，不要求本机名称（`forTest`）。
 */
export function syncDraftProblem(
  draft: SyncDraft,
  tokenSaved: boolean,
  t: Catalog,
  forTest = false,
): string | null {
  const { problems } = t.mobileSync;
  const relay = relayUrlProblem(draft.relayUrl, t);
  if (relay) return relay;
  if (!APP_ID_PATTERN.test(draft.appId.trim())) return problems.appId;
  if (!tokenSaved && !draft.token.trim()) return problems.tokenMissing;
  if (forTest) return null;
  const name = draft.deviceName.trim();
  if (!name) return problems.deviceNameMissing;
  if (Array.from(name).length > 64) return problems.deviceNameTooLong;
  return null;
}

/** 只把用户动过的项发出去：token 留空表示沿用已保存的，不能发空串（空串是「清除」）。 */
export function syncConfigPatch(draft: SyncDraft, enabled?: boolean) {
  return {
    relayUrl: draft.relayUrl.trim(),
    appId: draft.appId.trim(),
    deviceName: draft.deviceName.trim(),
    ...(draft.token.trim() ? { token: draft.token.trim() } : {}),
    ...(enabled === undefined ? {} : { enabled }),
  };
}

export function dispatchStateLabel(state: DispatchState, t: Catalog): string {
  // 按协议的派单状态核对目录覆盖：新增状态而目录没跟上时这里编译失败。
  const labels: Record<DispatchState, string> = t.dispatch.state;
  return labels[state] ?? state;
}

export function dispatchStateTone(state: DispatchState): string {
  if (state === "running" || state === "queued") return "primary";
  if (state === "succeeded") return "success";
  if (state === "failed") return "danger";
  return "";
}

export function dispatchOriginLabel(origin: DispatchOrigin, t: Catalog): string {
  const labels: Record<DispatchOrigin, string> = t.dispatch.origin;
  return labels[origin] ?? origin;
}

export function isActiveRun(run: Pick<DispatchRunView, "state">): boolean {
  return run.state === "queued" || run.state === "running";
}

/** 有排队或运行中的派单时 5 秒刷一次状态；其余时间沿用全局节奏。 */
export function dispatchRefetchInterval(data: { runs: readonly DispatchRunView[] } | undefined) {
  return data?.runs.some(isActiveRun) ? DISPATCH_ACTIVE_REFRESH_MS : ATM_QUERY_REFRESH_INTERVAL_MS;
}

/**
 * 派单请求账本出过问题时设置页上的提示（一切正常、或旧版宿主没给这个字段时返回 null）：
 * 说清发生了什么、影响哪段时间之前的手机派单、用户该怎么做。
 */
export function dispatchLedgerNotice(
  ledger: DispatchLedgerStatus | undefined,
  i18n: I18n,
): string | null {
  if (!ledger) return null;
  const texts = i18n.t.dispatch.ledger;
  if (ledger.unavailable) return texts.unavailable;
  if (!ledger.lostBefore) return null;
  return texts.lost(
    formatTime(ledger.lostBefore, i18n),
    ledger.lostUntil ? formatTime(ledger.lostUntil, i18n) : null,
  );
}

/** Claude Code 登录已过期时让用户在终端里跑的命令。 */
export const CLAUDE_LOGIN_COMMAND = "claude auth login";
/** 生成长期令牌（经 CLAUDE_CODE_OAUTH_TOKEN 使用），派单会话不再随登录过期。 */
export const CLAUDE_TOKEN_COMMAND = "claude setup-token";
/** 长期令牌要放进的用户环境变量。 */
export const CLAUDE_TOKEN_VARIABLE = "CLAUDE_CODE_OAUTH_TOKEN";

/**
 * 设置页「Claude Code」一行：右侧徽标、下面一行小字，以及要不要给出去登录的提示条。
 * `loggedIn` 为 null（或旧版 daemon 没有这个字段）时不下结论，照常显示「已找到」。
 */
export function claudeReadiness(
  claude: Pick<DispatchClaudeStatus, "found" | "path" | "version" | "authMethod"> & {
    loggedIn?: boolean | null;
  },
  i18n: I18n,
): { tone: "success" | "warning"; label: string; detail: string; needsLogin: boolean } {
  const texts = i18n.t.dispatch.claude;
  if (!claude.found) {
    return {
      tone: "warning",
      label: texts.notFound,
      detail: texts.notFoundDetail,
      needsLogin: false,
    };
  }
  const path = compactPath(claude.path, i18n);
  if (claude.loggedIn === false) {
    return {
      tone: "warning",
      label: texts.notLoggedIn,
      detail: claude.version ? `${path} · ${claude.version}` : path,
      needsLogin: true,
    };
  }
  return {
    tone: "success",
    label: texts.found(claude.version ?? null),
    detail:
      claude.loggedIn === true && claude.authMethod
        ? texts.loggedIn(path, claude.authMethod)
        : path,
    needsLogin: false,
  };
}

/**
 * 派单记录的结束原因（ADR-018 第 4 节）：中文照旧显示原文；英文按 `errorCode` 取主句，
 * 原文比主句多出诊断尾巴时（启动失败的原因、进程退出码等）另给出 `diagnostic`，界面放进 `data-diagnostic` 详情区。
 * 认不出的码、没有码的旧记录与 Claude 自己的 result 文本照旧显示原文。
 */
export function dispatchRunError(
  run: Pick<DispatchRunView, "error" | "errorCode">,
  i18n: I18n,
): { text: string; diagnostic: string | null } | null {
  const raw = run.error?.trim();
  if (!raw) return null;
  if (i18n.lang === "zh-CN" || !run.errorCode) return { text: raw, diagnostic: null };
  const byCode = (i18n.t.errors.dispatchRun as Record<string, string | undefined>)[run.errorCode];
  if (!byCode) return { text: raw, diagnostic: null };
  const plain = (catalogs["zh-CN"].errors.dispatchRun as Record<string, string | undefined>)[
    run.errorCode
  ];
  return { text: byCode, diagnostic: raw === plain ? null : raw };
}

/** 失败的派单给一句原因（服务端的 error 字段，按码出文字）；其它状态没有。 */
export function dispatchFailureReason(
  run: Pick<DispatchRunView, "state" | "error" | "errorCode">,
  i18n: I18n,
): string | null {
  if (run.state !== "failed") return null;
  return dispatchRunError(run, i18n)?.text ?? null;
}

/**
 * 桌面端走宿主的剪贴板接口，浏览器预览退回 navigator.clipboard。宿主写不进剪贴板（被别的程序占着）时回 `false`：
 * 这里当成失败抛出，调用方照常给出「复制失败」，不提示已复制（评审 min-WI11-r1 R1-6）。
 */
export async function copyToClipboard(desktop: DesktopBridge | undefined, text: string) {
  if (desktop?.copyText) {
    if (!(await desktop.copyText(text))) {
      throw Object.assign(new Error("ATM_BRIDGE_FAILED"), { code: "ATM_BRIDGE_FAILED" });
    }
  } else await navigator.clipboard.writeText(text);
}

/** 复制并告诉用户结果：剪贴板被别的程序占着时写不进去，这时不能还说「已复制」。 */
export async function copyAndNotify(
  desktop: DesktopBridge | undefined,
  text: string,
  done: string,
  notify: Notify,
  { t, errorText }: I18n,
) {
  try {
    await copyToClipboard(desktop, text);
    notify(done);
  } catch (error) {
    notify(t.common.copyFailed(errorText(error)));
  }
}

/** 权限模式：叫法与说明在目录里（`t.dispatch.permission[value]`）。 */
export const PERMISSION_MODES: ReadonlyArray<{ value: DispatchPermissionMode; risky: boolean }> = [
  { value: "auto", risky: false },
  { value: "acceptEdits", risky: false },
  { value: "bypassPermissions", risky: true },
  { value: "plan", risky: false },
];

const EFFORT_VALUES: ReadonlyArray<DispatchEffort | ""> = [
  "",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
];

/** effort 的取值本身就是界面上的叫法（Claude Code 的参数名），只有「跟随默认」要翻译。 */
export function effortOptions(t: Catalog): Array<{ value: DispatchEffort | ""; label: string }> {
  return EFFORT_VALUES.map((value) => ({ value, label: value || t.dispatch.effortDefault }));
}

export function concurrencyOptions(t: Catalog): Array<{ value: string; label: string }> {
  return [1, 2, 3].map((value) => ({
    value: String(value),
    label: t.dispatch.concurrency(value, value === 1),
  }));
}

const MODEL_PATTERN = /^[A-Za-z0-9._-]{1,64}$/u;

/** 模型名会进命令行：留空 = 跟随默认；只放行字母、数字和 . _ -。 */
export function modelInput(
  value: string,
  t: Catalog,
): { model: string | null; problem: string | null } {
  const text = value.trim();
  if (!text) return { model: null, problem: null };
  return MODEL_PATTERN.test(text)
    ? { model: text, problem: null }
    : { model: null, problem: t.dispatch.modelProblem };
}

/** 同一个任务可能派过多次，抽屉只看最近一次。 */
export function latestRunFor(
  runs: readonly DispatchRunView[],
  project: string,
  key: string,
): DispatchRunView | null {
  let latest: DispatchRunView | null = null;
  for (const run of runs) {
    if (run.project !== project || run.key !== key) continue;
    if (!latest || Date.parse(run.createdAt) > Date.parse(latest.createdAt)) latest = run;
  }
  return latest;
}

export type DispatchableTask = {
  status: string;
  claimedBySessionId?: unknown;
  claimLeaseUntil?: unknown;
  /** 归哪台电脑（ADR-021 §3）。 */
  assignedTo?: { here: boolean } | null;
};

/**
 * §6：能交给 Claude 的状态，与派单器的同名清单一致。进行中的也算：别的电脑交过来的任务状态不变、领取已放掉，
 * 正要有人接着做；真有人在做的由下面的领取检查挡住。
 */
const DISPATCHABLE: ReadonlySet<string> = new Set(["READY", "BACKLOG", "IN_PROGRESS"]);

/** 没有归别的电脑，且没有有效领取（租约过期的领取不算；进行中的只要还挂着会话就不行，它可能只是在埋头写代码）。 */
export function taskAcceptsDispatch(task: DispatchableTask, now = Date.now()): boolean {
  if (!DISPATCHABLE.has(task.status)) return false;
  if (task.assignedTo && !task.assignedTo.here) return false;
  if (typeof task.claimedBySessionId !== "string" || !task.claimedBySessionId) return true;
  if (task.status === "IN_PROGRESS") return false;
  const lease = typeof task.claimLeaseUntil === "string" ? Date.parse(task.claimLeaseUntil) : NaN;
  return Number.isFinite(lease) && lease <= now;
}

/** 会话 ID 太长，列表里只露头 8 位；复制时给完整的。 */
export function shortSessionId(sessionId: string): string {
  return sessionId.length > 8 ? `${sessionId.slice(0, 8)}…` : sessionId;
}

export function resumeCommand(sessionId: string): string {
  return `claude -r ${sessionId}`;
}

export function formatCountdown(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}

/** 派单列表里「开始 → 结束」一行。 */
export function runWindow(
  run: Pick<DispatchRunView, "createdAt" | "startedAt" | "endedAt">,
  i18n: I18n,
) {
  const texts = i18n.t.dispatch.runs;
  const start = run.startedAt
    ? texts.started(formatTime(run.startedAt, i18n))
    : texts.submitted(formatTime(run.createdAt, i18n));
  return run.endedAt ? texts.ended(start, formatTime(run.endedAt, i18n)) : start;
}
