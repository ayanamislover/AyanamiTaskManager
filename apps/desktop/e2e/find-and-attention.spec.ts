import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import {
  expect,
  request as createRequest,
  test,
  type APIRequestContext,
  type Page,
} from "@playwright/test";
import { agentApi, agentContext } from "./agent.js";

// ATM-T-1328：「找得到」和「该我处理的排在前面」。搜索面板的键盘与去向、总览里等你回复的次序、
// 可点的项目提醒、Agent 卡片的当前任务、窄窗口下搜索框与窗口按钮不相叠。截图留给人工验收。
const apiUrl = "http://127.0.0.1:4394/api/v1";
const headers = { authorization: "Bearer e2e-user-token" };
const shots = resolve("output", "polish-shots");
// 用例失败后 Playwright 换一个 worker 重跑 beforeAll：代码带上 worker 编号，不和上一轮撞。
const worker = process.env.TEST_WORKER_INDEX ?? "0";
const CODE = `FIND${worker}`;
const NAME = `检索验收项目 ${worker}`;

type Seed = { ask: string; stuck: string; doing: string; record: string; quick: string };
let seed: Seed;
let api: APIRequestContext;

test.beforeAll(async () => {
  mkdirSync(shots, { recursive: true });
  api = await createRequest.newContext({ extraHTTPHeaders: headers });
  const agent = await agentContext();
  const send = async (context: APIRequestContext, url: string, data: Record<string, unknown>) => {
    const response = await context.post(url, { data });
    expect(response.ok(), `${url}: ${await response.text()}`).toBeTruthy();
    return (await response.json()) as Record<string, any>;
  };
  await send(api, `${apiUrl}/projects`, { name: NAME, code: CODE, sourcePath: null });
  const objective = await send(api, `${apiUrl}/projects/${CODE}/ui/objectives`, {
    opId: "find-objective",
    title: "检索",
    description: "",
    definitionOfDone: [],
  });
  const { session } = await send(agent, `${agentApi()}/sessions`, {
    cwd: process.cwd(),
    projectCode: CODE,
    mode: "project",
    agentId: "e2e-find",
    displayName: "E2E Find",
    clientKind: "playwright",
    role: "SUBAGENT",
    resume: false,
    allowProjectCreate: false,
  });
  const task = async (ref: string, title: string, patch: Record<string, unknown>) => {
    const ack = await send(agent, `${agentApi()}/projects/${CODE}/work-items`, {
      session,
      opId: `find-create-${ref}`,
      items: [{ clientRef: ref, objectiveId: objective.id, title, status: "READY" }],
    });
    const entities = ack.entities as Array<{ entity_type: string; key: string }>;
    const taskKey = entities.find((entity) => entity.entity_type === "WORK_ITEM")!.key;
    await send(agent, `${agentApi()}/projects/${CODE}/work-items/patch`, {
      session,
      opId: `find-patch-${ref}`,
      items: [{ taskKey, ...patch }],
    });
    return taskKey;
  };
  // 等你回复的先建、最久没动：排在最前只能是因为种类，不是因为时间。
  const ask = await task("ask", "发布到哪个地区", {
    operation: "wait_user",
    waitingFor: "先上哪个地区？",
  });
  const stuck = await task("stuck", "接口联调", {
    operation: "block",
    blockedReason: "对方接口还没上线",
  });
  const doing = await task("doing", "整理检索页面", { operation: "start" });
  let record = "";
  for (let index = 0; index < 12; index += 1) {
    const created = await send(api, `${apiUrl}/projects/${CODE}/ui/records`, {
      opId: `find-record-${index}`,
      kind: "DECISION",
      title: index === 0 ? "检索只看未归档的项目" : `占位决定 ${index}`,
      summary: "用来验收从搜索跳到记录。",
    });
    if (index === 0) record = String(created.key);
  }
  await send(api, `${apiUrl}/quick-tasks`, { title: "给检索拍一张截图" });
  seed = { ask, stuck, doing, record, quick: "给检索拍一张截图" };
  await agent.dispose();
});

test.afterAll(async () => api.dispose());

async function open(page: Page, hash: string, theme: "light" | "dark" = "light") {
  await page.addInitScript((value) => window.localStorage.setItem("atm.theme", value), theme);
  await page.addInitScript(
    ({ endpoint, token }) => {
      const state = window as any;
      state.ayanamiDesktop = {
        notifyRendererReady: () => undefined,
        runtimeRequest: async (input: any) => {
          const response = await fetch(`${endpoint}${input.path}`, {
            method: input.method ?? "GET",
            headers: { ...input.headers, authorization: `Bearer ${token}` },
            ...(input.body === undefined ? {} : { body: input.body }),
          });
          return {
            status: response.status,
            statusText: response.statusText,
            headers: Object.fromEntries(response.headers.entries()),
            body: await response.text(),
          };
        },
        minimizeWindow: async () => undefined,
        toggleMaximizeWindow: async () => false,
        isWindowMaximized: async () => false,
        closeWindow: async () => undefined,
        onWindowMaximizedChange: () => () => undefined,
        onNavigate: () => () => undefined,
        copyText: async () => state.__clipboard !== "busy",
        getMcpConfigs: async () => ({ agentRule: "rule", stdio: "{}", http: "{}" }),
      };
    },
    { endpoint: apiUrl.replace(/\/api\/v1$/u, ""), token: headers.authorization.slice(7) },
  );
  await page.goto(`/${hash}`);
}

const palette = (page: Page) => page.getByRole("dialog", { name: "全局搜索" });

async function search(page: Page, text: string) {
  await page.keyboard.press("Control+k");
  await expect(palette(page).getByRole("combobox")).toBeFocused();
  await page.keyboard.type(text);
}

test("搜索面板：完整编号、项目名、记录与临时任务都能用键盘走到", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, "#overview");
  await expect(page.getByRole("heading", { name: "等你处理" })).toBeVisible();

  // 完整编号，敲完立刻回车：等结果到了再打开，不要求用户先等一下。
  await search(page, seed.doing);
  await page.keyboard.press("Enter");
  const drawer = page.getByRole("dialog", { name: "任务详情" });
  await expect(drawer).toContainText("整理检索页面");
  await page.keyboard.press("Escape");
  await expect(drawer).toBeHidden();

  // 项目名在最前；向下、向上能在结果间移动，循环回来。
  await search(page, "检索");
  const options = palette(page).getByRole("option");
  await expect(options.filter({ hasText: "给检索拍一张截图" })).toBeVisible();
  await expect(options.first()).toContainText(NAME);
  await expect(options.first()).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("ArrowDown");
  await expect(options.nth(1)).toHaveAttribute("aria-selected", "true");
  await page.screenshot({ path: resolve(shots, "palette-light.png") });
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await expect(options.last()).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(palette(page)).toBeHidden();
  await expect(page).toHaveURL(new RegExp(`#project:${CODE}$`, "u"));

  // 记录：落到项目的「记录」视图，那一条标出来并滚到眼前。
  await search(page, "未归档的项目");
  await options.filter({ hasText: seed.record }).click();
  await expect(page.getByRole("tab", { name: "记录" })).toHaveAttribute("aria-selected", "true");
  const located = page.locator('.atm-record[aria-current="true"]');
  await expect(located).toContainText("检索只看未归档的项目");
  await expect(located).toBeInViewport();
  await page.screenshot({ path: resolve(shots, "record-located.png") });
  // 自己滚开之后再搜同一条，又回到眼前。
  await page.locator(".atm-record").first().scrollIntoViewIfNeeded();
  await expect(located).not.toBeInViewport();
  await search(page, "未归档的项目");
  await options.filter({ hasText: seed.record }).click();
  await expect(located).toBeInViewport();

  // 从别的页面直达：项目页先在后台准备，换上来之后那一条也在眼前。
  // 任务列表读得慢时先换上来、记录后画，也一样。
  for (const slow of [false, true]) {
    await page.goto("about:blank");
    if (slow)
      await page.route(/work-items/u, async (route) => {
        await new Promise((done) => setTimeout(done, 1_200));
        await route.continue();
      });
    await page.goto("/#quick");
    await search(page, "未归档的项目");
    await options.filter({ hasText: seed.record }).click();
    await expect(page).toHaveURL(new RegExp(`#project:${CODE}$`, "u"));
    await expect(located).toBeInViewport();
  }
  await page.unroute(/work-items/u);

  // 关键词变了、新结果还没到：眼前的旧结果点不开。
  await page.route("**/search?*", async (route) => {
    await new Promise((done) => setTimeout(done, 1_500));
    await route.continue();
  });
  await search(page, "未归档");
  await expect(options.filter({ hasText: seed.record })).toBeVisible();
  await page.keyboard.type("zzz");
  await options.filter({ hasText: seed.record }).click();
  await expect(palette(page)).toBeVisible();
  await expect(options).toHaveCount(0);
  await page.unroute("**/search?*");
  await page.keyboard.press("Escape");

  await search(page, "拍一张截图");
  await options.filter({ hasText: seed.quick }).click();
  await expect(page).toHaveURL(/#quick$/u);

  await search(page, `${CODE}-T-9999`);
  await expect(palette(page)).toContainText("没有");
});

test("总览：等你回复排最前，项目提醒点得开；Agent 卡片的当前任务点得开", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, "#overview", "dark");
  const kinds = page.locator(".atm-inbox-row");
  await expect(kinds.first()).toBeVisible();
  const order = await kinds.evaluateAll((rows) =>
    rows.map((row) => (row as HTMLElement).dataset.kind),
  );
  const rank = ["WAITING_USER", "BLOCKED", "VERIFYING"];
  expect(order).toEqual([...order].sort((a, b) => rank.indexOf(a!) - rank.indexOf(b!)));
  expect(order).toContain("WAITING_USER");
  expect(order).toContain("BLOCKED");
  await page.screenshot({ path: resolve(shots, "overview-dark.png") });

  await kinds.filter({ hasText: seed.ask }).click();
  const drawer = page.getByRole("dialog", { name: "任务详情" });
  const ask = drawer.locator(".atm-drawer-ask");
  await expect(ask).toHaveAttribute("data-kind", "USER");
  await expect(ask.locator("p")).toHaveText("先上哪个地区？");
  await expect(drawer.locator(".atm-inline-error")).toHaveCount(0);
  await drawer.evaluate((element) =>
    Promise.all(element.getAnimations({ subtree: true }).map((animation) => animation.finished)),
  );
  await page.screenshot({ path: resolve(shots, "drawer-waiting-dark.png") });
  await page.keyboard.press("Escape");
  await expect(drawer).toBeHidden();
  await kinds.filter({ hasText: seed.stuck }).click();
  await expect(ask).toHaveAttribute("data-kind", "BLOCKED");
  await expect(ask.locator("p")).toHaveText("对方接口还没上线");
  await page.keyboard.press("Escape");

  // 路由只在载入时读地址：先离开再进，不然只是改了 hash。
  await page.goto("about:blank");
  await page.goto("/#agents");
  const group = page.locator(`[data-agent-project="${CODE}"]`);
  await expect(group.locator(".agent-project-title")).toContainText(NAME);
  await page.screenshot({ path: resolve(shots, "agents-dark.png") });
  await group.getByRole("button", { name: seed.doing }).click();
  await expect(drawer).toContainText("整理检索页面");
});

test("进行中任务表：最近动过的在最前，带更新时间", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, "#my");
  await expect(page.getByRole("columnheader", { name: "更新时间" })).toBeVisible();
  await expect(page.locator(".atm-table tbody tr").first()).toContainText(seed.doing);
  await page.screenshot({ path: resolve(shots, "active-light.png") });
});

for (const width of [1100, 1220, 1440])
  test(`标题栏在 ${width} 宽时搜索框与右侧按钮不相叠`, async ({ page }) => {
    await page.setViewportSize({ width, height: 800 });
    await open(page, "#overview");
    await expect(page.locator(".atm-topbar")).toBeVisible();
    await expect(page.locator(".atm-window-chrome")).toBeVisible();
    const boxes = await page.evaluate(() => {
      const box = (selector: string) => {
        const { left, right } = document.querySelector(selector)!.getBoundingClientRect();
        return { left, right };
      };
      return {
        search: box(".atm-topbar .atm-search-button"),
        // 量按钮本身：放不下时它们向左溢出，容器自己的边框不动。
        actions: box(".atm-top-actions > :first-child"),
        chrome: box(".atm-window-chrome"),
      };
    });
    expect(boxes.search.right).toBeLessThanOrEqual(boxes.actions.left);
    expect(boxes.search.right).toBeLessThanOrEqual(boxes.chrome.left);
    await page.screenshot({
      path: resolve(shots, `topbar-${width}.png`),
      clip: { x: 0, y: 0, width, height: 120 },
    });
  });

for (const [width, columns] of [
  [1200, 3],
  [1440, 5],
] as const)
  test(`项目页的指标卡在 ${width} 宽时每行 ${columns} 张`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await open(page, `#project:${CODE}`);
    const cards = page.locator(".atm-metrics.five");
    await expect(cards).toBeVisible();
    const tracks = await cards.evaluate(
      (element) => getComputedStyle(element).gridTemplateColumns.split(" ").length,
    );
    expect(tracks).toBe(columns);
    await page.screenshot({ path: resolve(shots, `project-${width}.png`) });
  });

test("剪贴板被占着时说没复制成功，不说已复制", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, `#project:${CODE}`);
  await page.evaluate(() => ((window as any).__clipboard = "busy"));
  await page.getByRole("button", { name: "启动 Agent" }).click();
  await expect(page.locator(".atm-notice")).toContainText("没有复制成功");
});
