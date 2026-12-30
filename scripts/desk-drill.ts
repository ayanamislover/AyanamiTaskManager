/**
 * 多台电脑同步的接力演练（ADR-019 WI-15 最小，ATM-D-796）：两个隔离的宿主实例 + 本机的 atm-relay，经真界面走一遍
 *
 *   A 开启 → B 加入 → B 建任务并完成 → A 看到 → 中继停掉（两边离线）各改一处、同一个任务的标题两边都改 →
 *   中继回来、两边立即同步 → 结果一致、冲突有记录 → B 退出（之后 B 的修改不再到 A）。
 *
 * - A 是 smoke 构建的原生宿主（`AyanamiTaskManager.exe --features smoke`，源码布局），界面是它自己的 WebView，
 *   经 CDP 驱动；数据根全在 output/desk-drill/run/a-* 下（ATM_DATA_DIR、ATM3_DATA_DIR、LOCALAPPDATA、APPDATA 都指进去）。
 * - B 是 atm-core-e2e（与宿主同一个运行时库 `atm_runtime::start`：Agent HTTP、调度器、手机同步与多台电脑同步都是
 *   真的），界面是 Vite 里的同一套 renderer，经 ui-bridge 以 User 身份进来；数据根在 output/desk-drill/run/b 下。
 *   为什么不是两个 smoke 宿主：两个宿主在同一台机器上都按计算机名登记进名册，第二台加入会被当成重名
 *   （`DESK_NAME_TAKEN`），而界面没有改名入口；atm-core-e2e 的本机名是固定的「ATM e2e」。
 * - 中继是仓库里的 atm-relay，在这个进程里起在 127.0.0.1 上，token 只在内存里（不落盘、不打印）。
 * - 配对码只在内存里从 A 的屏幕读出、填进 B 的输入框；截图时遮住，不打印。
 *
 * 用法：`pnpm exec tsx scripts/desk-drill.ts`（先 `cargo build --locked -p atm-host --features smoke`，目标目录
 * `apps/desktop/native/target-smoke`；ATM_SMOKE_HOST_EXE 可改指别的 smoke 构建）。截图与 report.json 在
 * output/desk-drill/ 下（目录布局见 desk-drill-layout.ts；`output/drill/` 是安装演练的，一个字节都不碰）。
 * 只结束自己拉起的进程。
 *
 * 配对码与中继 token 只在内存里：输入框用 DOM 直接赋值（Playwright 的 `fill` 会把值写进调用日志与报错），
 * 中断时的报错先抹掉已知秘密与任何 `atmd1:` 码再打印，失败截图先清屏、核对屏上没有码、再加遮罩才拍。
 */
import "./test-windows.js";
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { chromium, type Browser, type Locator, type Page } from "@playwright/test";
import { startRelay, type RunningRelay } from "../apps/relay/src/server.js";
import {
  DEFAULT_APP_ID,
  DEFAULT_APP_NAME,
  createApp,
  createToken,
} from "../apps/relay/src/tokens.js";
import { buildE2eBinaries } from "./build-e2e.js";
import { deskDrillLayout, redactDrillSecrets, resetDeskDrill } from "./desk-drill-support.js";
import { assertSmokeHost } from "./package-native.js";
import {
  assertSandboxDataDir,
  connectRenderer,
  delay,
  killProcessTree,
  outputRoot,
  prepareSandbox,
  repoRoot,
  requestShow,
  snapshotLoginItems,
  startSmokeHost,
  stopSmokeHost,
  waitUntil,
  type SmokeHost,
} from "./smoke-host.js";

const layout = deskDrillLayout(outputRoot);
assertSandboxDataDir(layout.root);
const native = join(repoRoot, "apps", "desktop", "native");
const PROJECT = "DRILL";
const B_PORT = 4397;
const B_UI = 9997;
const B_TOKEN = "drill-user-token";
const B_API = `http://127.0.0.1:${B_PORT}/api/v1`;

type Check = { step: string; passed: boolean; detail: string };
const report: { checks: Check[]; shots: string[]; notes: string[] } = {
  checks: [],
  shots: [],
  notes: [],
};

function check(step: string, passed: boolean, detail: string): void {
  report.checks.push({ step, passed, detail });
  process.stdout.write(`${passed ? "PASS" : "FAIL"} ${step}: ${detail}\n`);
  if (!passed) throw new Error(`${step}: ${detail}`);
}

async function shoot(target: Page | Locator, name: string, mask: Locator[] = []): Promise<void> {
  const path = layout.shot(name);
  const page =
    "page" in target && typeof target.page === "function" ? target.page() : (target as Page);
  await delay(400);
  // 配对码所在的两处一律遮住（显示码的框、加入的输入框），调用方再加自己的。
  const covered = [...mask, ...CODE_ON_SCREEN.map((selector) => page.locator(selector))];
  await target.screenshot({ path, animations: "disabled", mask: covered });
  report.shots.push(path);
}

// ─────────────── 秘密：只在内存里 ───────────────

/** 本轮的中继 token 与配对码：报错与报告里出现就抹掉。 */
const secrets: string[] = [];

/** 不经 `fill`（它把值写进调用日志与报错）：用原生 setter 赋值，再发 input 事件让界面的受控输入框收到。 */
async function typeSecret(input: Locator, value: string): Promise<void> {
  await input.evaluate((element, text) => {
    const field = element as HTMLInputElement;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(field, text);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  }, value);
}

const CODE_ON_SCREEN = [".atm-pairing-code", "#desk-pairing-code"];

async function failShot(page: Page, name: string): Promise<void> {
  try {
    const clean = await page.evaluate(() => {
      for (const node of document.querySelectorAll(".atm-pairing-code code")) node.textContent = "";
      for (const input of document.querySelectorAll<HTMLInputElement>("#desk-pairing-code"))
        input.value = "";
      const values = [...document.querySelectorAll("input, textarea")].map(
        (e) => (e as HTMLInputElement).value,
      );
      return ![document.body.innerText, ...values].some((t) => /atmd?1:/u.test(t));
    });
    if (!clean) return;
    await page.screenshot({
      path: layout.shot(name),
      mask: CODE_ON_SCREEN.map((selector) => page.locator(selector)),
    });
  } catch {
    // 清不了、核对不了：不拍。
  }
}

// ─────────────── 两侧的界面 API（同一条 ui-bridge 通道，User 身份） ───────────────

type Answer = { status: number; body: any };

async function viaA(page: Page, method: string, path: string, body?: unknown): Promise<Answer> {
  const answer = (await page.evaluate(
    (request) => (window as any).ayanamiDesktop.runtimeRequest(request),
    {
      method,
      path: `/api/v1${path}`,
      ...(body === undefined
        ? {}
        : { headers: { "content-type": "application/json" }, body: JSON.stringify(body) }),
    },
  )) as { status: number; body: string };
  return { status: answer.status, body: answer.body ? JSON.parse(answer.body) : null };
}

async function viaB(method: string, path: string, body?: unknown): Promise<Answer> {
  const headers: Record<string, string> = { authorization: `Bearer ${B_TOKEN}` };
  if (body !== undefined) headers["content-type"] = "application/json";
  const response = await fetch(`${B_API}${path}`, {
    method,
    headers,
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
  const text = await response.text();
  return { status: response.status, body: text ? JSON.parse(text) : null };
}

type Api = (method: string, path: string, body?: unknown) => Promise<Answer>;

function ok(what: string, a: Answer): any {
  if (a.status >= 300) throw new Error(`${what}: HTTP ${a.status} ${JSON.stringify(a.body)}`);
  return a.body;
}

/** 项目里全部任务（未关闭 + 最近关闭），按编号排好：`编号 · 标题 · 状态`。 */
async function tasks(api: Api): Promise<string[]> {
  const open = ok("open", await api("GET", `/projects/${PROJECT}/ui/work-items?limit=100`));
  const closed = ok(
    "closed",
    await api("GET", `/projects/${PROJECT}/ui/work-items/closed?limit=100`),
  );
  const rows = [...(open.items ?? []), ...(closed.items ?? [])].map(
    (t: any) => `${t.key} · ${t.title} · ${t.status}`,
  );
  return [...new Set(rows)].sort();
}

async function task(api: Api, key: string): Promise<any> {
  return ok(key, await api("GET", `/projects/${PROJECT}/ui/work-items/${encodeURIComponent(key)}`));
}

async function editTitle(api: Api, key: string, title: string, op: string): Promise<void> {
  const current = await task(api, key);
  ok(
    `edit ${key}`,
    await api("POST", `/projects/${PROJECT}/ui/work-items/patch`, {
      opId: op,
      items: [{ taskKey: key, expectedVersion: Number(current.version), operation: "edit", title }],
    }),
  );
}

async function createTask(api: Api, title: string, op: string): Promise<string> {
  const objectives = ok("objectives", await api("GET", `/projects/${PROJECT}/objectives`));
  const objectiveId = (Array.isArray(objectives) ? objectives : objectives.items)[0].id;
  const created = ok(
    `create ${title}`,
    await api("POST", `/projects/${PROJECT}/ui/work-items`, {
      opId: op,
      items: [{ clientRef: "drill", objectiveId, title, type: "TASK", status: "READY" }],
    }),
  );
  return created.items[0].key;
}

function conflicts(database: string): number {
  const db = new DatabaseSync(database, { readOnly: true });
  try {
    return (db.prepare("SELECT count(*) AS n FROM sync_conflicts").get() as { n: number }).n;
  } finally {
    db.close();
  }
}

// ─────────────── 界面操作 ───────────────

const PROJECT_NAME = "接力演练";
const sidebar = (page: Page) => page.locator(".atm-sidebar");

/** 像用户一样点侧栏（宿主的 WebView 只放行入口文档本身的导航，不改 hash、不带 hash 刷新）。 */
async function openSettings(page: Page): Promise<Locator> {
  await sidebar(page).getByRole("button", { name: "设置", exact: true }).click();
  const desk = page.locator("section.atm-settings-desk");
  await desk.locator("h2").waitFor({ timeout: 30_000 });
  await desk.scrollIntoViewIfNeeded();
  return desk;
}

async function lamp(desk: Locator, text: string, timeout = 30_000): Promise<void> {
  await waitUntil(
    async () =>
      (await desk.locator(".atm-sync-lamp").textContent())?.trim() === text ? true : null,
    timeout,
    `指示灯「${text}」`,
    250,
  );
}

async function syncNow(page: Page): Promise<void> {
  const desk = await openSettings(page);
  await desk.getByRole("button", { name: "立即同步" }).click();
  await delay(1500);
}

/** 点侧栏「活动项目」里的演练项目；刚建出来的项目要等列表刷新，先去总览再回来。 */
async function openProject(page: Page, timeout = 60_000): Promise<void> {
  await waitUntil(
    async () => {
      const entry = page
        .getByRole("navigation", { name: "活动项目" })
        .getByRole("button", { name: PROJECT_NAME, exact: true });
      if ((await entry.count()) === 0) {
        await sidebar(page).getByRole("button", { name: "总览", exact: true }).click();
        return null;
      }
      await entry.first().click();
      await page
        .getByRole("button", { name: "新建任务", exact: true })
        .waitFor({ timeout: 10_000 });
      return true;
    },
    timeout,
    "侧栏里的演练项目",
    2000,
  );
}

/** 反复进出项目页，直到列表里出现这段文字。 */
async function seeInProject(page: Page, text: string, timeout = 60_000): Promise<void> {
  await waitUntil(
    async () => {
      await sidebar(page).getByRole("button", { name: "总览", exact: true }).click();
      await openProject(page);
      await delay(1000);
      return (await page.getByText(text, { exact: false }).count()) > 0 ? true : null;
    },
    timeout,
    `项目页出现「${text}」`,
    2000,
  );
}

// ─────────────── 进程 ───────────────

const children: ChildProcess[] = [];

function log(name: string): number {
  return openSync(join(layout.run, `${name}.log`), "w");
}

function startB(target: string): void {
  const env: NodeJS.ProcessEnv = { ...process.env };
  for (const key of Object.keys(env)) {
    if (["ATM_DATA_DIR", "AYANAMI_TASK_DATA_DIR", "ATM3_DATA_DIR"].includes(key.toUpperCase()))
      delete env[key];
  }
  env.ATM_E2E_CLAUDE = join(target, "debug", "atm-fake-claude.exe");
  const root = layout.b;
  const core = spawn(
    join(target, "debug", "atm-core-e2e.exe"),
    [
      "--n",
      join(root, "v3"),
      "--legacy",
      join(root, "legacy"),
      "--port",
      String(B_PORT),
      "--origin",
      `http://127.0.0.1:${B_UI}`,
      "--user-token",
      B_TOKEN,
    ],
    { cwd: repoRoot, env, windowsHide: true, stdio: ["ignore", log("b-core"), log("b-core.err")] },
  );
  children.push(core);
  const vite = spawn(
    process.execPath,
    [
      "node_modules/vite/bin/vite.js",
      "--config",
      "apps/desktop/vite.config.ts",
      "--host",
      "127.0.0.1",
      "--port",
      String(B_UI),
      "--strictPort",
    ],
    {
      cwd: repoRoot,
      windowsHide: true,
      stdio: ["ignore", log("b-vite"), log("b-vite.err")],
      env: {
        ...env,
        VITE_ATM_ENDPOINT: `http://127.0.0.1:${B_PORT}`,
        VITE_ATM_TOKEN: B_TOKEN,
      },
    },
  );
  children.push(vite);
}

async function relayAt(port: number): Promise<RunningRelay> {
  return startRelay({
    dataDir: layout.relay,
    host: "127.0.0.1",
    port,
    bootstrap: false,
    accessLog: false,
  });
}

async function main(): Promise<void> {
  resetDeskDrill(layout);
  const executable = resolve(
    process.env.ATM_SMOKE_HOST_EXE ??
      join(native, "target-smoke", "debug", "AyanamiTaskManager.exe"),
  );
  if (!existsSync(executable)) throw new Error(`找不到 smoke 宿主：${executable}`);
  assertSmokeHost(readFileSync(executable));
  const target = buildE2eBinaries(repoRoot);

  const first = await relayAt(0);
  let relay: RunningRelay | null = first;
  const [relayPort, relayUrl] = [first.port, first.url];
  createApp(first.db, DEFAULT_APP_ID, DEFAULT_APP_NAME);
  const relayToken = createToken(first.db, DEFAULT_APP_ID, "drill").plaintext;
  secrets.push(relayToken);
  report.notes.push(`中继：${relayUrl}（atm-relay，进程内，数据在 output/desk-drill/run/relay）`);

  const sandbox = await prepareSandbox(layout.sandboxName);
  const env = { ...sandbox.env, ATM_DEV_REPOSITORY_ROOT: repoRoot, ATM_BACKGROUND_WINDOW: "1" };
  report.notes.push(`A：smoke 宿主 ${executable}；ATM3_DATA_DIR=${sandbox.v3Dir}`);
  report.notes.push(`B：atm-core-e2e，--n ${join(layout.b, "v3")}，界面 http://127.0.0.1:${B_UI}`);
  const loginItems = snapshotLoginItems([executable]);
  let host: SmokeHost | null = null;
  let browser: Browser | null = null;
  let renderer: Awaited<ReturnType<typeof connectRenderer>> | null = null;
  const pages: Page[] = [];
  try {
    await loginItems.restoreAfter(async () => {
      host = startSmokeHost({ executable, v3Dir: sandbox.v3Dir, env });
      startB(target);
      await requestShow(host);
      renderer = await connectRenderer(host, 90_000);
      const a = renderer.page;
      pages.push(a);
      await a.setViewportSize({ width: 1400, height: 900 }).catch(() => undefined);
      await a.waitForSelector(".atm-shell", { timeout: 90_000 });
      const apiA: Api = (method, path, body) => viaA(a, method, path, body);
      await waitUntil(
        async () =>
          (await viaB("GET", "/system/status").catch(() => null))?.status === 200 ? true : null,
        120_000,
        "B 的服务",
        500,
      );
      browser = await chromium.launch();
      const context = await browser.newContext({
        baseURL: `http://127.0.0.1:${B_UI}`,
        viewport: { width: 1400, height: 900 },
        locale: "zh-CN",
      });
      const b = await context.newPage();
      pages.push(b);
      await waitUntil(
        async () => ((await b.goto("/").catch(() => null))?.ok() ? true : null),
        120_000,
        "B 的界面",
        1000,
      );
      await b.evaluate(() => window.localStorage.setItem("atm.theme", "light"));
      await b.reload();
      await b.waitForSelector(".atm-shell", { timeout: 60_000 });

      // ── 准备：A 上一个项目和一条任务；中继按「手机同步」的设置保存（界面上填、点保存）。
      ok(
        "create project",
        await apiA("POST", "/projects", {
          name: PROJECT_NAME,
          sourcePath: null,
          code: PROJECT,
          description: "多台电脑同步演练",
        }),
      );
      ok(
        "create objective",
        await apiA("POST", `/projects/${PROJECT}/ui/objectives`, {
          opId: "drill-objective",
          title: "两台电脑接力",
          description: "",
          definitionOfDone: [],
        }),
      );
      const shared = await createTask(apiA, "A 开启前就有的任务", "drill-seed");
      ok(
        "save relay",
        await apiA("PUT", "/sync/config", {
          relayUrl,
          appId: "atm",
          token: relayToken,
          deviceName: "演练台式机",
        }),
      );

      // ── 1. A 开启（真点击）。
      let deskA = await openSettings(a);
      await deskA.getByText("改用自建中继").click();
      await deskA.getByRole("button", { name: "开启同步" }).click();
      const codeBox = deskA.locator(".atm-desk-pairing");
      await codeBox.waitFor({ timeout: 60_000 });
      await lamp(deskA, "正常", 60_000);
      const code = ((await codeBox.locator("code").textContent()) ?? "").trim();
      secrets.push(code);
      check("A 开启", code.startsWith("atmd1:"), "设置页显示了 atmd1: 配对码（内容不记录）");
      await shoot(deskA, "01-a-enabled.png", [codeBox.locator(".atm-pairing-code")]);

      // ── 2. B 加入（真点击：粘贴配对码、点加入）。
      let deskB = await openSettings(b);
      await deskB.getByText("改用自建中继").click();
      await typeSecret(deskB.getByRole("textbox", { name: "配对码" }), code);
      await deskB.getByRole("button", { name: "加入", exact: true }).click();
      await lamp(deskB, "正常", 60_000);
      await waitUntil(
        async () =>
          (await deskB.locator(".atm-sync-devices").textContent())?.includes(PROJECT) ? true : null,
        30_000,
        "B 的同步项目列表",
      );
      const joined = await tasks(viaB);
      check(
        "B 加入",
        joined.some((t) => t.startsWith(`${shared} · A 开启前就有的任务`)),
        `B 拉到了 ${joined.length} 条任务：${joined.join(" / ")}`,
      );
      await shoot(deskB, "02-b-joined.png");

      // ── 3. B 建任务并完成（真点击：新建任务对话框、任务抽屉里的「开始」「完成」）。
      await openProject(b);
      await b.getByRole("button", { name: "新建任务", exact: true }).click();
      const dialog = b.getByRole("dialog", { name: "新建任务" });
      await dialog.locator("#task-title").fill("B 接手的任务");
      await dialog.getByRole("button", { name: "创建任务" }).click();
      await dialog.waitFor({ state: "hidden", timeout: 30_000 });
      const created = (await tasks(viaB)).find((t) => t.includes("B 接手的任务"));
      const fromB = created?.split(" · ")[0] ?? "";
      check(
        "B 建任务",
        /^DRILL-S1-T-\d{4}$/u.test(fromB),
        `编号 ${fromB}（B 是 1 号机，带机器段）`,
      );
      await b.getByText("B 接手的任务", { exact: true }).first().click();
      // 用户的完成按状态走：可开始 →「开始」→ 进行中 →「提交验收」→ 验收中 →「完成」。每次点当时最靠后的那个。
      const actions = b.locator(".atm-drawer-actions");
      await waitUntil(
        async () => {
          if ((await task(viaB, fromB)).status === "DONE") return true;
          for (const action of ["完成", "提交验收", "开始"]) {
            const button = actions.getByRole("button", { name: action, exact: true });
            if ((await button.count()) > 0 && (await button.isEnabled())) {
              await button.click();
              await delay(1500);
              break;
            }
          }
          return null;
        },
        60_000,
        "B 上完成",
        500,
      );
      check("B 完成", (await task(viaB, fromB)).status === "DONE", `${fromB} 在 B 上是 DONE`);
      await shoot(b, "03-b-task-done.png");
      await b.keyboard.press("Escape");

      // ── 4. A 看到（两边点「立即同步」，A 的项目页里出现 B 的编号与 DONE）。
      await syncNow(b);
      await syncNow(a);
      await waitUntil(
        async () => ((await task(apiA, fromB).catch(() => null))?.status === "DONE" ? true : null),
        60_000,
        "A 看到 B 的完成",
        1000,
      );
      check("A 看到", true, `A 上 ${fromB}「B 接手的任务」是 DONE`);
      await seeInProject(a, fromB);
      await shoot(a, "04-a-sees-b-done.png");

      // ── 5. 中继停掉：两边离线各改一处，同一个任务（A 原有的）两边都改标题，B 后改。
      await first.close();
      relay = null;
      await syncNow(a);
      await syncNow(b);
      deskA = await openSettings(a);
      deskB = await openSettings(b);
      await lamp(deskA, "出错", 30_000);
      await lamp(deskB, "出错", 30_000);
      check("离线", true, "中继停掉后两边「立即同步」都失败，指示灯「出错」");
      await shoot(deskA, "05-a-offline.png", [deskA.locator(".atm-pairing-code")]);
      const offlineA = await createTask(apiA, "A 离线时建的任务", "drill-offline-a");
      await editTitle(apiA, shared, "共同任务（A 离线改的标题）", "drill-title-a");
      await delay(1200);
      const offlineB = await createTask(viaB, "B 离线时建的任务", "drill-offline-b");
      await editTitle(viaB, shared, "共同任务（B 离线改的标题）", "drill-title-b");
      report.notes.push(
        `离线：A 建 ${offlineA}、B 建 ${offlineB}；${shared} 的标题 A 先改、B 后改`,
      );

      // ── 6. 中继回来（同一端口、同一份库），两边立即同步：结果一致，冲突有记录。
      relay = await relayAt(relayPort);
      for (let round = 0; round < 2; round += 1) {
        await syncNow(a);
        await syncNow(b);
      }
      deskA = await openSettings(a);
      deskB = await openSettings(b);
      await lamp(deskA, "正常", 30_000);
      await lamp(deskB, "正常", 30_000);
      const [onA, onB] = [await tasks(apiA), await tasks(viaB)];
      check(
        "合并一致",
        JSON.stringify(onA) === JSON.stringify(onB),
        `两边各 ${onA.length} 条：${onA.join(" / ")}`,
      );
      check(
        "较新的胜出",
        onA.some((t) => t.startsWith(`${shared} · 共同任务（B 离线改的标题）`)),
        `${shared} 两边都是 B 后改的标题`,
      );
      const [conflictsA, conflictsB] = [
        conflicts(join(sandbox.v3Dir, "data", "atm.sqlite")),
        conflicts(join(layout.b, "v3", "data", "atm.sqlite")),
      ];
      check(
        "冲突有记录",
        conflictsA > 0 && conflictsB > 0,
        `sync_conflicts：A ${conflictsA} 条、B ${conflictsB} 条`,
      );
      await seeInProject(a, "共同任务（B 离线改的标题）");
      await shoot(a, "06-a-merged.png");
      await seeInProject(b, "A 离线时建的任务");
      await shoot(b, "06-b-merged.png");

      // ── 7. B 退出（真点击，二次确认）；之后 B 的修改不再到 A。
      deskB = await openSettings(b);
      await deskB.getByRole("button", { name: "退出同步" }).click();
      await b
        .getByRole("alertdialog", { name: "退出同步" })
        .getByRole("button", { name: "退出同步" })
        .click();
      await lamp(deskB, "未开启", 30_000);
      await shoot(deskB, "07-b-left.png");
      const after = await createTask(viaB, "B 退出后建的任务", "drill-after-leave");
      await syncNow(a);
      await delay(3000);
      const finalA = await tasks(apiA);
      check(
        "B 退出",
        !finalA.some((t) => t.includes("B 退出后建的任务")),
        `B 退出后建的 ${after} 没有到 A；A 仍有 ${finalA.length} 条`,
      );
      const statusB = ok("status B", await viaB("GET", "/desk/status"));
      check(
        "B 退出后",
        statusB.enabled === false,
        `B 的状态 enabled=false、state=${statusB.state}`,
      );
    });
  } catch (error) {
    // 中断时把两边的屏幕留下来：先清屏，核对屏上确实没有码，再加遮罩拍；核对不了就不拍。
    for (const [i, page] of pages.entries())
      await failShot(page, `fail-${i === 0 ? "a" : "b"}.png`);
    throw error;
  } finally {
    await (browser as Browser | null)?.close().catch(() => undefined);
    await (renderer as { browser: Browser } | null)?.browser.close().catch(() => undefined);
    if (host) {
      const clean = await stopSmokeHost(host);
      report.notes.push(clean ? "A 用 --smoke-quit 干净退出" : "A 没有干净退出，已按进程树结束");
    }
    for (const child of children) {
      if (child.exitCode === null && child.pid !== undefined) killProcessTree(child.pid);
    }
    await relay?.close().catch(() => undefined);
    writeFileSync(layout.report, `${JSON.stringify(report, null, 2)}\n`);
  }
}

main().then(
  () => process.exit(0),
  (error: unknown) => {
    process.stderr.write(
      `演练中断：${redactDrillSecrets(String(error instanceof Error ? error.stack : error), secrets).slice(0, 2000)}\n`,
    );
    process.exit(1);
  },
);
