/**
 * 生成 README 里的产品截图。
 *
 * 截图必须是"用起来的样子"，空项目页说明不了任何事。但真实项目不能直接放出去，
 * 所以这里起一个隔离的服务（atm-core-e2e，与 e2e 同一种起法）+ 前端，喂一份脱敏的示例数据再截图：
 * 结构（阶段、状态分布、阻塞、交接、记录类型）取自真实项目，字面内容全部重写。
 *
 * 数据落在 output/ 下（已 gitignore），不碰用户本机的 ATM 数据根。
 *
 *   pnpm exec tsx scripts/render-readme-screenshot.ts
 */
// 先于一切：这里拉起的宿主窗口不抢焦点、压在最底层（scripts/test-windows.ts）。
import "./test-windows.js";
import { spawn, type ChildProcess } from "node:child_process";
import { mkdirSync, readFileSync, rmSync } from "node:fs";
import { join, resolve, sep } from "node:path";
import { chromium } from "@playwright/test";
import { agentFetch } from "./agent-fetch.js";
import { buildE2eBinaries } from "./build-e2e.js";
import { withLanguage } from "./language-env.js";
import { english, englishSeedIo } from "./readme-seed-en.js";
import { PROJECT_NAME, seed } from "./readme-seed.js";
import { LANGUAGES, README_ASSETS, saveWebp, THEMES, type Language } from "./readme-theme.js";

const CORE_PORT = 4396;
const UI_PORT = 9997;
const USER_TOKEN = "readme-shot-token";
const API = `http://127.0.0.1:${CORE_PORT}/api/v1`;
const UI = `http://127.0.0.1:${UI_PORT}`;

const workspace = resolve(process.cwd());
const assets = resolve(workspace, README_ASSETS);
const dataRoot = resolve(workspace, "output", "readme-shot");
if (!dataRoot.toLowerCase().startsWith(`${workspace.toLowerCase()}${sep}`)) {
  throw new Error(`READMESHOT_DATA_OUTSIDE_WORKSPACE: ${dataRoot}`);
}
let dataDir = dataRoot;

/** 截图的窗口尺寸；按两倍像素出图，再裁成窗口的圆角。 */
const VIEWPORT = { width: 1440, height: 900 };
const SCALE = 2;
const CORNER = 18;
const COPY: Record<Language, { locale: string; project: string; board: string }> = {
  zh: { locale: "zh-CN", project: PROJECT_NAME, board: "看板" },
  en: { locale: "en-US", project: english(PROJECT_NAME), board: "Board" },
};

// 数据根只由下面的参数给；不从环境继承任何 ATM 数据根变量。
const inherited = { ...process.env };
for (const name of ["ATM_DATA_DIR", "AYANAMI_TASK_DATA_DIR", "ATM3_DATA_DIR"])
  delete inherited[name];

let children: ChildProcess[] = [];

function launch(command: string, args: string[], env: Record<string, string> = {}): void {
  children.push(
    spawn(command, args, {
      cwd: workspace,
      // 服务起不来时原因在它的 stderr 上。
      stdio: ["ignore", "ignore", "inherit"],
      windowsHide: true,
      env: withLanguage({ ...inherited, ...env }),
    }),
  );
}

async function waitFor(url: string, label: string, init?: RequestInit): Promise<void> {
  const deadline = Date.now() + 120_000;
  for (;;) {
    try {
      const response = await fetch(url, init);
      if (response.ok) return;
    } catch {
      // 服务还没起来，继续轮询。
    }
    const exited = children.find((child) => child.exitCode !== null);
    if (exited) throw new Error(`CHILD_EXITED: ${exited.spawnfile} ${exited.exitCode}`);
    if (Date.now() > deadline) throw new Error(`TIMEOUT_WAITING_FOR: ${label}`);
    await new Promise((done) => setTimeout(done, 400));
  }
}

async function answer(label: string, response: Response): Promise<Record<string, unknown>> {
  const text = await response.text();
  if (!response.ok) throw new Error(`${label} -> ${response.status} ${text}`);
  return text ? (JSON.parse(text) as Record<string, unknown>) : {};
}

/** 界面的路由经 ui-bridge，只认用户 token。 */
async function ui(method: string, path: string, body?: unknown): Promise<Record<string, unknown>> {
  const response = await fetch(`${API}${path}`, {
    method,
    headers: { authorization: `Bearer ${USER_TOKEN}`, "content-type": "application/json" },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
  return answer(`${method} ${path}`, response);
}

/** Agent 的路由照真实 Agent 的做法：端点与令牌从 N 里的 runtime\daemon.json 读。 */
async function agentPost(path: string, body: unknown): Promise<Record<string, unknown>> {
  const { endpoint, token } = JSON.parse(
    readFileSync(join(dataDir, "v3", "runtime", "daemon.json"), "utf8"),
  ) as { endpoint: string; token: string };
  const response = await agentFetch(`${endpoint}/api/v1${path}`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  return answer(`POST ${path}`, response);
}

async function shoot(language: Language): Promise<void> {
  const copy = COPY[language];
  const browser = await chromium.launch();
  try {
    for (const theme of THEMES) {
      // 主题必须在页面脚本跑之前写进 localStorage，否则首帧是另一套配色。
      // 每种主题用独立 context 直接落到目标路由：hash 变更不会触发重新路由。
      // 界面语言跟随 navigator.language。
      const context = await browser.newContext({
        viewport: VIEWPORT,
        deviceScaleFactor: SCALE,
        locale: copy.locale,
      });
      await context.addInitScript(`window.localStorage.setItem("atm.theme", "${theme}")`);
      const page = await context.newPage();
      const shot = async () => {
        // 鼠标移开：悬停态不该进截图。
        await page.mouse.move(0, 0);
        await page.waitForTimeout(1_500);
        return await page.screenshot();
      };
      const save = (name: string, pngs: Buffer | Buffer[]) =>
        saveWebp(page, pngs, resolve(assets, `${name}-${language}-${theme}.webp`), CORNER * SCALE);
      await page.goto(`${UI}/#overview`);
      await page.waitForSelector(".atm-sidebar");
      const overview = await shot();
      // 走用户的真实路径：点侧栏。直接改 hash 不会重新路由。
      await page.locator(".atm-sidebar").getByRole("button", { name: copy.project }).click();
      await save("project", await shot());
      await page.getByRole("tab", { name: copy.board }).click();
      await page.getByRole("tab", { name: copy.board }).scrollIntoViewIfNeeded();
      await save("views", [overview, await shot()]);
      await context.close();
    }
  } finally {
    await browser.close();
  }
}

/** 一种语言一份全新的数据和一组进程：英文界面配英文示例数据。 */
async function run(language: Language, target: string): Promise<void> {
  dataDir = resolve(dataRoot, language);
  rmSync(dataDir, { recursive: true, force: true });
  mkdirSync(dataDir, { recursive: true });
  try {
    launch(
      join(target, "debug", "atm-core-e2e.exe"),
      [
        "--n",
        join(dataDir, "v3"),
        "--port",
        String(CORE_PORT),
        "--origin",
        UI,
        "--user-token",
        USER_TOKEN,
      ],
      { ATM_E2E_CLAUDE: join(target, "debug", "atm-fake-claude.exe") },
    );
    launch(
      process.execPath,
      [
        "node_modules/vite/bin/vite.js",
        "--config",
        "apps/desktop/vite.config.ts",
        "--host",
        "127.0.0.1",
        "--port",
        String(UI_PORT),
        "--strictPort",
      ],
      { VITE_ATM_ENDPOINT: `http://127.0.0.1:${CORE_PORT}`, VITE_ATM_TOKEN: USER_TOKEN },
    );
    await waitFor(`${API}/system/status`, "atm-core-e2e", {
      headers: { authorization: `Bearer ${USER_TOKEN}` },
    });
    await waitFor(UI, "vite");
    const io = {
      uiGet: (path: string) => ui("GET", path),
      uiPost: (path: string, body: unknown) => ui("POST", path, body),
      agentPost,
    };
    await seed(language === "en" ? englishSeedIo(io) : io);
    await shoot(language);
  } finally {
    // 等真的退出：下一种语言要用同样的端口。
    await Promise.all(
      children.map((child) => {
        if (child.exitCode !== null) return undefined;
        const gone = new Promise((done) => child.once("exit", done));
        child.kill();
        return gone;
      }),
    );
    children = [];
  }
}

const target = buildE2eBinaries(workspace);
for (const language of LANGUAGES) await run(language, target);
process.stdout.write(
  `wrote project and views (overview + board) screenshots to ${README_ASSETS}\n`,
);
