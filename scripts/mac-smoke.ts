/**
 * Mac 包的真机检查：用安装脚本装 output/package-mac 里的包，把装好的程序从头用到卸载。
 *
 *   pnpm exec tsx scripts/package-mac.ts
 *   pnpm exec tsx scripts/mac-smoke.ts
 *
 * 数据都在 output/mac-smoke 下（截图、程序的日志也在那里）。程序会真的装进「应用程序」、装上登录项，最后卸载；
 * 已经装过 ATM 的 Mac 上不跑。CI 上最后再用默认的数据位置装一遍，看给 Agent 的文档落在哪。
 * 关窗用真的 Cmd+W，按钮也是真的按：自己电脑上跑时，系统会问要不要让「终端」控制电脑。
 */
import { type ChildProcessWithoutNullStreams, spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { connect } from "node:net";
import { homedir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { withLanguage } from "./language-env.js";
import { BUNDLE_ID } from "./package-mac.js";

const packages = resolve("output/package-mac");
const output = resolve("output/mac-smoke");
const installer = join(packages, "install-mac.sh");
const dataRoot = join(output, "N");
const sandbox = withLanguage({
  ...process.env,
  ATM3_DATA_DIR: dataRoot,
  ATM_DATA_DIR: join(output, "L"),
});
/** 用户自己的终端：没有 ATM 的变量。 */
const plain = withLanguage(process.env, "user");
const support = join(homedir(), "Library", "Application Support");
const plist = join(homedir(), "Library", "LaunchAgents", `${BUNDLE_ID}.plist`);
const job = `gui/${process.getuid!()}/${BUNDLE_ID}`;
const appIn = (folder: string) => join(folder, "AyanamiTaskManager.app");
const installed = () => [appIn("/Applications"), appIn(join(homedir(), "Applications"))];

type Env = NodeJS.ProcessEnv;

/** 每一条都该很快做完：不肯退出的第二个实例也算错。 */
function sh(command: string, args: string[], env: Env = sandbox): string {
  const result = spawnSync(command, args, { encoding: "utf8", env, timeout: 60_000 });
  // 超时用 SIGTERM 结束它，程序会照常以 0 退出：看 error。
  if (result.error || result.status !== 0)
    throw new Error(
      `${command} ${args.join(" ")} 退出 ${result.status}：${result.stdout}${result.stderr}`,
    );
  return result.stdout.trim();
}

function check(name: string, ok: unknown, detail: unknown = ""): void {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}`);
  if (!ok)
    throw new Error(`${name}：${typeof detail === "string" ? detail : JSON.stringify(detail)}`);
}

async function until<T>(
  name: string,
  seconds: number,
  read: () => T | Promise<T>,
): Promise<NonNullable<T>> {
  for (let left = seconds * 5; ; left -= 1) {
    const value = await read();
    if (value) {
      console.log(`ok   ${name}`);
      return value;
    }
    if (left <= 0) throw new Error(`等了 ${seconds} 秒：${name}`);
    await delay(200);
  }
}

function read(path: string): string {
  return existsSync(path) ? readFileSync(path, "utf8") : "";
}

/** 正在服务的那个进程；没有在服务是 null。 */
function serving(root = dataRoot): number | null {
  const text = read(join(root, "runtime", "daemon.json"));
  return text ? (JSON.parse(text) as { pid: number }).pid : null;
}

const hostLog = (root = dataRoot) => read(join(root, "logs", "host.log"));
const count = (line: string) => hostLog().split(line).length - 1;

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

/** 这个程序此刻在屏幕上的窗口（菜单栏图标那一层不算）。 */
function windows(): Array<{ width: number; height: number }> {
  const script = `
    ObjC.import("CoreGraphics");
    const list = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(17, 0)));
    JSON.stringify(list
      .filter((w) => w.kCGWindowOwnerName === "AyanamiTaskManager" && w.kCGWindowLayer === 0)
      .map((w) => ({ width: w.kCGWindowBounds.Width, height: w.kCGWindowBounds.Height })));`;
  return JSON.parse(sh("osascript", ["-l", "JavaScript", "-e", script])) as Array<{
    width: number;
    height: number;
  }>;
}

const screenshot = (name: string) => sh("screencapture", ["-x", join(output, `${name}.png`)]);
const tell = (script: string) => sh("osascript", ["-e", script]);

/** 按窗口里的一个按钮；还没画出来、按不了就等它。 */
async function press(name: string): Promise<void> {
  const script = `
    tell application "System Events" to tell process "AyanamiTaskManager"
      set everything to entire contents of window 1
      repeat with each in everything
        set found to contents of each
        try
          if role of found is "AXButton" and name of found is "${name}" and enabled of found then
            click found
            return "pressed"
          end if
        end try
      end repeat
    end tell`;
  await until(`按下「${name}」`, 30, () => tell(script) === "pressed");
}

/** 菜单栏图标旁的字。 */
const badge = () =>
  tell(
    'tell application "System Events" to get title of menu bar item 1 of menu bar 2 of process "AyanamiTaskManager"',
  );

/** 装好的包里的 MCP 桥，说 stdio 上的 JSON-RPC。 */
class Bridge {
  private readonly child: ChildProcessWithoutNullStreams;
  private readonly waiting = new Map<number, (message: { result?: unknown }) => void>();
  private next = 1;

  constructor(app: string, profile: "core" | "memory") {
    const exe = join(app, "Contents", "MacOS", "atm-mcp");
    this.child = spawn(exe, ["--profile", profile], { env: sandbox });
    createInterface({ input: this.child.stdout }).on("line", (line) => {
      const message = JSON.parse(line) as { id?: number; result?: unknown };
      if (message.id !== undefined) this.waiting.get(message.id)?.(message);
    });
  }

  static async open(app: string, profile: "core" | "memory"): Promise<Bridge> {
    const bridge = new Bridge(app, profile);
    await bridge.call("initialize", {
      protocolVersion: "2025-06-18",
      capabilities: {},
      clientInfo: { name: "mac-smoke", version: "1" },
    });
    return bridge;
  }

  async call(method: string, params: unknown): Promise<unknown> {
    const id = this.next++;
    const answer = new Promise<{ result?: unknown }>((done) => this.waiting.set(id, done));
    this.child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    const message = await Promise.race([
      answer,
      delay(90_000).then(() => Promise.reject(new Error(`${method} 90 秒没有回答`))),
    ]);
    if (message.result === undefined) throw new Error(`${method}：${JSON.stringify(message)}`);
    return message.result;
  }

  async tool(name: string, args: Record<string, unknown>): Promise<Record<string, unknown>> {
    const result = (await this.call("tools/call", { name, arguments: args })) as {
      isError?: boolean;
      structuredContent: Record<string, unknown>;
    };
    if (result.isError) throw new Error(`${name}：${JSON.stringify(result.structuredContent)}`);
    return result.structuredContent;
  }

  close(): void {
    this.child.stdin.end();
  }
}

const install = (env: Env = sandbox) => {
  const archive = readdirSync(packages).find((name) => name.endsWith(".tar.gz"));
  if (!archive) throw new Error("先运行 scripts/package-mac.ts");
  console.log(sh("bash", [installer, "--file", join(packages, archive)], env));
  return installed().find((app) => existsSync(app))!;
};

async function visible(name: string, shown: boolean): Promise<void> {
  await until(`${name}：窗口${shown ? "在屏幕上" : "不在屏幕上"}`, 20, () =>
    shown ? windows().length === 1 : windows().length === 0,
  );
}

/** 存一条密钥要用本机的钥匙：钥匙打不开时服务会拒绝，命令不以 0 退出。 */
function storesSecret(app: string, name: string): void {
  const atm = join(app, "Contents", "MacOS", "atm");
  const args = ["secret", "set", name, "--from-env", "SMOKE_VALUE", "--json"];
  const saved = sh(atm, args, { ...sandbox, SMOKE_VALUE: `value of ${name}` });
  check(`密钥库存得进 ${name}`, (JSON.parse(saved) as { name?: string }).name === name, saved);
}

/** 知识库页面：下载的文件落进「下载」；界面自己的写入也走得通（操作号要安全来源才生成得出来）。 */
async function usesKnowledge(app: string, session: unknown): Promise<void> {
  const memory = await Bridge.open(app, "memory");
  await memory.tool("atm_knowledge_save", {
    session,
    slug: "mac-smoke",
    title: "导出",
    summary: "从知识库页面导出",
    body_markdown: "正文\n",
  });
  memory.close();
  const file = join(homedir(), "Downloads", "mac-smoke.md");
  rmSync(file, { force: true });
  for (const button of ["工作区", "知识库", "导出 Markdown"]) await press(button);
  await until("导出的文件在「下载」里", 20, () => read(file).endsWith("正文\n"));
  rmSync(file);
  // 归档写成了，按钮才会变成「恢复条目」。
  for (const button of ["归档条目", "恢复条目"]) await press(button);
}

/** 地址里不写端口就是默认的那个。 */
const reachable = (address: string) =>
  new Promise<boolean>((done) => {
    const [host = "", port = "8790"] = address.split(":");
    const socket = connect({ host, port: Number(port), timeout: 3000 });
    const end = (ok: boolean) => {
      socket.destroy();
      done(ok);
    };
    socket.on("connect", () => end(true));
    socket.on("timeout", () => end(false));
    socket.on("error", () => end(false));
  });

/** 当主机：另一台照着窗口上的地址连得过来。给出这个地址。 */
async function hostsTheOther(): Promise<string> {
  for (const button of ["设置", "让另一台电脑连到这台", "复制地址"]) await press(button);
  const address = await until(
    "地址复制好了",
    10,
    () => /^\S+\.local(:\d+)?$/u.exec(sh("pbpaste", []))?.[0],
  );
  await until("照窗口上的地址连得上", 20, () => reachable(address));
  screenshot("2-hosting");
  return address;
}

/** Agent 停下来等用户时窗口多半关着：要看得出来。 */
async function asksTheUser(agent: Bridge, session: unknown): Promise<void> {
  const { refs } = await agent.tool("atm_task_create", {
    session,
    items: [{ title: "选一个方案", status: "IN_PROGRESS" }],
  });
  const [task_key] = Object.values(refs as Record<string, string>);
  const patch = { session, task_key };
  await agent.tool("atm_task_patch", {
    ...patch,
    operation: "wait_user",
    waiting_for: "选 A 还是 B",
  });
  await until("菜单栏图标旁有等你的任务数", 10, () => badge() === "1");
  await until("发了系统通知", 10, () => count("notification posted") === 1);
  screenshot("3-waiting");
  await agent.tool("atm_task_patch", { ...patch, operation: "complete", evidence: ["选了 A"] });
  await until("不等了数字就没了", 10, () => badge() === "");
}

async function everyday(app: string): Promise<void> {
  const exe = join(app, "Contents", "MacOS", "AyanamiTaskManager");
  const pid = await until("服务起来了", 60, serving);
  check("是登录项起的那一个", sh("launchctl", ["print", job]).includes(`pid = ${pid}`));
  await until("页面画好、窗口打开", 40, () => count("window shown") === 1);
  await until("页面从服务拿到了数据", 20, () => count("the window is talking to the service") > 0);
  const [window] = windows();
  // 想要 1280×800；屏幕小时系统会把它收进屏幕里（CI 的屏幕是 1024×768）。
  check("窗口的大小", window && window.width >= 1000 && window.height >= 640, windows());
  await delay(3000);
  screenshot("1-window");

  const link = process.env
    .PATH!.split(delimiter)
    .concat(join(homedir(), ".local", "bin"))
    .map((folder) => join(folder, "atm"))
    .find((file) => existsSync(file) && lstatSync(file).isSymbolicLink());
  check("atm 链到了 PATH 上", link && realpathSync(link) === join(app, "Contents/MacOS/atm"), link);
  check("atm status 连得上", sh(link!, ["status", "--json"]).includes('"'));
  storesSecret(app, "SMOKE_FIRST");

  const project = join(output, "project");
  mkdirSync(project, { recursive: true });
  sh("git", ["init", "-q", project]);
  const agent = await Bridge.open(app, "core");
  const begun = await agent.tool("atm_begin", { cwd: project, allow_project_create: true });
  const { session } = begun;
  check("Agent 经包里的 atm-mcp 开了工", session, begun);
  await usesKnowledge(app, session);
  const address = await hostsTheOther();

  tell('tell application "System Events" to keystroke "w" using command down');
  await visible("Cmd+W 之后", false);
  check("关掉窗口，服务照常", serving() === pid && alive(pid));
  await agent.tool("atm_brief", { session });
  await asksTheUser(agent, session);

  sh(exe, ["--background", "--agent-wake"]);
  await delay(1500);
  check("后台的第二次启动不开窗口", windows().length === 0);
  sh(exe, []);
  await visible("第二次启动之后", true);
  check("没有起第二个", serving() === pid && sh("pgrep", ["-f", `^${exe}`]) === String(pid));
  tell('tell application "System Events" to keystroke "w" using command down');
  await visible("再关一次", false);
  sh("open", [app]);
  await visible("再次打开程序之后", true);
  screenshot("4-reopened");

  process.kill(pid, "SIGTERM");
  await until("SIGTERM 之后退干净", 20, () => !alive(pid) && serving() === null);
  await delay(12_000);
  check("正常退出后系统不会再拉起来", serving() === null);

  await agent.tool("atm_brief", { session });
  const woken = serving()!;
  check("Agent 把它叫醒了", woken !== pid && alive(woken));
  check("叫醒时不开窗口", windows().length === 0);
  agent.close();
  sh("open", [app]);
  await visible("叫醒之后打开", true);
  tell(`tell application id "${BUNDLE_ID}" to quit`);
  await until("系统叫它退出时退干净", 20, () => !alive(woken) && serving() === null);

  sh("launchctl", ["kickstart", job]);
  const crashed = await until("登录项起了它", 30, serving);
  process.kill(crashed, "SIGKILL");
  await until("崩溃后系统把它拉起来", 40, () => {
    const now = serving();
    return now !== crashed && now !== null && alive(now);
  });
  await until("另一台仍然连得上", 20, () => reachable(address));
}

/** 安装失败时说的话。 */
function refused(env: Env): string {
  try {
    install(env);
    return "";
  } catch (error) {
    return String(error);
  }
}

/** 新程序换不上（比如系统不让「终端」改别的程序）：说清楚，原来的接着跑。 */
async function blockedUpgrade(app: string): Promise<void> {
  const bin = join(output, "bin");
  mkdirSync(bin, { recursive: true });
  const env = { ...sandbox, PATH: `${bin}${delimiter}${sandbox.PATH}` };
  for (const [what, blocked] of [
    ["移不走原来的程序", app],
    ["放不进新的程序", "*/.atm-install.*/AyanamiTaskManager.app"],
  ] as const) {
    const mv = `#!/bin/sh\ncase "$1" in ${blocked}) exit 1 ;; esac\nexec /bin/mv "$@"\n`;
    writeFileSync(join(bin, "mv"), mv, { mode: 0o755 });
    const before = serving();
    const said = refused(env);
    check(`${what}时说清楚`, said.includes("已重新打开原来的版本"), said);
    await until("原来的又跑起来了", 60, () => {
      const now = serving();
      return now === before ? null : now;
    });
  }
  // 连原来的也放不回去：它是唯一一份，不能跟着临时目录一起清掉。
  writeFileSync(
    join(bin, "mv"),
    '#!/bin/sh\ncase "$1" in */.atm-install.*) exit 1 ;; esac\nexec /bin/mv "$@"\n',
  );
  const said = refused(env);
  const kept = /它在 (\S+\/old\.app)/u.exec(said)?.[1];
  check("放不回去时原来的程序还在", kept && existsSync(kept), said);
  renameSync(kept!, app);
  rmSync(dirname(kept!), { recursive: true });
  sh("open", [app]);
  await until("移回去就能打开", 60, serving);
}

async function upgradeAndUninstall(app: string): Promise<void> {
  const before = serving()!;
  sh(join(app, "Contents", "MacOS", "AyanamiTaskManager"), ["--login-item", "off"]);
  install();
  const after = await until("升级后服务又起来了", 60, () => {
    const now = serving();
    return now === before ? null : now;
  });
  check("关掉过的登录时启动没有被打开", !existsSync(plist));
  storesSecret(app, "SMOKE_UPGRADED");
  console.log(sh("bash", [installer, "--uninstall"]));
  check("卸载时先停了程序", !alive(after));
  check(
    "程序、登录项、命令都没了",
    !installed().some(existsSync) &&
      !existsSync(plist) &&
      spawnSync("launchctl", ["print", job]).status !== 0 &&
      !existsSync(join(homedir(), ".local", "bin", "atm")),
  );
  check("数据留着", existsSync(join(dataRoot, "data", "atm.sqlite")), readdirSync(dataRoot));
}

/** 用户第一次装：什么环境变量都没有。只在用完就扔的 CI 机器上跑。 */
async function firstRun(): Promise<void> {
  const root = join(support, "AyanamiTaskManager3");
  install(plain);
  await until("第一次启动", 60, () => serving(root));
  const guide = join(support, "AyanamiTaskManager", "ATM_AGENT_GUIDE.md");
  const text = await until("给 Agent 的说明书装好了", 30, () => read(guide));
  check("说明书里没有 Windows 的路径", !/%\w+%|\.exe\b/u.test(text));
  await until("窗口", 40, () => hostLog(root).includes("window shown"));
  await delay(3000);
  screenshot("5-first-run");
  sh("bash", [installer, "--uninstall"], plain);
}

async function main(): Promise<void> {
  if (installed().some(existsSync) || existsSync(plist))
    throw new Error("这台 Mac 上已经装了 ATM，不在这里做检查。");
  rmSync(output, { recursive: true, force: true });
  mkdirSync(output, { recursive: true });
  // 先看中文界面；卸载会清掉这一项，第一次启动那一遍就跟着系统语言。
  sh("defaults", ["write", BUNDLE_ID, "AppleLanguages", "-array", "zh-Hans"]);
  try {
    const app = install();
    await everyday(app);
    await blockedUpgrade(app);
    await upgradeAndUninstall(app);
    if (process.env.CI) await firstRun();
  } catch (error) {
    spawnSync("screencapture", ["-x", join(output, "failure.png")]);
    console.log(hostLog());
    // 失败时也不留下装着的程序。
    if (installed().some(existsSync))
      spawnSync("bash", [installer, "--uninstall"], { env: sandbox, stdio: "inherit" });
    throw error;
  }
  console.log(`通过。截图与日志在 ${output}`);
}

await main();
