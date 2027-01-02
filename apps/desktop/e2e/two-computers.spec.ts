import { execFileSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  expect,
  request as createRequest,
  test,
  type APIRequestContext,
  type Browser,
  type Locator,
  type Page,
} from "@playwright/test";
import { agentApi, agentContext } from "./agent.js";
import { peerCore, type PeerCore } from "./peer-core.js";

// 两台电脑接力（ADR-021）：另一台是再起的一个 atm-core-e2e，局域网直连走真实的中继（只听回环）。界面全部真点。
// 第一条：这台是 Windows，按地址和码连到 Mac，把任务交过去、拿回来，再把 Mac 关掉。
// 第二条：UA 换成 Mac，这台当主机，等另一台连过来。
// 码是同步密钥：截图只拍用例自己起的、随用例作废的那一份，断言不打印它。
const apiUrl = "http://127.0.0.1:4394/api/v1";
const headers = { authorization: "Bearer e2e-user-token" };
const shots = resolve("output", "ui-shots");
const worker = process.env.TEST_WORKER_INDEX ?? "0";
const code = `DUO${worker}`;
/** 主机上显示的 20 位码。 */
const CODE = /^[0-9A-Z]{5}(-[0-9A-Z]{5}){3}$/u;
const MAC_UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";

test.use({ trace: "off", video: "off" });

let api: APIRequestContext;
let agent: APIRequestContext;
let session = "";
let ops = 0;
const op = () => `duo-${worker}-${(ops += 1)}`;
const peers: PeerCore[] = [];

async function send(context: APIRequestContext, url: string, data: Record<string, unknown> = {}) {
  const response = await context.post(url, { data });
  expect(response.ok(), `${url}: ${await response.text()}`).toBeTruthy();
  return (await response.json()) as Record<string, any>;
}
const read = async (context: APIRequestContext, url: string) =>
  (await (await context.get(url)).json()) as Record<string, any>;

/** 「Claude 自动开工」的开关。打开只为看「交给 Claude」在不在，用例里不点它。 */
async function autoStart(enabled: boolean): Promise<void> {
  const response = await api.put(`${apiUrl}/dispatch/config`, { data: { enabled } });
  expect(response.ok(), await response.text()).toBeTruthy();
}

async function readyTask(title: string): Promise<string> {
  const ack = await send(agent, `${agentApi()}/projects/${code}/work-items`, {
    session,
    opId: op(),
    items: [{ title, status: "READY" }],
  });
  return (ack.entities as Array<{ entity_type: string; key: string }>).find(
    (entity) => entity.entity_type === "WORK_ITEM",
  )!.key;
}

async function peer(name: string, port: number): Promise<PeerCore> {
  const started = await peerCore(name, port);
  peers.push(started);
  return started;
}

test.beforeAll(async () => {
  mkdirSync(shots, { recursive: true });
  api = await createRequest.newContext({ extraHTTPHeaders: headers });
  agent = await agentContext();
  // 交出去时现查领着它的会话所在的仓库：放一处没提交的改动。
  const repo = resolve("output", "e2e", "two-computers", `repo-${worker}`);
  rmSync(repo, { recursive: true, force: true });
  mkdirSync(repo, { recursive: true });
  const git = (...args: string[]) =>
    execFileSync(
      "git",
      [
        "-c",
        "user.name=e2e",
        "-c",
        "user.email=e2e@example.invalid",
        "-c",
        "commit.gpgsign=false",
      ].concat(args),
      { cwd: repo, windowsHide: true },
    );
  git("init", "-q", "-b", "main");
  git("commit", "-q", "--allow-empty", "-m", "first");
  writeFileSync(resolve(repo, "draft.txt"), "半成品\n");
  await send(api, `${apiUrl}/projects`, { name: `两台接力 ${worker}`, code, sourcePath: null });
  await send(api, `${apiUrl}/projects/${code}/ui/objectives`, {
    opId: op(),
    title: "目标",
    description: "",
    definitionOfDone: [],
  });
  const begun = await send(agent, `${agentApi()}/sessions`, {
    cwd: repo,
    projectCode: code,
    mode: "project",
    agentId: "codex",
    displayName: "Codex",
    clientKind: "playwright",
    role: "SUBAGENT",
    resume: false,
    allowProjectCreate: false,
  });
  session = String(begun.session);
});

test.afterAll(async () => {
  // 半路失败也不把「开着同步」「自动开工」留给后面的用例。
  await api.post(`${apiUrl}/desk/leave`, { data: {} }).catch(() => undefined);
  await autoStart(false).catch(() => undefined);
  for (const running of peers) {
    await running.stop();
    await running.api.dispose();
  }
  await api.dispose();
  await agent.dispose();
});

type Look = { theme?: "light" | "dark"; locale?: string; userAgent?: string };

async function open(browser: Browser, hash: string, look: Look = {}): Promise<Page> {
  const context = await browser.newContext({
    baseURL: "http://127.0.0.1:9999",
    locale: look.locale ?? "zh-CN",
    viewport: { width: 1440, height: 900 },
    ...(look.userAgent ? { userAgent: look.userAgent } : {}),
  });
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const page = await context.newPage();
  await page.addInitScript(
    (value) => localStorage.setItem("atm.theme", value),
    look.theme ?? "light",
  );
  await page.goto(`/${hash}`);
  return page;
}

const panel = (page: Page) => page.locator("section.atm-settings-desk");
const lamp = (page: Page) => panel(page).locator(".atm-sync-lamp");

async function shoot(target: Locator | Page, name: string) {
  const page = "page" in target ? target.page() : target;
  if ("scrollIntoViewIfNeeded" in target) await target.scrollIntoViewIfNeeded();
  // 鼠标移开，等入场与状态过渡结束再拍。
  await page.mouse.move(2, 2);
  await page.waitForTimeout(500);
  await target.screenshot({ path: resolve(shots, name), animations: "disabled" });
}

/** 同一时刻的几种样子：中文浅色、中文深色、英文浅色。 */
async function shootAll(
  browser: Browser,
  hash: string,
  name: string,
  target: (page: Page) => Locator | Page,
  look: Look = {},
  prepare?: (page: Page, english: boolean) => Promise<void>,
) {
  for (const [suffix, more] of [
    ["zh-light", {}],
    ["zh-dark", { theme: "dark" }],
    ["en-light", { locale: "en-US" }],
  ] as const) {
    const page = await open(browser, hash, { ...look, ...more });
    await prepare?.(page, suffix === "en-light");
    const found = target(page);
    if ("waitFor" in found) await found.waitFor();
    await page.waitForLoadState("networkidle");
    await shoot(found, `${name}-${suffix}.png`);
    await page.context().close();
  }
}

test("Windows：按地址和码连到 Mac，把任务交过去再拿回来；Mac 关了只是中性的不在线", async ({
  browser,
}) => {
  test.setTimeout(240_000);
  const mac = await peer("Mac mini", 4395);
  // 主机重新开启过一次：第一份码已经作废，拿它当「打错的码」。
  const stale = await send(mac.api, `${mac.url}/desk/host`);
  await send(mac.api, `${mac.url}/desk/leave`);
  const hosting = await send(mac.api, `${mac.url}/desk/host`);
  const address = `127.0.0.1:${hosting.port}`;
  // 默认端口不用写，界面也不显示。
  const plain = (text: string) => text.replace(/:8790$/u, "");

  const page = await open(browser, "#settings");
  const desk = panel(page);
  await expect(lamp(page)).toHaveText("未开启");
  // 这台不提供「让另一台连过来」；自建中继收着，展开还在。
  await expect(desk.getByRole("button", { name: "让另一台电脑连到这台" })).toHaveCount(0);
  await expect(desk.getByLabel("配对码", { exact: true })).toBeHidden();
  await shootAll(browser, "#settings", "01-connect-form", panel);
  await desk.getByText("改用自建中继").click();
  await expect(desk.getByLabel("配对码", { exact: true })).toBeVisible();
  await expect(desk.getByRole("button", { name: "加入", exact: true })).toBeVisible();
  await shoot(desk, "01b-connect-form-relay-open-zh-light.png");
  await desk.getByText("改用自建中继").click();

  const addressBox = desk.getByLabel("Mac 上显示的地址");
  const codeBox = desk.getByLabel("Mac 上显示的码");
  const connect = desk.getByRole("button", { name: "连接", exact: true });
  const alert = desk.getByRole("alert");
  await connect.click();
  await expect(alert).toHaveText("先填地址和码");
  await expect(addressBox).toBeFocused();
  await shoot(desk, "01c-connect-form-empty-submit-zh-light.png");
  // 不是局域网的地址、那里没有主机、码打错一位、码作废了：各说各的，标出是哪一格。
  await addressBox.fill("8.8.8.8");
  await codeBox.fill(hosting.code);
  await connect.click();
  await expect(alert).toContainText("地址不对");
  await expect(addressBox).toHaveAttribute("aria-invalid", "true");
  await expect(codeBox).not.toHaveAttribute("aria-invalid", "true");
  await addressBox.fill("127.0.0.1:9");
  await connect.click();
  await expect(alert).toContainText("连不上主机", { timeout: 20_000 });
  await addressBox.fill(address);
  await codeBox.fill("AAAAA-AAAAA-AAAAA-AAAAA");
  await connect.click();
  await expect(alert).toContainText("码不对");
  await expect(codeBox).toHaveAttribute("aria-invalid", "true");
  await codeBox.fill(stale.code);
  await connect.click();
  await expect(alert).toContainText("主机不认这个码");
  await shoot(desk, "02-connect-wrong-code-zh-light.png");

  // 大小写、空格、连字符都不计较。
  await codeBox.fill(String(hosting.code).toLowerCase().replaceAll("-", " "));
  await connect.click();
  await expect(page.getByText("已连接").first()).toBeVisible({ timeout: 60_000 });
  await expect(lamp(page)).toHaveText("正常");
  const facts = desk.locator(".atm-sync-facts");
  await expect(facts).toContainText("Mac mini", { timeout: 20_000 });
  await expect(facts).toContainText(`局域网 · ${plain(address)}`);
  await expect(desk.getByText("Mac mini 已收到全部修改，可以关掉这台电脑")).toBeVisible({
    timeout: 20_000,
  });
  await shootAll(browser, "#settings", "04-enabled-no-pending", panel);

  // 交给 Mac：说明可以不填；半成品没提交要提醒；几秒内就到。
  const key = await readyTask("把导出改成流式写入");
  await send(agent, `${agentApi()}/projects/${code}/work-items/patch`, {
    session,
    opId: op(),
    items: [{ taskKey: key, operation: "start", note: "接口改完了，剩导出和用例" }],
  });
  await autoStart(true);
  await page.goto(`/#project:${code}`);
  await page.reload();
  const row = page.locator(".atm-table tbody tr").filter({ hasText: key });
  await row.click();
  const drawer = page.getByRole("dialog", { name: "任务详情" });
  const handTo = drawer.getByRole("button", { name: "交给 Mac mini" });
  await expect(handTo).toBeVisible();
  await expect(drawer.locator(".atm-task-computer")).toHaveCount(0);
  // 做到一半的任务：会话正领着、或归 Mac 时都不能交给 Claude，拿回来没人领着了才行。
  const toClaude = drawer.getByRole("button", { name: "交给 Claude" });
  await page.waitForLoadState("networkidle");
  await expect(toClaude).toHaveCount(0);
  const openDrawer = async (other: Page, english: boolean) => {
    await other.locator(".atm-table tbody tr").filter({ hasText: key }).click();
    await other
      .getByRole("button", { name: english ? /^(Hand to|Take back)/u : /^(交给 Mac|拿回)/u })
      .waitFor();
  };
  await shootAll(browser, `#project:${code}`, "05-drawer-hand-over", (p) => p, {}, openDrawer);
  await shootAll(
    browser,
    `#project:${code}`,
    "06-hand-over-dialog",
    (p) => p,
    {},
    async (p, en) => {
      await openDrawer(p, en);
      await p.getByRole("button", { name: en ? "Hand to Mac mini" : "交给 Mac mini" }).click();
      await p.getByRole("dialog", { name: en ? "Hand to Mac mini" : "交给 Mac mini" }).waitFor();
    },
  );
  await handTo.click();
  const dialog = page.getByRole("dialog", { name: "交给 Mac mini" });
  await expect(dialog.getByLabel("交接说明（可不填）")).toBeFocused();
  // 可以不填：按钮一直可点。
  const confirm = dialog.getByRole("button", { name: "交给 Mac mini" });
  await expect(confirm).toBeEnabled();
  await confirm.click();
  const result = drawer.locator(".atm-drawer-action-result");
  await expect(result).toContainText("已交给 Mac mini，已经传到", { timeout: 20_000 });
  await expect(result).toContainText(/没提交|没推送/u);
  // `assign` 是给 Agent 的说法，界面上没有。
  await expect(result).not.toContainText("assign");
  await expect(drawer.locator(".atm-task-computer")).toHaveText("Mac mini");
  await expect(handTo).toHaveCount(0);
  await expect(toClaude).toHaveCount(0);
  await shoot(page, "07-handed-over-with-warning-zh-light.png");
  await shootAll(browser, `#project:${code}`, "08-drawer-badge", (p) => p, {}, openDrawer);
  await expect
    .poll(
      async () =>
        (await read(mac.api, `${mac.url}/projects/${code}/ui/work-items/${key}`)).assignedTo?.here,
      { timeout: 20_000 },
    )
    .toBe(true);
  await drawer.getByRole("button", { name: "收起任务详情" }).click();
  await expect(row.locator(".atm-task-computer")).toHaveText("Mac mini");
  await shootAll(browser, `#project:${code}`, "09-task-list", (p) => p);

  // 都传完了，可以关这台。Mac 关了以后新建的项目传不到，就不能再这么说；点「立即同步」也不报错。
  // 先看这一句再关 Mac：前面的用例留下的会话随时会被后台收尾，那也是一处修改，Mac 关着就传不过去了。
  await page.getByRole("button", { name: "设置", exact: true }).click();
  const delivered = desk.getByText("Mac mini 已收到全部修改，可以关掉这台电脑");
  await expect(delivered).toBeVisible({ timeout: 20_000 });
  await mac.stop();
  await expect(lamp(page)).toHaveText("对方不在线", { timeout: 20_000 });
  await send(api, `${apiUrl}/projects`, {
    name: `Mac 关着时新建 ${worker}`,
    code: `OFF${worker}`,
    sourcePath: null,
  });
  // 几处不写死：同上。
  await expect(desk.getByText(/还有 \d+ 处修改没传到 Mac mini，它连上后会自动传/u)).toBeVisible({
    timeout: 20_000,
  });
  await expect(delivered).toHaveCount(0);
  const syncNow = desk.getByRole("button", { name: "立即同步" });
  const refused = page.waitForResponse((response) => response.url().endsWith("/desk/sync"));
  await syncNow.click();
  expect((await refused).status()).toBe(409);
  await expect(syncNow).toBeEnabled({ timeout: 20_000 });
  await expect(desk.getByRole("alert")).toHaveCount(0);
  await expect(lamp(page)).toHaveText("对方不在线");

  // 交任务照样能交，等它回来再传。
  await page.goto(`/#project:${code}`);
  await page.reload();
  await row.click();
  await drawer.getByRole("button", { name: "拿回本机" }).click();
  await expect(page.getByText("已拿回本机").first()).toBeVisible();
  await expect(drawer.locator(".atm-task-computer")).toHaveCount(0);
  await expect(drawer.getByText("进行中", { exact: true })).toBeVisible();
  await expect(toClaude).toBeVisible();
  await autoStart(false);
  await handTo.click();
  await dialog.getByLabel("交接说明（可不填）").fill("导出已经改完，剩用例");
  await confirm.click();
  await expect(result).toContainText("它连上后会自动收到", { timeout: 30_000 });
  await drawer.getByRole("button", { name: "收起任务详情" }).click();
  await page.getByRole("button", { name: "设置", exact: true }).click();
  await expect(lamp(page)).toHaveText("对方不在线", { timeout: 20_000 });
  await expect(lamp(page)).toHaveAttribute("data-state", "away");
  await expect(desk.getByText(/还有 \d+ 处修改没传到 Mac mini，它连上后会自动传/u)).toBeVisible();
  await expect(desk.getByRole("alert")).toHaveCount(0);
  await shootAll(browser, "#settings", "10-other-computer-off", panel);

  // 改成连不上的地址不生效；Mac 回来后自动接着传；换一种写法的地址能换上。
  const changeAddress = desk.getByRole("button", { name: "修改地址" });
  const addressDialog = page.getByRole("dialog", { name: "修改地址" });
  await changeAddress.click();
  await expect(addressDialog.getByRole("textbox")).toHaveValue(plain(address));
  await addressDialog.getByRole("textbox").fill("127.0.0.1:9");
  await addressDialog.getByRole("button", { name: "保存" }).click();
  await expect(desk.getByRole("alert")).toContainText("连不上主机", { timeout: 20_000 });
  await expect(facts).toContainText(`局域网 · ${plain(address)}`);
  await mac.start();
  await expect(delivered).toBeVisible({ timeout: 60_000 });
  // 恢复正常了，刚才那句报错跟着收起。
  await expect(desk.getByRole("alert")).toHaveCount(0);
  await changeAddress.click();
  await addressDialog.getByRole("textbox").fill(`localhost:${hosting.port}`);
  await addressDialog.getByRole("button", { name: "保存" }).click();
  await expect(page.getByText("地址已更新").first()).toBeVisible({ timeout: 30_000 });
  await expect(facts).toContainText(`局域网 · ${plain(`localhost:${hosting.port}`)}`);
  await expect(desk.getByRole("alert")).toHaveCount(0);

  // 退出要确认；之后马上又能连。
  await desk.getByRole("button", { name: "退出同步" }).click();
  const leaving = page.getByRole("alertdialog", { name: "退出同步" });
  await expect(leaving).toContainText("以后可以重新连接");
  await leaving.getByRole("button", { name: "退出同步" }).click();
  await expect(lamp(page)).toHaveText("未开启", { timeout: 30_000 });
  await expect(connect).toBeEnabled();
  await mac.stop();
  await page.context().close();
});

test("Mac：显示地址和码等另一台连过来，连上后能再看码，没有自建中继的入口", async ({ browser }) => {
  test.setTimeout(180_000);
  const mac = { userAgent: MAC_UA };
  const page = await open(browser, "#settings", mac);
  const desk = panel(page);
  const start = desk.getByRole("button", { name: "让另一台电脑连到这台" });
  await expect(start).toBeEnabled();
  await expect(desk.getByLabel("Mac 上显示的地址")).toHaveCount(0);
  await expect(desk.getByText("改用自建中继")).toHaveCount(0);
  await expect(page.locator(".atm-search-button kbd")).toHaveText("⌘ K");
  await shootAll(browser, "#settings", "11-mac-start", panel, mac);

  await start.click();
  await expect(lamp(page)).toHaveText("等待连接", { timeout: 30_000 });
  const shownCode = desk.getByText(CODE);
  await expect(shownCode).toBeVisible();
  const first = (await shownCode.textContent())!;
  await desk.getByRole("button", { name: "复制码" }).click();
  await expect(page.getByText("码已复制").first()).toBeVisible();
  expect((await page.evaluate(() => navigator.clipboard.readText())) === first).toBe(true);
  // 重新打开还是同一份。
  await page.reload();
  await expect(shownCode).toBeVisible();
  expect((await shownCode.textContent()) === first).toBe(true);
  await shootAll(browser, "#settings", "03-hosting-waiting", panel, mac, async (p) => {
    await p.getByText(CODE).waitFor();
  });

  // 停止要确认，之后能重新开启，码换新的。
  await desk.getByRole("button", { name: "停止", exact: true }).click();
  await page
    .getByRole("alertdialog", { name: "停止等待" })
    .getByRole("button", { name: "停止", exact: true })
    .click();
  await expect(lamp(page)).toHaveText("未开启", { timeout: 30_000 });
  await start.click();
  await expect(shownCode).toBeVisible({ timeout: 30_000 });
  const second = (await shownCode.textContent())!;
  expect(second === first).toBe(false);

  // 那台也有一个同代码的项目：接不上，这台要说出来。
  const pc = await peer("STUDY-PC", 4396);
  await send(pc.api, `${pc.url}/projects`, { name: "同一个仓库", code, sourcePath: null });
  const { port } = await read(api, `${apiUrl}/desk/status`);
  await send(pc.api, `${pc.url}/desk/connect`, { address: `127.0.0.1:${port}`, code: second });
  await expect(lamp(page)).toHaveText("正常", { timeout: 40_000 });
  const facts = desk.locator(".atm-sync-facts");
  await expect(facts).toContainText("STUDY-PC", { timeout: 20_000 });
  await expect(facts).toContainText("局域网 · 本机是主机");
  const apart = desk.locator(".atm-desk-skipped");
  await expect(apart).toContainText(code, { timeout: 20_000 });
  await expect(apart).toContainText("这台的不要了就永久删除，会自动接上另一台的");
  await expect(shownCode).toHaveCount(0);
  await desk.getByRole("button", { name: "查看地址和码" }).click();
  await expect(shownCode).toBeVisible();
  expect((await shownCode.textContent()) === second).toBe(true);
  await shoot(desk, "12-mac-enabled-code-zh-light.png");
  await desk.getByRole("button", { name: "收起地址和码" }).click();
  await expect(shownCode).toHaveCount(0);
  await shootAll(browser, "#settings", "12-mac-enabled", panel, mac);

  await desk.getByRole("button", { name: "退出同步" }).click();
  const leaving = page.getByRole("alertdialog", { name: "退出同步" });
  await expect(leaving).toContainText("另一台电脑连不上这台");
  await leaving.getByRole("button", { name: "退出同步" }).click();
  await expect(lamp(page)).toHaveText("未开启", { timeout: 30_000 });
  await expect(start).toBeEnabled();
  await page.context().close();
});

test("Mac 桌面宿主：没有自绘的窗口按钮与缩放把手，不带的功能整块不出现，派单与密钥库照旧，也不报错", async ({
  browser,
}) => {
  const context = await browser.newContext({
    baseURL: "http://127.0.0.1:9999",
    locale: "zh-CN",
    viewport: { width: 1440, height: 900 },
    userAgent: MAC_UA,
  });
  const page = await context.newPage();
  const problems: string[] = [];
  page.on("pageerror", (error) => problems.push(String(error)));
  // 宿主没有的功能照 ui-bridge 的真实应答来：404、子码 NOT_ENABLED。派单与密钥库走真实的服务。
  await page.addInitScript(
    ({ endpoint, token }) => {
      const off = (code: string) => ({
        status: 404,
        statusText: "Not Found",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          error: { code, reason: "NOT_ENABLED", message: "没有", retryable: false },
        }),
      });
      // 窗口方法、更新、MCP 桥观测都不给（`host/src/bridge.rs` 的 `ABSENT`）。
      (window as any).ayanamiDesktop = {
        notifyRendererReady: () => undefined,
        runtimeRequest: async (input: any) => {
          const path = String(input.path);
          if (/\/sync\/status$/u.test(path)) return off("SYNC_UNAVAILABLE");
          if (/\/review-dispatch(\/|$)/u.test(path)) return off("DISPATCH_UNAVAILABLE");
          const response = await fetch(`${endpoint}${path}`, {
            method: input.method ?? "GET",
            headers: { ...input.headers, authorization: `Bearer ${token}` },
            ...(input.body === undefined ? {} : { body: input.body }),
          });
          const headers = Object.fromEntries(response.headers.entries());
          const body = await response.text();
          return { status: response.status, statusText: response.statusText, headers, body };
        },
        getAutoLaunch: async () => true,
        setAutoLaunch: async (on: boolean) => on,
        getMcpConfigs: async () => ({ agentRule: "rule", stdio: "{}", generic: "{}" }),
        getAgentIntegrations: async () => [],
        getMemoryProfile: async () => false,
        copyText: async () => true,
        onNavigate: () => () => undefined,
      };
    },
    { endpoint: "http://127.0.0.1:4394", token: "e2e-user-token" },
  );
  await page.goto("/#settings");
  await expect(page.getByRole("button", { name: "让另一台电脑连到这台" })).toBeVisible();
  await expect(page.locator(".atm-window-chrome")).toHaveCount(0);
  await expect(page.locator(".atm-window-edge")).toHaveCount(0);
  // 右边不给不存在的窗口按钮留空。
  const actions = (await page.locator(".atm-top-actions").boundingBox())!;
  const content = (await page.locator(".atm-content").boundingBox())!;
  expect(actions.x + actions.width).toBeGreaterThan(content.x + content.width - 60);
  // 手机同步、自动评审、更新、MCP 桥观测整块没有；自动开工、接入 Agent 与开机启动照旧。
  const dispatch = page.locator(".atm-settings-dispatch");
  await expect(dispatch.getByRole("button", { name: "已关闭", exact: true })).toBeVisible();
  await expect(dispatch).not.toContainText("手机");
  await expect(page.locator(".atm-settings-sync, .atm-settings-review-dispatch")).toHaveCount(0);
  await expect(page.getByText("MCP bridge 观测")).toHaveCount(0);
  await expect(page.locator(".atm-settings-integrations")).toBeVisible();
  await expect(page.getByText("维护与启动").first()).toBeVisible();
  const text = await page.locator("body").innerText();
  expect(text).not.toMatch(/DPAPI|托盘|资源管理器|防火墙|PowerShell/u);
  // 工作区里有密钥库，打得开；项目页有它的开关。
  await page.getByRole("button", { name: "工作区" }).click();
  await page.getByRole("button", { name: "密钥库", exact: true }).click();
  await expect(page.getByRole("button", { name: "新建密钥" }).first()).toBeVisible();
  await page.goto(`/#project:${code}`);
  await page.reload();
  await expect(page.getByRole("button", { name: "数据工具" })).toBeVisible();
  await expect(page.locator(".atm-vault-pill")).toBeVisible();
  await shoot(page, "13-mac-window-zh-light.png");
  expect(problems).toEqual([]);
  await context.close();
});
