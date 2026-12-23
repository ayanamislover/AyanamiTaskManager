/**
 * 安装/更新/回滚演练（ATM-T-0554，de-electron §6、§9）。全部在沙箱里：
 *
 *   output/drill/<场景>/install     安装根（ATM_SETUP_SANDBOX 把它、快捷方式目录一起换走）
 *   output/drill/<场景>/data        数据根 L（ATM_DATA_DIR）
 *   output/drill/<场景>/v3-data     3.x 根 N（ATM3_DATA_DIR；不设的话 3.x 宿主会落到真实的
 *                                   %LOCALAPPDATA%\AyanamiTaskManager3）
 *   HKCU\Software\AyanamiTaskManagerDrill\<hash>\  Uninstall 与 Run（结束时删掉）
 *
 * 用的是 drill 构建的 setup（带沙箱与故障注入）；真实安装根、真实注册表和用户正在跑的 ATM
 * 都碰不到。
 *
 *   pnpm exec tsx scripts/install-drill.ts            # 需要已构建的原生产物与 renderer/core
 *   pnpm exec tsx scripts/install-drill.ts --only update,faults
 */
// 先于一切：这里拉起的宿主窗口不抢焦点、压在最底层（scripts/test-windows.ts）。
import "./test-windows.js";
import { spawn, spawnSync, type SpawnSyncReturns } from "node:child_process";
import {
  closeSync,
  copyFileSync,
  openSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readlinkSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { rm } from "node:fs/promises";
import { get as httpGet } from "node:http";
import { dirname, join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";
import { isDeepStrictEqual } from "node:util";
import {
  BINARY_KEYS,
  binariesOf,
  sha256File,
  staleBinaryKeys,
  type BinarySet,
} from "./candidate-binaries.js";
import { MCP_SHIM_RELEASE_EXE } from "./mcp-shim-build.js";
import {
  buildDrillSetup,
  drillSetup,
  NATIVE_CRATE_DIR,
  nativeRelease,
  packageNative,
} from "./package-native.js";
import { resolveSystemTool } from "./system-tar.js";
import {
  powershellArgs,
  powershellText,
  readShortcut,
  readShortcutIdentity,
  registryValues,
  type ShortcutFields,
  writeShortcut,
} from "./windows-text.js";
import { languageArg, withLanguage, type ScriptLanguage } from "./language-env.js";
import { holdHiddenDesktop, runOnHiddenDesktop } from "./hidden-desktop.js";
import { REPAIR_SHORTCUT_NAMES, repairShortcutName } from "./product-install-sites.js";

const root = resolve(process.cwd());
const drillRoot = resolve(root, "output", "drill");
const VERSION_A = "9.0.0";
const VERSION_B = "9.0.1";
/** The last release that converts 2.x data: setup's constant, not a second copy of the number. */
const LAST_CONVERTING_VERSION = /LAST_CONVERTING_VERSION: &str = "([^"]+)"/u.exec(
  readFileSync(join(root, NATIVE_CRATE_DIR, "setup", "src", "legacy.rs"), "utf8"),
)![1]!;
const AUMID = "com.squirrel.AyanamiTaskManagerDesktop.AyanamiTaskManager";
const TOAST_CLSID = "{69f12b18-2bbb-5b7a-98b5-b8f0246b08a6}";
const jobRunner = join(
  root,
  NATIVE_CRATE_DIR,
  "target-drill",
  "release",
  "examples",
  "job-runner.exe",
);

type Pointer = { current: string; previous?: string | null };
type Journal = {
  id: string;
  state: string;
  outcome?: string | null;
  kind?: string;
  commitPending?: boolean;
  undo?: { target: string; step: number } | null;
  started?: { pid: number } | null;
  repairShortcut?: string | null;
};

const results: Array<{ scenario: string; check: string; passed: boolean; detail?: string }> = [];
let currentScenario = "";

function check(name: string, passed: boolean, detail?: unknown): void {
  results.push({
    scenario: currentScenario,
    check: name,
    passed,
    ...(passed || detail === undefined ? {} : { detail: JSON.stringify(detail).slice(0, 400) }),
  });
  process.stdout.write(
    `  ${passed ? "✓" : "✗"} ${name}${passed ? "" : `  ${JSON.stringify(detail)?.slice(0, 300)}`}\n`,
  );
}

/** Same FNV-1a as setup's Env::sandboxed, over the lower-cased path. */
function registryBase(sandbox: string): string {
  let hash = 0xcbf29ce484222325n;
  for (const byte of Buffer.from(sandbox.toLowerCase(), "utf8")) {
    hash ^= BigInt(byte);
    hash = (hash * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  return `HKCU\\Software\\AyanamiTaskManagerDrill\\${hash.toString(16).padStart(16, "0")}`;
}

class Sandbox {
  readonly dir: string;
  readonly install: string;
  readonly data: string;
  /** N: the 3.x root. */
  readonly v3: string;
  readonly registry: string;
  constructor(name: string) {
    this.dir = join(drillRoot, name);
    this.install = join(this.dir, "install");
    this.data = join(this.dir, "data");
    this.v3 = join(this.dir, "v3-data");
    this.registry = registryBase(this.dir);
  }
  /** `language`: the drill's `--lang` unless a scenario pins one (repair-name mixes both). */
  env(
    extra: Record<string, string> = {},
    language: ScriptLanguage = languageArg(),
  ): NodeJS.ProcessEnv {
    const env: NodeJS.ProcessEnv = withLanguage(
      {
        ...process.env,
        ATM_SETUP_SANDBOX: this.dir,
        ATM_DATA_DIR: this.data,
        ATM3_DATA_DIR: this.v3,
        // 合成的 LOCALAPPDATA / APPDATA：宿主、WebView2 与任何按已知文件夹找东西的代码都落在沙箱里。
        LOCALAPPDATA: join(this.dir, "localappdata"),
        APPDATA: join(this.dir, "appdata"),
        ...extra,
      },
      language,
    );
    for (const key of [
      "ATM_SETUP_DIE_AFTER",
      "ATM_SETUP_FAIL_AT",
      "ATM_SETUP_FAIL_UNDO",
      "ATM_SETUP_PAUSE_UNLOCKED",
      "ATM_SETUP_WAIT_SECS",
    ])
      if (!(key in extra)) delete env[key];
    return env;
  }
  pointer(): Pointer | null {
    const path = join(this.install, "app.json");
    return existsSync(path) ? (JSON.parse(readFileSync(path, "utf8")) as Pointer) : null;
  }
  journal(): Journal | null {
    const path = join(this.install, "state", "install.json");
    return existsSync(path) ? (JSON.parse(readFileSync(path, "utf8")) as Journal) : null;
  }
  /**
   * Version the running service publishes in `N\runtime\daemon.json`. Only a descriptor
   * whose pid is alive in the sandbox counts (a killed host leaves a stale one). The token
   * field is never read out.
   */
  serviceVersion(): string | null {
    const path = join(this.v3, "runtime", "daemon.json");
    if (!existsSync(path)) return null;
    try {
      const { version, pid } = JSON.parse(readFileSync(path, "utf8")) as {
        version: string;
        pid: number;
      };
      return processes(this.dir).some((proc) => proc.pid === pid) ? version : null;
    } catch {
      return null; // Being rewritten; the next poll reads it.
    }
  }
  /** The pid of the running service (3.x serves in the host process itself), like serviceVersion. */
  hostPid(): number | null {
    const path = join(this.v3, "runtime", "daemon.json");
    if (this.serviceVersion() === null) return null;
    return (JSON.parse(readFileSync(path, "utf8")) as { pid: number }).pid;
  }
  log(lines = 12): string {
    const path = join(this.install, "state", "setup.log");
    return existsSync(path)
      ? readFileSync(path, "utf8").trim().split("\n").slice(-lines).join("\n")
      : "";
  }
  /** A mark in setup.log; `since(mark)` is everything logged after it. */
  logMark(): number {
    const path = join(this.install, "state", "setup.log");
    return existsSync(path) ? readFileSync(path, "utf8").length : 0;
  }
  since(mark: number): string {
    const path = join(this.install, "state", "setup.log");
    return existsSync(path) ? readFileSync(path, "utf8").slice(mark) : "";
  }
}

/**
 * prefix 下在跑的产品进程。只按产品自己的名字查：取全机每个进程的路径一次要好几秒，一轮演练要查一百多次。
 * 沙箱里起的只有 AyanamiTaskManager.exe、atm.exe、atm-mcp.exe 和 atm-setup*.exe，都带这两个前缀。
 */
function processes(prefix: string): Array<{ pid: number; path: string }> {
  const result = powershellText(
    "Get-Process -Name AyanamiTaskManager*,atm* -ErrorAction SilentlyContinue | Where-Object { $_.Path } | ForEach-Object { [pscustomobject]@{ pid = $_.Id; path = $_.Path } } | ConvertTo-Json -Compress",
  );
  const parsed = JSON.parse(result.stdout.trim() || "[]") as unknown;
  const list = (Array.isArray(parsed) ? parsed : [parsed]) as Array<{ pid: number; path: string }>;
  return list.filter((proc) => proc.path?.toLowerCase().startsWith(prefix.toLowerCase()));
}

function killAll(prefix: string): void {
  for (const proc of processes(prefix))
    spawnSync("taskkill.exe", ["/F", "/PID", String(proc.pid)], {
      windowsHide: true,
      stdio: "ignore",
    });
}

function runSetup(
  sandbox: Sandbox,
  setup: string,
  args: string[],
  extra: Record<string, string> = {},
  language: ScriptLanguage = languageArg(),
): number {
  const result = spawnSync(setup, args, {
    env: sandbox.env(extra, language),
    stdio: "ignore",
    windowsHide: true,
    timeout: 240_000,
  });
  return result.status ?? -1;
}

/**
 * 用户自己启动（根启动器、不带参数）：宿主开窗。开在隐藏桌面上（scripts/hidden-desktop.ts），
 * 用户桌面上不出窗口。
 */
function userStartOffDesktop(sandbox: Sandbox): number | null {
  return runOnHiddenDesktop(join(sandbox.install, "AyanamiTaskManager.exe"), [], {
    cwd: root,
    env: sandbox.env(),
    timeout: 240_000,
  });
}

function runLauncher(sandbox: Sandbox, args: string[]): SpawnSyncReturns<string> {
  return spawnSync(join(sandbox.install, "AyanamiTaskManager.exe"), args, {
    env: sandbox.env(),
    encoding: "utf8",
    windowsHide: true,
    timeout: 240_000,
  });
}

async function until(predicate: () => boolean, ms = 30_000): Promise<boolean> {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    if (predicate()) return true;
    await sleep(250);
  }
  return predicate();
}

function reg(args: string[]): SpawnSyncReturns<string> {
  return spawnSync("reg.exe", args, { encoding: "utf8", windowsHide: true });
}

/** 值名不分大小写，与注册表一样。 */
function regValue(key: string, name: string): string | null {
  const values = registryValues(key) ?? {};
  const found = Object.keys(values).find(
    (candidate) => candidate.toLowerCase() === name.toLowerCase(),
  );
  return found === undefined ? null : values[found]!.data;
}

/** The shortcut's target, arguments and working directory (Shell.Application, see windows-text.ts). */
function shortcut(path: string): ShortcutFields | null {
  return existsSync(path) ? readShortcut(path) : null;
}

/** AppUserModel.ID and ToastActivatorCLSID via the Shell property system. */
const shortcutIdentity = readShortcutIdentity;

function junctionTarget(link: string): string | null {
  const result = powershellText(
    "$i = Get-Item -LiteralPath $env:ATM_DRILL_LINK -Force -ErrorAction SilentlyContinue; if ($i -and $i.LinkType) { [string]$i.Target }",
    { vars: { ATM_DRILL_LINK: link } },
  );
  return result.stdout.trim() || null;
}

function samePath(left: string | null, right: string): boolean {
  return (
    (left ?? "").replace(/[\\/]+$/u, "").toLowerCase() ===
    right.replace(/[\\/]+$/u, "").toLowerCase()
  );
}

function reset(sandbox: Sandbox): void {
  killAll(sandbox.dir);
  reg(["delete", sandbox.registry, "/f"]);
  rmSync(sandbox.dir, { recursive: true, force: true });
  mkdirSync(join(sandbox.dir, "localappdata"), { recursive: true });
  mkdirSync(join(sandbox.dir, "appdata"), { recursive: true });
}

function teardown(sandbox: Sandbox): void {
  killAll(sandbox.dir);
  reg(["delete", sandbox.registry, "/f"]);
}

/**
 * 演练包里该有的五个 exe：当前构建出的宿主、启动器、CLI、shim（就是候选那份，L6 拿报告里的哈希对它），
 * 加这份源码的 drill setup。
 */
function currentDrillBinaries(): BinarySet {
  const release = nativeRelease(root);
  const paths = {
    host: release.host,
    launcher: release.launcher,
    setup: drillSetup(root),
    cli: release.cli,
    mcpShim: join(root, MCP_SHIM_RELEASE_EXE),
  };
  return Object.fromEntries(BINARY_KEYS.map((key) => [key, sha256File(paths[key])])) as BinarySet;
}

function packages(rebuild: boolean): {
  a: { setup: string; manifest: string };
  b: { setup: string; manifest: string };
} {
  const out = (version: string) => join(drillRoot, `package-${version}`);
  // 上回留下的包可能是旧构建打的：那样演练测的就不是这次的候选（W8d-5 全链实测，绑定对不上）。
  // drill setup 每次增量构建一遍，包里的 exe 与当前构建逐个比哈希，对不上就重打。
  buildDrillSetup(root);
  const expected = currentDrillBinaries();
  for (const version of [VERSION_A, VERSION_B]) {
    const stale = staleBinaryKeys(join(out(version), `app-${version}`), expected);
    if (stale.length > 0)
      process.stdout.write(`package ${version} is stale: ${stale.join(", ")}\n`);
    if (
      rebuild ||
      stale.length > 0 ||
      !existsSync(join(out(version), `atm-${version}-win-x64.json`))
    )
      packageNative({
        root,
        build: false,
        drill: true,
        drillVersion: version,
        outDir: out(version),
      });
  }
  const at = (version: string) => ({
    setup: join(out(version), "atm-setup.exe"),
    manifest: join(out(version), `atm-${version}-win-x64.json`),
  });
  return { a: at(VERSION_A), b: at(VERSION_B) };
}

type Packages = ReturnType<typeof packages>;

// ---------------------------------------------------------------- 保活任务（W8c，方案 §5、B1）

const KEEPALIVE_TASK = "AyanamiTaskManager 保活";

/** The sandbox's scheduler: setup's drill build registers the task here, never in the real Task Scheduler. */
function scheduledTask(sandbox: Sandbox): string | null {
  try {
    return readFileSync(join(sandbox.dir, "scheduler", `${KEEPALIVE_TASK}.xml`), "utf8");
  } catch {
    return null;
  }
}

type TaskRegistration = { registered: boolean; at: string; reason?: string };

/** What setup last did with the task (`<install>\state\keepalive-task.json`). */
function taskRegistration(sandbox: Sandbox): TaskRegistration | null {
  try {
    return JSON.parse(
      readFileSync(join(sandbox.install, "state", "keepalive-task.json"), "utf8"),
    ) as TaskRegistration;
  } catch {
    return null;
  }
}

/** The task is there and runs this install's root launcher `--ensure-running`, both triggers every 5 min. */
function taskRunsLauncher(sandbox: Sandbox): boolean {
  const xml = scheduledTask(sandbox);
  const command = xml?.match(/<Command>([^<]*)<\/Command>/u)?.[1] ?? null;
  return (
    xml !== null &&
    samePath(command, join(sandbox.install, "AyanamiTaskManager.exe")) &&
    xml.includes("<Arguments>--ensure-running</Arguments>") &&
    (xml.match(/<Interval>PT5M<\/Interval>/gu) ?? []).length === 2 &&
    xml.includes("<LogonType>InteractiveToken</LogonType>")
  );
}

/** A 3.x version installed, updated, undone to or repaired: the task is registered, and recorded so. */
function keepaliveOn(sandbox: Sandbox, label = ""): void {
  check(
    `${label}keepalive task → root launcher --ensure-running every 5 min, recorded registered`,
    taskRunsLauncher(sandbox) && taskRegistration(sandbox)?.registered === true,
    { task: scheduledTask(sandbox)?.slice(-300), registration: taskRegistration(sandbox) },
  );
}

/** Uninstalled, back on 2.x (no `--ensure-running`) or Electron (the root exe is Squirrel's stub): no task. */
function keepaliveOff(sandbox: Sandbox, why: string, label = ""): void {
  check(
    `${label}no keepalive task (${why})`,
    scheduledTask(sandbox) === null,
    scheduledTask(sandbox),
  );
}

/** This logon as the launcher and the host name it: `whoami /logonid` = S-1-5-5-X-Y, X and Y in 8 hex digits. */
function thisLogon(): string | null {
  const sid = spawnSync(resolveSystemTool("whoami"), ["/logonid"], {
    encoding: "utf8",
    windowsHide: true,
  })
    .stdout.trim()
    .match(/^S-1-5-5-(\d+)-(\d+)$/u);
  if (sid === null) return null;
  const hex = (part: string | undefined) => Number(part).toString(16).padStart(8, "0");
  return `${hex(sid[1])}${hex(sid[2])}`;
}

type Descriptor3 = { pid: number; endpoint: string };

/** N's service descriptor; only pid and endpoint are read (never the token). */
function descriptor3(sandbox: Sandbox): Descriptor3 | null {
  try {
    const { pid, endpoint } = JSON.parse(
      readFileSync(join(sandbox.v3, "runtime", "daemon.json"), "utf8"),
    ) as Descriptor3;
    return { pid, endpoint };
  } catch {
    return null;
  }
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

/** `GET /health` (no token) answers, and from the descriptor's own process. */
async function healthyAt(descriptor: Descriptor3): Promise<boolean> {
  // node:http, not fetch: undici always sends `Sec-Fetch-Mode`, which the service refuses
  // like a browser's request.
  return new Promise((done) => {
    const request = httpGet(`${descriptor.endpoint}/health`, { timeout: 1000 }, (response) => {
      let body = "";
      response.setEncoding("utf8");
      response.on("data", (chunk: string) => (body += chunk));
      response.on("end", () => {
        try {
          done(
            response.statusCode === 200 &&
              (JSON.parse(body) as { pid?: number }).pid === descriptor.pid,
          );
        } catch {
          done(false);
        }
      });
    });
    request.on("timeout", () => request.destroy());
    request.on("error", () => done(false));
  });
}

function keepaliveLog(sandbox: Sandbox): string {
  try {
    return readFileSync(join(sandbox.v3, "logs", "keepalive.log"), "utf8");
  } catch {
    return "";
  }
}

function lastKeepaliveLine(sandbox: Sandbox): string {
  return keepaliveLog(sandbox).trim().split("\n").at(-1) ?? "";
}

/** What the Task Scheduler does on every trigger: run the task's action once. */
function trigger(sandbox: Sandbox): { status: number | null; ms: number } {
  const started = performance.now();
  const result = runLauncher(sandbox, ["--ensure-running"]);
  return { status: result.status, ms: Math.round(performance.now() - started) };
}

function offlineDoctor(sandbox: Sandbox): Record<string, unknown> | null {
  const result = runLauncher(sandbox, ["--cli", "--json", "doctor", "--offline"]);
  try {
    return (JSON.parse(result.stdout) as { keepalive?: Record<string, unknown> }).keepalive ?? null;
  } catch {
    return null;
  }
}

/** Holds `state\install.lock` the way a running setup does (no sharing), until killed. */
function holdInstallLock(sandbox: Sandbox): ReturnType<typeof spawn> {
  const lock = join(sandbox.install, "state", "install.lock");
  return spawn(
    "powershell.exe",
    powershellArgs(
      "$f = [IO.File]::Open($env:ATM_DRILL_HELD, 'OpenOrCreate', 'ReadWrite', 'None'); Start-Sleep -Seconds 120; $f.Close()",
    ),
    { stdio: "ignore", windowsHide: true, env: { ...process.env, ATM_DRILL_HELD: lock } },
  );
}

type Recovery = { case: string; decisionMs: number; startToHealthyMs: number };
const recoveries: Recovery[] = [];

/**
 * Crash → trigger → back, measured in the three segments B1 names: the trigger wait (the
 * task's interval, ≤ PT5M; here the drill triggers at once), the decision (the launcher's
 * own run, process creation included) and start → healthy (until a new process's descriptor
 * answers /health).
 */
async function crashAndRecover(sandbox: Sandbox, label: string): Promise<void> {
  const before = descriptor3(sandbox)?.pid ?? -1;
  killAll(sandbox.install);
  check(`${label}: ATM killed`, await until(() => !alive(before), 15_000), before);
  const fired = trigger(sandbox);
  const decided = performance.now();
  check(
    `${label}: --ensure-running exits 0 at once (${fired.ms} ms)`,
    fired.status === 0 && fired.ms < 10_000,
    fired,
  );
  let up = false;
  while (performance.now() - decided < 60_000) {
    const now = descriptor3(sandbox);
    if (now !== null && now.pid !== before && alive(now.pid) && (await healthyAt(now))) {
      up = true;
      break;
    }
    await sleep(100);
  }
  const startToHealthyMs = Math.round(performance.now() - decided);
  check(
    `${label}: a new ATM answers /health (${startToHealthyMs} ms after the decision)`,
    up,
    keepaliveLog(sandbox).slice(-600),
  );
  check(
    `${label}: keepalive.log records the launch after an abnormal exit`,
    /Launch .* after Abnormal/u.test(lastKeepaliveLine(sandbox)),
    lastKeepaliveLine(sandbox),
  );
  if (up) recoveries.push({ case: label, decisionMs: fired.ms, startToHealthyMs });
}

/** Kill ATM, trigger: nothing may start; the log names why. */
async function noRecovery(sandbox: Sandbox, label: string, decision: string): Promise<void> {
  killAll(sandbox.install);
  await until(() => hostsUnder(sandbox.install).length === 0, 15_000);
  const fired = trigger(sandbox);
  check(`${label}: --ensure-running exits 0 (${fired.ms} ms)`, fired.status === 0, fired);
  await sleep(3000);
  check(
    `${label}: nothing started`,
    hostsUnder(sandbox.install).length === 0,
    hostsUnder(sandbox.install),
  );
  check(
    `${label}: keepalive.log says ${decision}`,
    lastKeepaliveLine(sandbox).endsWith(decision),
    lastKeepaliveLine(sandbox),
  );
}

function lifecycleLines(sandbox: Sandbox): Array<Record<string, unknown>> {
  try {
    return readFileSync(join(sandbox.v3, "logs", "lifecycle.ndjson"), "utf8")
      .split("\n")
      .filter((line) => line.trim() !== "")
      .map((line) => JSON.parse(line) as Record<string, unknown>);
  } catch {
    return [];
  }
}

async function scenarioKeepalive(pkg: Packages): Promise<void> {
  currentScenario = "keepalive";
  const sandbox = new Sandbox("keepalive");
  reset(sandbox);
  process.stdout.write(`\n[${currentScenario}] first install registers the task\n`);
  check(
    "install exit 0",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
    sandbox.log(4),
  );
  await installed(sandbox, VERSION_A, null);
  const doctor = offlineDoctor(sandbox);
  check(
    "doctor --offline (the installed CLI): auto recovery on, registered",
    doctor?.auto_recovery === true && doctor.registered === true && doctor.reason === null,
    doctor,
  );

  process.stdout.write(`[${currentScenario}] a trigger while ATM serves does nothing\n`);
  const serving = descriptor3(sandbox);
  const idle = trigger(sandbox);
  check(`--ensure-running while serving exits 0 (${idle.ms} ms)`, idle.status === 0, idle);
  await sleep(2000);
  check(
    "…starts nothing and logs nothing",
    hostsUnder(sandbox.install).length === 1 &&
      descriptor3(sandbox)?.pid === serving?.pid &&
      keepaliveLog(sandbox) === "",
    { hosts: hostsUnder(sandbox.install), log: keepaliveLog(sandbox) },
  );

  process.stdout.write(`[${currentScenario}] crash → trigger → back (twice, measured)\n`);
  await crashAndRecover(sandbox, "crash 1");
  await crashAndRecover(sandbox, "crash 2");

  process.stdout.write(
    `[${currentScenario}] the third abnormal exit in 30 min trips the breaker\n`,
  );
  await noRecovery(sandbox, "crash 3", "Tripped");
  const breakerPath = join(sandbox.v3, "runtime", "keepalive.json");
  const breaker = existsSync(breakerPath)
    ? (JSON.parse(readFileSync(breakerPath, "utf8")) as { exits: unknown[]; trippedAtMs?: number })
    : null;
  check(
    "the breaker is kept across processes: 3 exits, tripped",
    breaker?.exits.length === 3 && typeof breaker.trippedAtMs === "number",
    breaker,
  );
  const later = trigger(sandbox);
  await sleep(2000);
  check(
    "a later trigger still starts nothing",
    later.status === 0 && hostsUnder(sandbox.install).length === 0,
    hostsUnder(sandbox.install),
  );
  const tripped = offlineDoctor(sandbox);
  check(
    "doctor --offline: no auto recovery, tripped, 3 recent abnormal exits",
    tripped?.auto_recovery === false &&
      tripped.breaker_tripped === true &&
      tripped.recent_abnormal_exits === 3,
    tripped,
  );

  process.stdout.write(`[${currentScenario}] the user starts ATM: breaker reset, user told why\n`);
  check("launcher (the user's start) exits 0", userStartOffDesktop(sandbox) === 0);
  check(
    `service running ${VERSION_A}`,
    await until(() => sandbox.serviceVersion() === VERSION_A, 30_000),
  );
  check("the breaker was reset", !existsSync(breakerPath));
  const resetLine = lifecycleLines(sandbox).find((line) => line.event === "keepalive.reset");
  check(
    "lifecycle records keepalive.reset (abnormalExits 3)",
    resetLine?.abnormalExits === 3,
    resetLine,
  );
  check(
    "keepalive.log records the reset",
    keepaliveLog(sandbox).includes("Reset by the user's start (3 abnormal exits)"),
    keepaliveLog(sandbox).slice(-400),
  );

  process.stdout.write(`[${currentScenario}] a quit marker from another logon does not hold\n`);
  const quitPath = join(sandbox.v3, "runtime", "user-quit.json");
  writeFileSync(
    quitPath,
    JSON.stringify({ logon: "ffffffffffffffff", at: new Date().toISOString() }),
  );
  await crashAndRecover(sandbox, "another logon's quit marker");

  process.stdout.write(
    `[${currentScenario}] the user quit in this logon: no start until the user starts it\n`,
  );
  const logon = thisLogon();
  check("this logon is known (whoami /logonid)", logon !== null);
  writeFileSync(quitPath, JSON.stringify({ logon, at: new Date().toISOString() }));
  await noRecovery(sandbox, "quit in this logon", "UserQuit");
  check("launcher (the user's start) exits 0", userStartOffDesktop(sandbox) === 0);
  check(
    "the user's start serves and clears the marker",
    (await until(() => sandbox.serviceVersion() === VERSION_A, 30_000)) && !existsSync(quitPath),
  );

  process.stdout.write(
    `[${currentScenario}] an install transaction holds the lock: no start, no recovery\n`,
  );
  const holder = holdInstallLock(sandbox);
  check("the install lock is held", await until(() => installLockHeld(sandbox), 10_000));
  const mark = sandbox.logMark();
  const journalBefore = JSON.stringify(sandbox.journal());
  await noRecovery(sandbox, "lock held", "InstallBusy");
  check(
    "…and no recovery, no setup run",
    sandbox.since(mark) === "" && JSON.stringify(sandbox.journal()) === journalBefore,
    sandbox.since(mark).slice(-400),
  );
  holder.kill();
  check("the lock is released", await until(() => !installLockHeld(sandbox), 10_000));
  await crashAndRecover(sandbox, "lock released");

  process.stdout.write(`[${currentScenario}] repair rebuilds a lost task\n`);
  rmSync(join(sandbox.dir, "scheduler", `${KEEPALIVE_TASK}.xml`), { force: true });
  check(
    "ATM 修复 exit 0",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--repair", "--quiet"]) === 0,
    sandbox.log(4),
  );
  keepaliveOn(sandbox, "after the repair: ");

  process.stdout.write(
    `[${currentScenario}] the task cannot be registered: the update commits anyway\n`,
  );
  rmSync(join(sandbox.dir, "scheduler"), { recursive: true, force: true });
  writeFileSync(join(sandbox.dir, "scheduler"), "not a folder");
  check(
    "update exit 0",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), [
      "install",
      pkg.b.manifest,
      "--quiet",
    ]) === 0,
    sandbox.log(6),
  );
  check(
    `COMMITTED, ${VERSION_B} serving`,
    sandbox.journal()?.outcome === "COMMITTED" &&
      (await until(() => sandbox.serviceVersion() === VERSION_B, 30_000)),
    sandbox.journal(),
  );
  const failed = taskRegistration(sandbox);
  check(
    "recorded: not registered, with the reason",
    failed?.registered === false && (failed.reason ?? "").includes("KEEPALIVE_REGISTER"),
    failed,
  );
  const unregistered = offlineDoctor(sandbox);
  check(
    "doctor --offline: no auto recovery claimed, the reason given",
    unregistered?.auto_recovery === false &&
      unregistered.registered === false &&
      String(unregistered.reason).includes("KEEPALIVE_REGISTER"),
    unregistered,
  );
  rmSync(join(sandbox.dir, "scheduler"), { force: true });
  check(
    "ATM 修复 exit 0",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--repair", "--quiet"]) === 0,
    sandbox.log(4),
  );
  keepaliveOn(sandbox, "repaired: ");

  process.stdout.write(`[${currentScenario}] uninstall removes the task\n`);
  runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--uninstall", "--quiet"]);
  check("install root removed", await until(() => !existsSync(sandbox.install), 60_000));
  keepaliveOff(sandbox, "uninstalled");
  teardown(sandbox);
}

async function installed(
  sandbox: Sandbox,
  version: string,
  previous: string | null,
): Promise<void> {
  const pointer = sandbox.pointer();
  check(
    `app.json = {current: ${version}, previous: ${previous}}`,
    pointer?.current === version && (pointer.previous ?? null) === previous,
    pointer,
  );
  check(
    `service running ${version}`,
    await until(() => sandbox.serviceVersion() === version, 20_000),
    sandbox.serviceVersion(),
  );
  const journal = sandbox.journal();
  check(
    "journal terminal COMMITTED, not pending",
    journal?.state === "DONE" && journal.outcome === "COMMITTED" && !journal.commitPending,
    journal,
  );
  check(
    "current → install root",
    samePath(junctionTarget(join(sandbox.data, "current")), sandbox.install),
    junctionTarget(join(sandbox.data, "current")),
  );
  keepaliveOn(sandbox);
}

async function scenarioLifecycle(pkg: Packages): Promise<void> {
  currentScenario = "lifecycle";
  const sandbox = new Sandbox("lifecycle");
  reset(sandbox);
  process.stdout.write(`\n[${currentScenario}] first install ${VERSION_A}\n`);
  let started = Date.now();
  check(
    "install exit 0",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
    sandbox.log(),
  );
  check(
    `install took ${((Date.now() - started) / 1000).toFixed(1)}s (< 30s)`,
    Date.now() - started < 30_000,
  );
  await installed(sandbox, VERSION_A, null);
  const startMenu = join(sandbox.dir, "start-menu", "ayanami", "AyanamiTaskManager.lnk");
  const link = shortcut(startMenu);
  check(
    "start-menu shortcut → root launcher, workdir install root",
    samePath(link?.target ?? null, join(sandbox.install, "AyanamiTaskManager.exe")) &&
      samePath(link?.workdir ?? null, sandbox.install),
    link,
  );
  check(
    "start-menu shortcut carries the Squirrel AUMID and toast activator",
    shortcutIdentity(startMenu).aumid === AUMID &&
      shortcutIdentity(startMenu).toast.toLowerCase() === TOAST_CLSID,
    shortcutIdentity(startMenu),
  );
  check(
    "first install creates a desktop shortcut",
    existsSync(join(sandbox.dir, "desktop", "AyanamiTaskManager.lnk")),
  );
  // ADR-018: a new install names the repair entry in the installer's language.
  const repairName = repairShortcutName(languageArg());
  const repair = shortcut(join(sandbox.dir, "start-menu", "ayanami", repairName));
  check(`repair shortcut ${repairName} → atm-setup --repair`, repair?.args === "--repair", repair);
  check("only one repair shortcut", repairEntries(sandbox).length === 1, repairEntries(sandbox));
  const uninstallKey = `${sandbox.registry}\\Uninstall\\AyanamiTaskManagerDesktop`;
  check(
    "Uninstall key points at atm-setup",
    (regValue(uninstallKey, "UninstallString") ?? "").includes('atm-setup.exe" --uninstall'),
    regValue(uninstallKey, "UninstallString"),
  );
  check(
    `Uninstall DisplayVersion ${VERSION_A}`,
    regValue(uninstallKey, "DisplayVersion") === VERSION_A,
    regValue(uninstallKey, "DisplayVersion"),
  );
  check(
    "first install does not enable autostart",
    regValue(`${sandbox.registry}\\Run`, AUMID) === null,
  );

  process.stdout.write(`[${currentScenario}] launcher routing\n`);
  const doctor = runLauncher(sandbox, ["--doctor"]);
  check(
    "launcher --doctor exits 0 and reports this version",
    // 3.x: `atm.exe --doctor` prints `service: {json}` (the running service's own report).
    doctor.status === 0 &&
      doctor.stdout.includes('"ok":true') &&
      doctor.stdout.includes(`"version":"${VERSION_A}"`),
    { status: doctor.status, out: doctor.stdout.slice(0, 200), err: doctor.stderr.slice(0, 200) },
  );
  const hostsBefore = processes(sandbox.install).filter((proc) =>
    proc.path.endsWith("AyanamiTaskManager.exe"),
  ).length;
  const gui = runLauncher(sandbox, ["--background"]);
  check("launcher GUI start returns at once", gui.status === 0, {
    status: gui.status,
    err: gui.stderr,
  });
  await sleep(1500);
  const hostsAfter = processes(sandbox.install).filter((proc) =>
    proc.path.endsWith("AyanamiTaskManager.exe"),
  ).length;
  check(
    "second start hands over to the running host (no second service)",
    hostsAfter === hostsBefore,
    { hostsBefore, hostsAfter },
  );
  check(
    "launcher rejects unknown arguments with 2",
    runLauncher(sandbox, ["--inspect"]).status === 2,
  );

  process.stdout.write(`[${currentScenario}] update ${VERSION_A} → ${VERSION_B}\n`);
  started = Date.now();
  check(
    "update exit 0",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), [
      "install",
      pkg.b.manifest,
      "--quiet",
    ]) === 0,
    sandbox.log(),
  );
  check(
    `update took ${((Date.now() - started) / 1000).toFixed(1)}s (< 30s)`,
    Date.now() - started < 30_000,
  );
  await installed(sandbox, VERSION_B, VERSION_A);
  check(`app-${VERSION_A} kept as previous`, existsSync(join(sandbox.install, `app-${VERSION_A}`)));
  check(
    `no process left from app-${VERSION_A}`,
    processes(join(sandbox.install, `app-${VERSION_A}`)).length === 0,
    processes(join(sandbox.install, `app-${VERSION_A}`)),
  );
  check(
    "root launcher is the new version's",
    readFileSync(join(sandbox.install, "AyanamiTaskManager.exe")).equals(
      readFileSync(join(sandbox.install, `app-${VERSION_B}`, "launcher", "AyanamiTaskManager.exe")),
    ),
  );
  check(
    "same version again is an idempotent success",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), [
      "install",
      pkg.b.manifest,
      "--quiet",
    ]) === 0,
    sandbox.log(2),
  );
  check(
    "…and changes nothing",
    sandbox.pointer()?.current === VERSION_B && sandbox.serviceVersion() === VERSION_B,
  );

  process.stdout.write(`[${currentScenario}] rollback → ${VERSION_A}\n`);
  const rolledBack = spawnSync(join(sandbox.install, "atm-setup.exe"), ["--rollback", "--quiet"], {
    env: sandbox.env(),
    encoding: "utf8",
    windowsHide: true,
    timeout: 240_000,
  });
  check(`rollback exit 0 (${rolledBack.status})`, rolledBack.status === 0, {
    out: `${rolledBack.stdout}${rolledBack.stderr}`.slice(-600),
    log: sandbox.log(3),
  });
  await installed(sandbox, VERSION_A, VERSION_B);

  process.stdout.write(`[${currentScenario}] uninstall\n`);
  runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--uninstall", "--quiet"]);
  check(
    "install root removed",
    await until(() => !existsSync(sandbox.install), 60_000),
    existsSync(sandbox.install) ? readdirSync(sandbox.install) : null,
  );
  check("no process left", processes(sandbox.dir).length === 0, processes(sandbox.dir));
  check("Uninstall key removed", regValue(uninstallKey, "DisplayName") === null);
  check(
    "shortcuts removed",
    !existsSync(startMenu) && !existsSync(join(sandbox.dir, "desktop", "AyanamiTaskManager.lnk")),
  );
  check("current junction removed", junctionTarget(join(sandbox.data, "current")) === null);
  // 3.x keeps its data in N; uninstall removes the program, never the data.
  check("user data kept (N)", existsSync(join(sandbox.v3, "data", "atm.sqlite")));
  keepaliveOff(sandbox, "uninstalled");
  teardown(sandbox);
}

type UpdateStatusFile = { code: string; version: string | null; outcome: string };

function updateStatus(sandbox: Sandbox): UpdateStatusFile | null {
  try {
    return JSON.parse(
      readFileSync(join(sandbox.v3, "logs", "update-status.json"), "utf8"),
    ) as UpdateStatusFile;
  } catch {
    return null;
  }
}

/**
 * The update bridge: a package delivered to `N\updates` is found by the service's update
 * coordinator, then installed by exactly the command the host runs for "立即更新"
 * (`atm-setup --update <manifest> --quiet --show`). The coordinator and the host's path
 * checks are covered by the `atm-jobs` update tests and host update.rs tests.
 */
async function scenarioUpdate(pkg: Packages): Promise<void> {
  currentScenario = "update";
  const sandbox = new Sandbox("update");
  reset(sandbox);
  process.stdout.write(`\n[${currentScenario}] install ${VERSION_A}, deliver ${VERSION_B}\n`);
  check(
    "install exit 0",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
    sandbox.log(),
  );
  killAll(sandbox.dir);
  const feed = join(sandbox.v3, "updates");
  mkdirSync(feed, { recursive: true });
  // Delivery order: the zip first, the manifest last. Plus leftovers of the Squirrel era.
  copyFileSync(
    join(drillRoot, `package-${VERSION_B}`, `atm-${VERSION_B}-win-x64.zip`),
    join(feed, `atm-${VERSION_B}-win-x64.zip`),
  );
  copyFileSync(pkg.b.manifest, join(feed, `atm-${VERSION_B}-win-x64.json`));
  writeFileSync(join(feed, "RELEASES"), "drill");
  writeFileSync(join(feed, "AyanamiTaskManager-1.0.0-full.nupkg"), "drill");
  check("launcher start exits 0", runLauncher(sandbox, ["--background"]).status === 0);
  check(
    `the service reports ${VERSION_B} ready`,
    await until(() => updateStatus(sandbox)?.code === "UPDATE_READY", 30_000),
    updateStatus(sandbox),
  );
  // The ready version reaches the tray, and the toast is handed to Windows (the host logs
  // both; a toast that Windows refused logs "toast failed").
  const hostLog = () => {
    try {
      return readFileSync(join(sandbox.v3, "logs", "host.log"), "utf8");
    } catch {
      return "";
    }
  };
  check(
    `tray offers ${VERSION_B}`,
    await until(() => hostLog().includes(`tray offers update ${VERSION_B}`), 15_000),
    hostLog().slice(-800),
  );
  check(
    "update-ready toast shown",
    await until(() => hostLog().includes("toast shown"), 15_000),
    hostLog().slice(-800),
  );
  check("Squirrel feed leftovers pruned", !existsSync(join(feed, "RELEASES")), readdirSync(feed));
  check(
    "the delivered package is kept until installed",
    existsSync(join(feed, `atm-${VERSION_B}-win-x64.zip`)),
  );

  process.stdout.write(`[${currentScenario}] 立即更新 → ${VERSION_B}\n`);
  // What UpdateCoordinator.apply() records before asking the host.
  writeFileSync(
    join(sandbox.v3, "logs", "update-status.json"),
    JSON.stringify({
      ...updateStatus(sandbox),
      phase: "INSTALL",
      outcome: "IN_PROGRESS",
      code: "INSTALLING",
    }),
  );
  check(
    "atm-setup --update --quiet --show exit 0",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), [
      "--update",
      join(feed, `atm-${VERSION_B}-win-x64.json`),
      "--quiet",
      "--show",
    ]) === 0,
    sandbox.log(),
  );
  await installed(sandbox, VERSION_B, VERSION_A);
  check(
    "new version reports UPDATE_INSTALLED",
    await until(() => updateStatus(sandbox)?.code === "UPDATE_INSTALLED", 30_000),
    updateStatus(sandbox),
  );
  check(
    "consumed package removed from the feed",
    readdirSync(feed).length === 0,
    readdirSync(feed),
  );
  const host = processes(join(sandbox.install, `app-${VERSION_B}`)).find((proc) =>
    proc.path.endsWith("AyanamiTaskManager.exe"),
  );
  const window = host
    ? powershellText(`(Get-Process -Id ${host.pid}).MainWindowHandle`).stdout.trim()
    : "";
  check("--show: the new version opened its window", window !== "" && window !== "0", {
    host,
    window,
  });
  teardown(sandbox);
}

/** The repair entries in the sandbox's Start menu, by name. */
function repairEntries(sandbox: Sandbox): string[] {
  const dir = join(sandbox.dir, "start-menu", "ayanami");
  return REPAIR_SHORTCUT_NAMES.filter((name) => existsSync(join(dir, name)));
}

/**
 * ADR-018: the repair entry keeps the name it has. A Chinese-named entry survives an update, a
 * `--repair` and a rollback run in English, and never gets a second (English) twin; with both
 * names present (an interrupted transaction, a hand copy) the next registration keeps the one
 * matching the language and removes the other; with none, `--repair` follows the language.
 * Shortcuts are read through Shell.Application (`windows-text.ts`): on an English runner
 * WScript.Shell reads a Chinese-named .lnk back empty.
 */
async function scenarioRepairName(pkg: Packages): Promise<void> {
  currentScenario = "repair-name";
  const sandbox = new Sandbox("repair-name");
  reset(sandbox);
  const [zh, en] = REPAIR_SHORTCUT_NAMES;
  const dir = join(sandbox.dir, "start-menu", "ayanami");
  const entryArgs = (name: string) => shortcut(join(dir, name))?.args;
  process.stdout.write(`\n[${currentScenario}] install ${VERSION_A} in Chinese\n`);
  check(
    "install (zh-CN) exit 0",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"], {}, "zh-CN") === 0,
    sandbox.log(),
  );
  check(
    `a Chinese install writes ${zh}`,
    repairEntries(sandbox).join() === zh,
    repairEntries(sandbox),
  );
  check(`${zh} → atm-setup --repair`, entryArgs(zh) === "--repair", shortcut(join(dir, zh)));
  killAll(sandbox.dir);

  process.stdout.write(`[${currentScenario}] update to ${VERSION_B} in English\n`);
  check(
    "update (en) exit 0",
    runSetup(
      sandbox,
      join(sandbox.install, "atm-setup.exe"),
      ["--update", pkg.b.manifest, "--quiet"],
      {},
      "en",
    ) === 0,
    sandbox.log(),
  );
  await installed(sandbox, VERSION_B, VERSION_A);
  check(
    "the English update keeps the Chinese name, no second entry",
    repairEntries(sandbox).join() === zh,
    repairEntries(sandbox),
  );
  check(
    "the transaction fixed that name at LOCK",
    sandbox.journal()?.repairShortcut === zh,
    sandbox.journal(),
  );
  check(
    "--repair (en) exit 0, still only the Chinese entry",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--repair", "--quiet"], {}, "en") ===
      0 && repairEntries(sandbox).join() === zh,
    { entries: repairEntries(sandbox), log: sandbox.log() },
  );

  process.stdout.write(`[${currentScenario}] both names present\n`);
  copyFileSync(join(dir, zh), join(dir, en));
  check(
    "--repair (en) with both: only the English one is left",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--repair", "--quiet"], {}, "en") ===
      0 && repairEntries(sandbox).join() === en,
    { entries: repairEntries(sandbox), log: sandbox.log() },
  );
  check(
    "a rollback (zh-CN) keeps the existing English name",
    runSetup(
      sandbox,
      join(sandbox.install, "atm-setup.exe"),
      ["--rollback", "--quiet"],
      {},
      "zh-CN",
    ) === 0 && repairEntries(sandbox).join() === en,
    { entries: repairEntries(sandbox), log: sandbox.log() },
  );
  killAll(sandbox.dir);

  process.stdout.write(`[${currentScenario}] none left\n`);
  rmSync(join(dir, en));
  check(
    "--repair (zh-CN) with none: the Chinese name",
    runSetup(
      sandbox,
      join(sandbox.install, "atm-setup.exe"),
      ["--repair", "--quiet"],
      {},
      "zh-CN",
    ) === 0 && repairEntries(sandbox).join() === zh,
    { entries: repairEntries(sandbox), log: sandbox.log() },
  );
  check(`${zh} → atm-setup --repair`, entryArgs(zh) === "--repair", shortcut(join(dir, zh)));
  teardown(sandbox);
}

function hostsUnder(dir: string): Array<{ pid: number; path: string }> {
  return processes(dir).filter((proc) =>
    proc.path.toLowerCase().endsWith("ayanamitaskmanager.exe"),
  );
}

/**
 * The defects of the Codex review (output/peer0519-tmp/review-install.md), each driven
 * through the real binaries: first-install failure (P2-2), a failed undo finished by
 * "ATM 修复" (P1-3), a ROLLBACK_START replay after the host was spawned (P1-7), and a data
 * root inside the install root (P1-6).
 */
async function scenarioReview(pkg: Packages): Promise<void> {
  currentScenario = "review";
  let sandbox = new Sandbox("review-first");
  reset(sandbox);
  process.stdout.write(`\n[${currentScenario}] first install fails at START (P2-2)\n`);
  runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"], {
    ATM_SETUP_FAIL_AT: "START",
  });
  check(
    "first install failing after SWITCH is ABORTED, not ROLLED_BACK",
    sandbox.journal()?.outcome === "ABORTED",
    { journal: sandbox.journal(), log: sandbox.log(5) },
  );
  check(
    "nothing left installed",
    sandbox.pointer() === null && !existsSync(join(sandbox.install, `app-${VERSION_A}`)),
  );
  keepaliveOff(sandbox, "a first install that failed registers nothing");
  teardown(sandbox);

  sandbox = new Sandbox("review-repair");
  reset(sandbox);
  process.stdout.write(`[${currentScenario}] a failed undo, finished by ATM 修复 (P1-3)\n`);
  check(
    "base install",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
  );
  const failed = runSetup(
    sandbox,
    join(sandbox.install, "atm-setup.exe"),
    ["install", pkg.b.manifest, "--quiet", "--retry"],
    { ATM_SETUP_FAIL_AT: "START", ATM_SETUP_FAIL_UNDO: "2" },
  );
  const stuck = sandbox.journal() as (Journal & { undo?: { step: number } }) | null;
  check(
    "undo step 2 failing ends RECOVERY_FAILED (exit 3), state and step kept",
    failed === 3 &&
      stuck?.outcome === "RECOVERY_FAILED" &&
      stuck.state === "UNDO" &&
      stuck.undo?.step === 2,
    { failed, stuck },
  );
  check(
    "every start is refused until a repair (headless route: no message box)",
    runLauncher(sandbox, ["--doctor"]).status === 3,
  );
  check(
    "a new install is refused too",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), [
      "install",
      pkg.b.manifest,
      "--quiet",
      "--retry",
    ]) !== 0 && sandbox.journal()?.outcome === "RECOVERY_FAILED",
  );
  check(
    "ATM 修复 exit 0",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--repair", "--quiet"]) === 0,
    sandbox.log(8),
  );
  check(
    "the repair resumed the undo: ROLLED_BACK, not a fresh COMMITTED record",
    sandbox.journal()?.outcome === "ROLLED_BACK" && sandbox.journal()?.state === "DONE",
    sandbox.journal(),
  );
  check(
    `${VERSION_A} serving again`,
    sandbox.pointer()?.current === VERSION_A &&
      (await until(() => sandbox.serviceVersion() === VERSION_A, 30_000)),
    { pointer: sandbox.pointer(), service: sandbox.serviceVersion() },
  );
  check(`staged app-${VERSION_B} removed`, !existsSync(join(sandbox.install, `app-${VERSION_B}`)));
  check("the undo leaves A=v3", authorityOf(sandbox) === "v3", authorityOf(sandbox));
  keepaliveOn(sandbox, "after the repair finished the undo: ");

  process.stdout.write(
    `[${currentScenario}] killed after ROLLBACK_START spawned the host (P1-7)\n`,
  );
  const died = runSetup(
    sandbox,
    join(sandbox.install, "atm-setup.exe"),
    ["install", pkg.b.manifest, "--quiet", "--retry"],
    { ATM_SETUP_FAIL_AT: "START", ATM_SETUP_DIE_AFTER: "SPAWNED:ROLLBACK_START" },
  );
  check("setup died right after spawning (99)", died === 99, sandbox.log(4));
  // The orphaned host finds the journal unfinished and starts its own --recover; this one
  // races it for the install lock. Either may win — what matters is how the journal ends.
  const recovered = runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), [
    "--recover",
    "--quiet",
  ]);
  check(
    "recovered to ROLLED_BACK (by this --recover or the host's own)",
    (recovered === 4 || sandbox.log(12).includes("INSTALL_LOCK_BUSY")) &&
      (await until(() => sandbox.journal()?.outcome === "ROLLED_BACK", 90_000)),
    { recovered, journal: sandbox.journal(), log: sandbox.log(8) },
  );
  // When the orphan's own --recover wins, the spawned host is its parent, blocked on it: it
  // is replaced at once. Either way exactly one host is left (next check).
  check(
    "the recovery took the spawned host over, or replaced the one waiting on it",
    sandbox.log(12).includes("taking over host") ||
      sandbox.log(12).includes("never served (it started this recovery and waits for it)"),
    sandbox.log(12),
  );
  check(
    `exactly one ${VERSION_A} host, serving`,
    hostsUnder(join(sandbox.install, `app-${VERSION_A}`)).length === 1 &&
      (await until(() => sandbox.serviceVersion() === VERSION_A, 30_000)),
    hostsUnder(sandbox.install),
  );
  keepaliveOn(sandbox, "after the recovery: ");
  teardown(sandbox);

  sandbox = new Sandbox("review-overlap");
  reset(sandbox);
  process.stdout.write(`[${currentScenario}] data root inside the install root (P1-6)\n`);
  const inside = join(sandbox.install, "data");
  const refused = spawnSync(pkg.a.setup, ["install", pkg.a.manifest, "--quiet"], {
    env: { ...sandbox.env(), ATM_DATA_DIR: inside },
    encoding: "utf8",
    windowsHide: true,
    timeout: 60_000,
  });
  check(
    "refused before anything is written",
    refused.status === 1 &&
      refused.stderr.includes("DATA_DIR_OVERLAPS_INSTALL_ROOT") &&
      !existsSync(join(sandbox.install, "app.json")),
    { status: refused.status, err: refused.stderr.slice(0, 200) },
  );
  teardown(sandbox);
}

/**
 * A host that holds the single-instance lock but no lease yet (autostart waiting out
 * `--random-startup-delay`) when an update begins (Codex P1-1). The delay is 0–5 s at
 * random, so rounds repeat until one has setup meet the host while it is still leaseless.
 */
async function scenarioDelayed(pkg: Packages): Promise<void> {
  currentScenario = "delayed";
  const sandbox = new Sandbox("delayed");
  reset(sandbox);
  process.stdout.write(`\n[${currentScenario}] update while a delayed host has no lease yet\n`);
  check(
    "install exit 0",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
  );
  let exercised = false;
  for (let round = 1; round <= 6 && !exercised; round += 1) {
    killAll(sandbox.dir);
    rmSync(join(sandbox.v3, "runtime", "host.json"), { force: true });
    if (sandbox.pointer()?.current !== VERSION_A)
      runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--rollback", "--quiet"]);
    killAll(sandbox.dir);
    // Killed lease holders leave their lease file behind; with it gone, the file's presence
    // alone says a core has come up. serviceVersion() enumerates processes, which takes
    // seconds — longer than the window this scenario is after.
    const lease = join(sandbox.v3, "runtime", "daemon.json");
    rmSync(lease, { force: true });
    spawn(
      join(sandbox.install, "AyanamiTaskManager.exe"),
      ["--background", "--random-startup-delay"],
      {
        env: sandbox.env(),
        stdio: "ignore",
        windowsHide: true,
        detached: true,
      },
    ).unref();
    await until(() => existsSync(join(sandbox.v3, "runtime", "host.json")), 10_000);
    if (existsSync(lease)) continue;
    const before = sandbox.log(400).split("\n").length;
    const code = runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), [
      "install",
      pkg.b.manifest,
      "--quiet",
      "--retry",
    ]);
    const lines = sandbox
      .log(400)
      .split("\n")
      .slice(before - 1);
    // The leaseless case: QUIESCE found exactly one target, the recorded host.
    exercised = lines.some((line) => /quiesce: QUIT delivered=true targets=\[\d+\]$/u.test(line));
    check(`round ${round}: update exit 0`, code === 0, lines.slice(-6));
    check(
      `round ${round}: ${VERSION_B} serving, no ${VERSION_A} host left`,
      (await until(() => sandbox.serviceVersion() === VERSION_B, 30_000)) &&
        hostsUnder(join(sandbox.install, `app-${VERSION_A}`)).length === 0,
      { service: sandbox.serviceVersion(), hosts: hostsUnder(sandbox.install) },
    );
  }
  check("a round met the host while it had no lease", exercised);
  teardown(sandbox);
}

/**
 * Setup run inside a kill-on-close job (an Agent's terminal; an update started by a host the
 * Agent woke). The ATM it starts must leave the job when the job allows it, or it ends the
 * moment the job's owner does. A job that forbids breakaway still gets a committed install.
 */
async function scenarioJob(pkg: Packages): Promise<void> {
  currentScenario = "job";
  const sandbox = new Sandbox("job");
  reset(sandbox);
  process.stdout.write(`\n[${currentScenario}] install from inside a kill-on-close job\n`);
  const inJob = (extra: string[], args: string[]) =>
    spawnSync(jobRunner, [...extra, "--", pkg.a.setup, ...args], {
      env: sandbox.env(),
      encoding: "utf8",
      windowsHide: true,
      timeout: 180_000,
    });
  // 输出特意用管道捕获：装起来的宿主要是还握着它，这里会等满超时，而 status 照样是 0，只有 error 说得出来。
  const finished = (run: ReturnType<typeof inJob>) => run.error === undefined && run.status === 0;
  const install = inJob([], ["install", pkg.a.manifest, "--quiet"]);
  check("install exit 0 (job allows breakaway), captured output closed", finished(install), {
    status: install.status,
    error: install.error?.message,
  });
  // job-runner has exited: its job is closed and everything left inside it is gone.
  await sleep(3_000);
  check(
    "the started ATM outlived the job",
    hostsUnder(join(sandbox.install, `app-${VERSION_A}`)).length === 1 &&
      (await until(() => sandbox.serviceVersion() === VERSION_A, 10_000)),
    hostsUnder(sandbox.install),
  );
  killAll(sandbox.dir);
  runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--uninstall", "--quiet"]);
  await until(() => !existsSync(join(sandbox.install, "app.json")), 60_000);

  reset(sandbox);
  check(
    "install still commits when the job forbids breakaway",
    finished(inJob(["--no-breakaway"], ["install", pkg.a.manifest, "--quiet"])) &&
      sandbox.journal()?.outcome === "COMMITTED",
    sandbox.log(6),
  );
  teardown(sandbox);
}

/** An uninstall that meets a file in use stops short, keeps its barrier, and resumes (P1-2). */
async function scenarioUninstallBusy(pkg: Packages): Promise<void> {
  currentScenario = "uninstall-busy";
  const sandbox = new Sandbox("uninstall-busy");
  reset(sandbox);
  process.stdout.write(`\n[${currentScenario}] uninstall with a file held open\n`);
  check(
    "install exit 0",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
  );
  const busy = join(sandbox.install, `app-${VERSION_A}`, "renderer", "index.html");
  const holder = spawn(
    "powershell.exe",
    powershellArgs(
      "$f = [IO.File]::Open($env:ATM_DRILL_HELD, 'Open', 'Read', 'None'); Start-Sleep -Seconds 120; $f.Close()",
    ),
    { stdio: "ignore", windowsHide: true, env: { ...process.env, ATM_DRILL_HELD: busy } },
  );
  await sleep(1500);
  runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--uninstall", "--quiet"]);
  // The root copy re-runs itself from a temporary copy and returns at once.
  await until(() => !installLockHeld(sandbox) && sandbox.journal()?.kind === "UNINSTALL", 60_000);
  await until(() => !installLockHeld(sandbox), 60_000);
  const journal = sandbox.journal();
  check(
    "stopped short: journal still UNINSTALL (the barrier holds)",
    journal?.kind === "UNINSTALL" && journal.state === "UNINSTALL" && journal.outcome == null,
    journal,
  );
  check("the version pointer went first", sandbox.pointer() === null);
  check("the file in use is still there", existsSync(busy));
  check(
    "the Apps-list entry stays, so the uninstall can be run again",
    regValue(`${sandbox.registry}\\Uninstall\\AyanamiTaskManagerDesktop`, "UninstallString") !==
      null,
  );
  check("atm-setup.exe kept for that", existsSync(join(sandbox.install, "atm-setup.exe")));
  keepaliveOff(sandbox, "it went with the entry points, before the files");
  holder.kill();
  await sleep(1000);
  runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--uninstall", "--quiet"]);
  check(
    "run again: the install root is gone",
    await until(() => !existsSync(sandbox.install), 60_000),
    existsSync(sandbox.install) ? readdirSync(sandbox.install) : null,
  );
  check(
    "and the Apps-list entry with it",
    regValue(`${sandbox.registry}\\Uninstall\\AyanamiTaskManagerDesktop`, "UninstallString") ===
      null,
  );
  // 3.x keeps its data in N; uninstall removes the program, never the data.
  check("user data kept (N)", existsSync(join(sandbox.v3, "data", "atm.sqlite")));
  keepaliveOff(sandbox, "uninstalled");
  teardown(sandbox);
}

function installLockHeld(sandbox: Sandbox): boolean {
  const lock = join(sandbox.install, "state", "install.lock");
  if (!existsSync(lock)) return false;
  try {
    const fd = openSync(lock, "r+");
    closeSync(fd);
    return false;
  } catch {
    return true;
  }
}

/** Setup dies right after persisting each state; the next start (the launcher) recovers. */
async function scenarioFaults(pkg: Packages): Promise<void> {
  currentScenario = "faults";
  const sandbox = new Sandbox("faults");
  reset(sandbox);
  process.stdout.write(`\n[${currentScenario}] base install ${VERSION_A}\n`);
  check(
    "base install",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
    sandbox.log(),
  );
  const expected: Array<[string, "ABORTED" | "ROLLED_BACK" | "COMMITTED"]> = [
    ["STAGE", "ABORTED"],
    ["PROBE", "ABORTED"],
    ["SNAPSHOT", "ABORTED"],
    ["FENCE", "ABORTED"],
    ["QUIESCE", "ABORTED"],
    ["SEAL", "ABORTED"],
    ["SWITCH", "ROLLED_BACK"],
    ["START", "ROLLED_BACK"],
    ["UNDO:2", "ROLLED_BACK"],
    ["COMMIT", "COMMITTED"],
    // The host already holds the lease when setup dies: the next --recover takes over the wait
    // for that same host and commits.
    ["LEASED:START", "COMMITTED"],
    // Right after the spawn: decided below, by who was there first.
    ["SPAWNED:START", "COMMITTED"],
  ];
  for (const [state, planned] of expected) {
    process.stdout.write(`[${currentScenario}] die after ${state}\n`);
    let outcome = planned;
    const kept = existsSync(join(sandbox.install, `app-${VERSION_B}`));
    const before = sandbox.logMark();
    // UNDO:2 = die in the middle of the undo that a failed START started.
    const extra: Record<string, string> =
      state === "UNDO:2"
        ? { ATM_SETUP_FAIL_AT: "START", ATM_SETUP_DIE_AFTER: "UNDO:2" }
        : { ATM_SETUP_DIE_AFTER: state };
    const code = runSetup(
      sandbox,
      join(sandbox.install, "atm-setup.exe"),
      ["install", pkg.b.manifest, "--quiet", "--retry"],
      extra,
    );
    check(`${state}: setup died (99)`, code === 99, { code, log: sandbox.log(4) });
    if (state === "SPAWNED:START") {
      // The host checks its admission right after it is spawned. Setup already gone: it runs its
      // own --recover and waits on it, which must not take over the host waiting on it, so it
      // undoes. Setup still there: the host was admitted, and the next recovery takes it over.
      const orphan = await until(
        () => sandbox.since(before).includes('["--recover", "--quiet"] root='),
        10_000,
      );
      if (orphan) outcome = "ROLLED_BACK";
      process.stdout.write(`    · ${orphan ? "the orphan recovered itself" : "a takeover"}\n`);
    } else
      check(
        `${state}: journal left unfinished`,
        sandbox.journal()?.outcome == null,
        sandbox.journal(),
      );
    const started = (sandbox.journal() as { started?: { pid?: number } } | null)?.started?.pid;
    const recovering = sandbox.logMark();
    // The next ordinary start is what recovers: the launcher's barrier runs --recover.
    // Output captured through pipes: the host the recovery starts must not inherit them,
    // or this call waits until that host exits (it did, ~240 s per round, before the fix).
    // SPAWNED:START: it also waits out the orphan's own recovery, which starts the old version.
    const limit = state === "SPAWNED:START" ? 90 : 20;
    const begun = Date.now();
    const start = runLauncher(sandbox, ["--background"]);
    check(
      `${state}: launcher start exits 0 within ${limit}s (${((Date.now() - begun) / 1000).toFixed(1)}s)`,
      start.status === 0 && Date.now() - begun < limit * 1000,
      { status: start.status, err: start.stderr.slice(0, 200) },
    );
    check(
      `${state}: recovered to ${outcome}`,
      await until(
        () => sandbox.journal()?.state === "DONE" && sandbox.journal()?.outcome === outcome,
        state === "SPAWNED:START" ? 90_000 : 1_000,
      ),
      { journal: sandbox.journal(), log: sandbox.log(6) },
    );
    if (state === "LEASED:START")
      check(
        `${state}: the recovery took over the host that was already there`,
        sandbox.since(recovering).includes(`taking over the wait for host ${started}`) &&
          sandbox.hostPid() === started,
        { started, log: sandbox.since(recovering).slice(-600) },
      );
    const version = outcome === "COMMITTED" ? VERSION_B : VERSION_A;
    check(
      `${state}: app.json.current = ${version}`,
      sandbox.pointer()?.current === version,
      sandbox.pointer(),
    );
    check(
      `${state}: service running ${version}`,
      await until(() => sandbox.serviceVersion() === version, 30_000),
      sandbox.serviceVersion(),
    );
    keepaliveOn(sandbox, `${state}: `);
    if (outcome !== "COMMITTED") {
      check(
        `${state}: app-${VERSION_B} is there exactly if it was before`,
        existsSync(join(sandbox.install, `app-${VERSION_B}`)) === kept,
      );
      check(
        `${state}: root launcher is ${VERSION_A}'s again`,
        readFileSync(join(sandbox.install, "AyanamiTaskManager.exe")).equals(
          readFileSync(
            join(sandbox.install, `app-${VERSION_A}`, "launcher", "AyanamiTaskManager.exe"),
          ),
        ),
      );
    } else {
      check(
        `${state}: back on ${VERSION_A} for the next round`,
        runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), ["--rollback", "--quiet"]) ===
          0 && sandbox.pointer()?.current === VERSION_A,
        sandbox.log(6),
      );
    }
  }
  process.stdout.write(`[${currentScenario}] in-process failures\n`);
  for (const [state, outcome] of [
    ["PROBE", "ABORTED"],
    ["SEAL", "ABORTED"],
    ["START", "ROLLED_BACK"],
  ] as const) {
    const code = runSetup(
      sandbox,
      join(sandbox.install, "atm-setup.exe"),
      ["install", pkg.b.manifest, "--quiet", "--retry"],
      { ATM_SETUP_FAIL_AT: state },
    );
    const journal = sandbox.journal();
    check(`fail at ${state} → ${outcome} (exit ${code})`, journal?.outcome === outcome, {
      journal,
      log: sandbox.log(5),
    });
    check(
      `fail at ${state}: still serving ${VERSION_A}`,
      await until(() => sandbox.serviceVersion() === VERSION_A, 30_000),
      sandbox.serviceVersion(),
    );
    keepaliveOn(sandbox, `fail at ${state}: `);
  }
  const refused = runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), [
    "install",
    pkg.b.manifest,
    "--quiet",
  ]);
  check(
    "a version that failed twice is not retried without --retry",
    refused !== 0 && sandbox.pointer()?.current === VERSION_A,
    { refused, log: sandbox.log(2) },
  );
  teardown(sandbox);
}

/** Every file under `dir` with its hash: two equal listings mean nothing was touched. */
function tree(dir: string): Record<string, string> {
  const out: Record<string, string> = {};
  if (!existsSync(dir)) return out;
  for (const entry of readdirSync(dir, { withFileTypes: true, recursive: true })) {
    const path = join(entry.parentPath, entry.name);
    out[path] = entry.isSymbolicLink() // a junction: `current` in the 2.x root
      ? `link ${readlinkSync(path)}`
      : entry.isDirectory()
        ? "dir"
        : sha256File(path);
  }
  return out;
}

const sameTree = (left: Record<string, string>, right: Record<string, string>) =>
  isDeepStrictEqual(left, right);

/** A 2.x data root as far as 3.x looks at one: the registry with its project list. */
function seedLegacyData(dir: string): void {
  mkdirSync(join(dir, "registry"), { recursive: true });
  const db = new DatabaseSync(join(dir, "registry", "registry.sqlite"));
  try {
    db.exec(
      "CREATE TABLE projects (id TEXT PRIMARY KEY, code TEXT); INSERT INTO projects VALUES ('p', 'DRL');",
    );
  } finally {
    db.close();
  }
}

/** The files of an install from before 3.0. None of them may ever be started. */
function olderLayout(sandbox: Sandbox, kind: "electron" | "2.x"): void {
  const put = (path: string, text: string) => {
    mkdirSync(dirname(join(sandbox.install, path)), { recursive: true });
    writeFileSync(join(sandbox.install, path), text);
  };
  const version = kind === "electron" ? "1.9.0" : "2.0.0";
  put("AyanamiTaskManager.exe", "drill: not a program");
  put(join(`app-${version}`, "AyanamiTaskManager.exe"), "drill: not a program");
  if (kind === "electron") {
    put(join(`app-${version}`, "resources", "app.asar"), "drill");
    put("Update.exe", "drill: not a program");
    put(join("packages", "RELEASES"), "drill");
  } else {
    put(join(`app-${version}`, "runtime", "core.mjs"), "drill");
    put("app.json", JSON.stringify({ current: version, previous: null }));
    put("atm-setup.exe", "drill: not a program");
  }
  const dir = join(sandbox.dir, "desktop");
  mkdirSync(dir, { recursive: true });
  writeShortcut(join(dir, "AyanamiTaskManager.lnk"), {
    target: join(sandbox.install, "AyanamiTaskManager.exe"),
    workdir: join(sandbox.install, `app-${version}`),
    args: "",
  });
  const key = `${sandbox.registry}\\Uninstall\\AyanamiTaskManagerDesktop`;
  reg(["add", key, "/v", "DisplayVersion", "/t", "REG_SZ", "/d", version, "/f"]);
  reg(["add", `${sandbox.registry}\\Run`, "/v", AUMID, "/t", "REG_SZ", "/d", "drill", "/f"]);
}

/**
 * ATM-D-806: 3.x no longer converts 2.x data nor updates those installs. Over an Electron 1.x
 * or a 2.x install every mode refuses and names the last version that can; with nothing but
 * 2.x data neither an install nor a start makes an empty library; and a machine that was
 * converted long ago, the old root still beside it, keeps working.
 */
async function scenarioOlder(pkg: Packages): Promise<void> {
  currentScenario = "older";
  const refused = (sandbox: Sandbox, args: string[]) => {
    const result = spawnSync(pkg.a.setup, [...args, "--quiet"], {
      env: sandbox.env(),
      encoding: "utf8",
      windowsHide: true,
      timeout: 120_000,
    });
    return { status: result.status, stderr: result.stderr.slice(0, 8_000) };
  };
  for (const kind of ["electron", "2.x"] as const) {
    process.stdout.write(`\n[${currentScenario}] every setup mode over an installed ${kind}\n`);
    const sandbox = new Sandbox(`older-${kind === "electron" ? "electron" : "2x"}`);
    reset(sandbox);
    olderLayout(sandbox, kind);
    seedLegacyData(sandbox.data);
    const key = `${sandbox.registry}\\Uninstall\\AyanamiTaskManagerDesktop`;
    const registrations = () => ({
      uninstall: registryValues(key),
      run: registryValues(`${sandbox.registry}\\Run`),
    });
    const before = { files: tree(sandbox.dir), registry: registrations() };
    for (const args of [
      ["install", pkg.a.manifest],
      ["install", pkg.a.manifest, "--force"],
      ["--repair"],
      ["--recover"],
      ["--rollback"],
    ]) {
      const label = args.map((arg) => (arg === pkg.a.manifest ? "<manifest>" : arg)).join(" ");
      const result = refused(sandbox, args);
      check(
        `${kind}: ${label} refuses and says to install ${LAST_CONVERTING_VERSION} first`,
        result.status === 1 &&
          result.stderr.includes("OLDER_INSTALL:") &&
          result.stderr.includes(LAST_CONVERTING_VERSION),
        result,
      );
    }
    const after = { files: tree(sandbox.dir), registry: registrations() };
    check(
      `${kind}: files, shortcut, data root, Uninstall and Run are exactly as they were`,
      sameTree(before.files, after.files) && isDeepStrictEqual(before.registry, after.registry),
      { before: Object.keys(before.files).length, after: Object.keys(after.files).length },
    );
    teardown(sandbox);
  }

  process.stdout.write(`[${currentScenario}] a fresh install next to 2.x data only\n`);
  const sandbox = new Sandbox("older-data");
  reset(sandbox);
  seedLegacyData(sandbox.data);
  const legacy = tree(join(sandbox.data, "registry"));
  const library = join(sandbox.v3, "data", "atm.sqlite");
  // Three times: a refusal over the data is not a failed attempt of the package.
  for (let round = 1; round <= 3; round += 1) {
    const install = refused(sandbox, ["install", pkg.a.manifest]);
    check(
      `install is refused, naming the version that converts (${round})`,
      install.status !== 0 &&
        install.stderr.includes("LEGACY_DATA_ONLY") &&
        install.stderr.includes(LAST_CONVERTING_VERSION),
      { install, log: sandbox.log(6) },
    );
  }
  check("no version is current", sandbox.pointer() === null, sandbox.pointer());
  check("no empty library was made", !existsSync(library));
  check("the 2.x data is untouched", sameTree(legacy, tree(join(sandbox.data, "registry"))));

  process.stdout.write(`[${currentScenario}] 3.x installed, the old 2.x root beside it\n`);
  rmSync(join(sandbox.data, "registry"), { recursive: true, force: true });
  check(
    "the same package installs once the data is dealt with, without --retry",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
    sandbox.log(),
  );
  await installed(sandbox, VERSION_A, null);
  killAll(sandbox.dir);
  seedLegacyData(sandbox.data);
  const beside = tree(join(sandbox.data, "registry"));
  check("launcher start exits 0", runLauncher(sandbox, ["--background"]).status === 0);
  check(
    `${VERSION_A} serves with the old root beside it`,
    await until(() => sandbox.serviceVersion() === VERSION_A, 30_000),
    sandbox.serviceVersion(),
  );
  check("the old root is untouched", sameTree(beside, tree(join(sandbox.data, "registry"))));

  process.stdout.write(`[${currentScenario}] update over a broken 3.x manifest, 2.x beside it\n`);
  killAll(sandbox.dir);
  mkdirSync(join(sandbox.v3, "data", "artifacts", "drill"), { recursive: true });
  writeFileSync(join(sandbox.v3, "data", "artifacts", "drill", "a.txt"), "drill");
  const manifestPath = join(sandbox.v3, "conversion.json");
  const manifest = readFileSync(manifestPath);
  writeFileSync(manifestPath, "{half");
  const updateState = () => ({
    v3: tree(sandbox.v3),
    data: tree(join(sandbox.data, "registry")),
    pointer: readFileSync(join(sandbox.install, "app.json"), "utf8"),
    launcher: sha256File(join(sandbox.install, "AyanamiTaskManager.exe")),
    uninstall: registryValues(`${sandbox.registry}\\Uninstall\\AyanamiTaskManagerDesktop`),
  });
  const beforeUpdate = updateState();
  for (let round = 1; round <= 2; round += 1) {
    const mark = sandbox.logMark();
    const code = runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), [
      "install",
      pkg.b.manifest,
      "--quiet",
    ]);
    check(
      `the update is refused before the switch (${round})`,
      code !== 0 &&
        sandbox.since(mark).includes("V3_DATA_UNTRUSTED") &&
        !sandbox.since(mark).includes("SWITCH"),
      { code, log: sandbox.since(mark).slice(-800) },
    );
  }
  check(
    "library, attachments, manifest, authority, 2.x data and the installed version are as before",
    isDeepStrictEqual(beforeUpdate, updateState()),
  );
  writeFileSync(manifestPath, manifest);
  check(
    "with the manifest back the same update goes through, without --retry",
    runSetup(sandbox, join(sandbox.install, "atm-setup.exe"), [
      "install",
      pkg.b.manifest,
      "--quiet",
    ]) === 0 && sandbox.pointer()?.current === VERSION_B,
    sandbox.log(),
  );
  check(
    `${VERSION_B} serves the same library`,
    (await until(() => sandbox.serviceVersion() === VERSION_B, 30_000)) &&
      readFileSync(manifestPath).equals(manifest),
    sandbox.serviceVersion(),
  );

  process.stdout.write(`[${currentScenario}] 3.x installed, only the 2.x data left\n`);
  killAll(sandbox.dir);
  // 刚停下的服务要一会儿才放开文件。Node 24 的 rmSync 在 Windows 上不等就放弃，maxRetries 只对异步的 rm 有用。
  await rm(sandbox.v3, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  check("the user's start exits 0", userStartOffDesktop(sandbox) === 0);
  const hostLog = () => {
    const path = join(sandbox.v3, "logs", "host.log");
    return existsSync(path) ? readFileSync(path, "utf8") : "";
  };
  check(
    "the host stops at the 2.x data",
    await until(() => hostLog().includes("LEGACY_DATA_ONLY"), 30_000),
    hostLog().slice(-800),
  );
  check("it does not serve", sandbox.serviceVersion() === null, sandbox.serviceVersion());
  check("no empty library was made by the start", !existsSync(library));
  check("the 2.x data is still untouched", sameTree(beside, tree(join(sandbox.data, "registry"))));

  process.stdout.write(`[${currentScenario}] rollback to a 2.x previous\n`);
  killAll(sandbox.dir);
  const pointerPath = join(sandbox.install, "app.json");
  writeFileSync(pointerPath, JSON.stringify({ current: VERSION_B, previous: "2.0.0" }));
  const registered = () => ({
    uninstall: registryValues(`${sandbox.registry}\\Uninstall\\AyanamiTaskManagerDesktop`),
    run: registryValues(`${sandbox.registry}\\Run`),
  });
  // Not the whole sandbox: the killed host's browser processes may still hold files in its cache.
  const touched = () => ({ ...tree(sandbox.install), ...tree(sandbox.data) });
  const beforeRollback = { files: touched(), registry: registered() };
  const back = refused(sandbox, ["--rollback"]);
  check(
    "rollback to 2.x is refused",
    back.status !== 0 && back.stderr.includes("ROLLBACK_TO_OLDER:"),
    back,
  );
  check(
    "nothing was written, the setup log included",
    sameTree(beforeRollback.files, touched()) &&
      isDeepStrictEqual(beforeRollback.registry, registered()),
    sandbox.pointer(),
  );
  teardown(sandbox);
}

/**
 * Codex r2 P2-6: a RECOVERY_FAILED record the first implementation wrote (state DONE, undo
 * progress kept). With its undo progress, ATM 修复 converts it and finishes the undo; without,
 * it refuses and leaves the barrier in place — never a fresh COMMITTED record.
 */
async function scenarioLegacyRecord(pkg: Packages): Promise<void> {
  currentScenario = "legacy-record";
  const sandbox = new Sandbox("legacy-record");
  reset(sandbox);
  const setup = join(sandbox.install, "atm-setup.exe");
  const journalPath = join(sandbox.install, "state", "install.json");
  process.stdout.write(`\n[${currentScenario}] base install, then an undo that fails\n`);
  check(
    "base install",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
  );
  const failUndo = (): Record<string, unknown> | null => {
    runSetup(sandbox, setup, ["install", pkg.b.manifest, "--quiet", "--retry"], {
      ATM_SETUP_FAIL_AT: "START",
      ATM_SETUP_FAIL_UNDO: "2",
    });
    const journal = sandbox.journal();
    if (journal?.outcome !== "RECOVERY_FAILED" || journal.state !== "UNDO") return null;
    // What the first implementation wrote: the same record, closed as DONE.
    const old = { ...(JSON.parse(readFileSync(journalPath, "utf8")) as object), state: "DONE" };
    writeFileSync(journalPath, `${JSON.stringify(old, null, 2)}\n`);
    return old as Record<string, unknown>;
  };

  process.stdout.write(`[${currentScenario}] an old record with its undo progress\n`);
  const old = failUndo();
  check("old-format RECOVERY_FAILED record in place", old !== null, sandbox.journal());
  check("starts are refused (3)", runLauncher(sandbox, ["--doctor"]).status === 3);
  check("ATM 修复 exit 0", runSetup(sandbox, setup, ["--repair", "--quiet"]) === 0, sandbox.log(8));
  check(
    "the old record was resumed: ROLLED_BACK under its own id, not a fresh COMMITTED",
    sandbox.journal()?.id === old?.id &&
      sandbox.journal()?.outcome === "ROLLED_BACK" &&
      sandbox.journal()?.state === "DONE",
    sandbox.journal(),
  );
  check(
    `${VERSION_A} serving again, app-${VERSION_B} removed`,
    sandbox.pointer()?.current === VERSION_A &&
      (await until(() => sandbox.serviceVersion() === VERSION_A, 30_000)) &&
      !existsSync(join(sandbox.install, `app-${VERSION_B}`)),
    { pointer: sandbox.pointer(), service: sandbox.serviceVersion() },
  );

  process.stdout.write(`[${currentScenario}] an old record that does not say where it failed\n`);
  const bare = failUndo();
  check("old-format record in place", bare !== null, sandbox.journal());
  delete bare?.undo;
  writeFileSync(journalPath, `${JSON.stringify(bare, null, 2)}\n`);
  const before = readFileSync(journalPath);
  const refused = spawnSync(setup, ["--repair", "--quiet"], {
    env: sandbox.env(),
    encoding: "utf8",
    windowsHide: true,
    timeout: 120_000,
  });
  check(
    "ATM 修复 refuses with the manual steps",
    refused.status !== 0 && refused.stderr.includes("REPAIR_MANUAL_REQUIRED"),
    { status: refused.status, err: refused.stderr.slice(0, 300) },
  );
  check("the failed record is left exactly as it was", readFileSync(journalPath).equals(before));
  check("starts are still refused (3)", runLauncher(sandbox, ["--doctor"]).status === 3);
  teardown(sandbox);
}

/**
 * Codex r2 P2-3: an uninstall paused right after it released the install lock while a new
 * install runs in that gap. The uninstall's remaining work must not delete the new
 * install's atm-setup.exe or journal.
 */
async function scenarioUninstallRace(pkg: Packages): Promise<void> {
  currentScenario = "uninstall-race";
  const sandbox = new Sandbox("uninstall-race");
  reset(sandbox);
  const pause = join(sandbox.dir, "pause");
  process.stdout.write(`\n[${currentScenario}] install, uninstall paused after its lock\n`);
  check(
    "install exit 0",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
  );
  // Run from the package (outside the root), so it runs in place with the fault variable.
  const uninstall = spawn(pkg.a.setup, ["--uninstall", "--quiet"], {
    env: sandbox.env({ ATM_SETUP_PAUSE_UNLOCKED: pause }),
    stdio: "ignore",
    windowsHide: true,
  });
  check(
    "the uninstall reached the gap after its lock",
    await until(() => existsSync(join(pause, "paused")), 90_000),
  );
  check(
    "atm-setup.exe and the journal were removed while it held the lock",
    !existsSync(join(sandbox.install, "atm-setup.exe")) &&
      !existsSync(join(sandbox.install, "state", "install.json")),
    existsSync(sandbox.install) ? readdirSync(sandbox.install) : null,
  );
  process.stdout.write(`[${currentScenario}] a new install in the gap\n`);
  check(
    "new install exit 0",
    runSetup(sandbox, pkg.a.setup, ["install", pkg.a.manifest, "--quiet"]) === 0,
    sandbox.log(6),
  );
  const journal = sandbox.journal();
  writeFileSync(join(pause, "resume"), "drill");
  check("the paused uninstall finished", await until(() => uninstall.exitCode !== null, 60_000));
  check(
    "the new install's atm-setup.exe survived",
    existsSync(join(sandbox.install, "atm-setup.exe")),
    existsSync(sandbox.install) ? readdirSync(sandbox.install) : null,
  );
  check(
    "the new install's journal survived",
    journal !== null &&
      sandbox.journal()?.id === journal.id &&
      sandbox.journal()?.outcome === "COMMITTED",
    { before: journal, after: sandbox.journal() },
  );
  check(
    `the new install still works (${VERSION_A})`,
    sandbox.pointer()?.current === VERSION_A && runLauncher(sandbox, ["--doctor"]).status === 0,
    sandbox.pointer(),
  );
  teardown(sandbox);
}

function authorityOf(sandbox: Sandbox): string | null {
  const path = join(sandbox.v3, "authority.json");
  if (!existsSync(path)) return null;
  return String((JSON.parse(readFileSync(path, "utf8")) as Record<string, unknown>).authority);
}

/** What the drill actually installed (package A). */
function drillBinaries(): Record<string, unknown> {
  const app = join(drillRoot, `package-${VERSION_A}`, `app-${VERSION_A}`);
  return existsSync(app) ? binariesOf(app) : {};
}

async function main(): Promise<void> {
  const only = process.argv.includes("--only")
    ? process.argv[process.argv.indexOf("--only") + 1]!.split(",")
    : null;
  const pkg = packages(process.argv.includes("--rebuild-packages"));
  // 开窗的那一步在隐藏桌面上（userStartOffDesktop）：桌面攥到演练结束。
  const desktop = await holdHiddenDesktop(root);
  const scenarios: Array<[string, (pkg: Packages) => Promise<void>]> = [
    ["lifecycle", scenarioLifecycle],
    ["update", scenarioUpdate],
    ["repair-name", scenarioRepairName],
    ["review", scenarioReview],
    ["delayed", scenarioDelayed],
    ["job", scenarioJob],
    ["uninstall-busy", scenarioUninstallBusy],
    ["faults", scenarioFaults],
    ["older", scenarioOlder],
    ["legacy-record", scenarioLegacyRecord],
    ["uninstall-race", scenarioUninstallRace],
    ["keepalive", scenarioKeepalive],
  ];
  for (const [name, run] of scenarios) if (!only || only.includes(name)) await run(pkg);
  // A scenario that ran without a single check skipped itself (an empty filter once did):
  // that is a failure, not a pass.
  for (const [name] of scenarios)
    if ((!only || only.includes(name)) && !results.some((result) => result.scenario === name)) {
      currentScenario = name;
      check(`${name}: ran at least one check`, false);
    }
  const failed = results.filter((result) => !result.passed);
  const report = {
    at: new Date().toISOString(),
    passed: failed.length === 0,
    total: results.length,
    failed: failed.length,
    results,
    // B1: crash → back = trigger wait (≤ the task's PT5M) + decision + start → healthy.
    keepalive: { triggerWaitMaxMs: 5 * 60_000, recoveries },
    // Candidate binding (L6): the drill packages carry the release host, launcher, CLI and shim
    // from target/release; their setup is the drill build, which assemble-release does not compare.
    binaries: drillBinaries(),
  };
  writeFileSync(join(drillRoot, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  process.stdout.write(
    `\n${results.length - failed.length}/${results.length} checks passed → ${join(drillRoot, "report.json")}\n`,
  );
  process.exitCode = failed.length === 0 ? 0 : 1;
  desktop.release();
}

await main();
