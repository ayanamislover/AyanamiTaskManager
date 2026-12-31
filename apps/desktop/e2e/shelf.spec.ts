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

// ATM-T-1334：任务自己收口、搁置、应用内回复。界面走 ui-bridge、Agent 走 Agent HTTP，都是真的。截图留给人工验收。
const apiUrl = "http://127.0.0.1:4394/api/v1";
const headers = { authorization: "Bearer e2e-user-token" };
const shots = resolve("output", "shelf-shots");
// 用例失败后 Playwright 换一个 worker 重跑 beforeAll：代码带上 worker 编号，不和上一轮撞。
const worker = process.env.TEST_WORKER_INDEX ?? "0";
const A = { code: `SHA${worker}`, name: `搁置验收甲 ${worker}` };
const B = { code: `SHB${worker}`, name: `搁置验收乙 ${worker}` };

let api: APIRequestContext;
let agent: APIRequestContext;
const sessions = new Map<string, string>();
let ops = 0;
const op = () => `shelf-${worker}-${(ops += 1)}`;

async function send(context: APIRequestContext, url: string, data: Record<string, unknown>) {
  const response = await context.post(url, { data });
  expect(response.ok(), `${url}: ${await response.text()}`).toBeTruthy();
  return (await response.json()) as Record<string, any>;
}

type Seed = { parent?: string; acceptance?: string[]; checklist?: Array<{ title: string }> };
async function task(code: string, title: string, more: Seed = {}): Promise<string> {
  const { parent, ...rest } = more;
  const ack = await send(agent, `${agentApi()}/projects/${code}/work-items`, {
    session: sessions.get(code),
    opId: op(),
    items: [{ title, status: "READY", ...(parent ? { parentKey: parent } : {}), ...rest }],
  });
  return (ack.entities as Array<{ entity_type: string; key: string }>).find(
    (entity) => entity.entity_type === "WORK_ITEM",
  )!.key;
}
const asAgent = (code: string, item: Record<string, unknown>) =>
  send(agent, `${agentApi()}/projects/${code}/work-items/patch`, {
    session: sessions.get(code),
    opId: op(),
    items: [item],
  });
const asUser = (code: string, item: Record<string, unknown>) =>
  send(api, `${apiUrl}/projects/${code}/ui/work-items/patch`, { opId: op(), items: [item] });
const view = async (code: string, key: string) =>
  (await (await api.get(`${apiUrl}/projects/${code}/ui/work-items/${key}`)).json()) as Record<
    string,
    any
  >;

test.beforeAll(async () => {
  mkdirSync(shots, { recursive: true });
  api = await createRequest.newContext({ extraHTTPHeaders: headers });
  agent = await agentContext();
  for (const { code, name } of [A, B]) {
    await send(api, `${apiUrl}/projects`, { name, code, sourcePath: null });
    await send(api, `${apiUrl}/projects/${code}/ui/objectives`, {
      opId: op(),
      title: "目标",
      description: "",
      definitionOfDone: [],
    });
    const begun = await send(agent, `${agentApi()}/sessions`, {
      cwd: process.cwd(),
      projectCode: code,
      mode: "project",
      agentId: "e2e-shelf",
      displayName: "E2E Shelf",
      clientKind: "playwright",
      role: "SUBAGENT",
      resume: false,
      allowProjectCreate: false,
    });
    sessions.set(code, String(begun.session));
  }
});

test.afterAll(async () => {
  await api.dispose();
  await agent.dispose();
});

async function open(page: Page, hash: string, theme: "light" | "dark" = "light") {
  await page.setViewportSize({ width: 1440, height: 900 });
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
        isWindowMaximized: async () => false,
        onWindowMaximizedChange: () => () => undefined,
        // 宿主的「跳到」：用例拿到回调，当成点了系统通知。
        onNavigate: (listener: (route: string) => void) => {
          state.__navigate = listener;
          return () => undefined;
        },
        copyText: async () => true,
        getMcpConfigs: async () => ({ agentRule: "rule", stdio: "{}", http: "{}" }),
      };
    },
    { endpoint: apiUrl.replace(/\/api\/v1$/u, ""), token: headers.authorization.slice(7) },
  );
  await page.goto(`/${hash}`);
}

/** 切走再切回窗口：读回最新的内容。刚读过的不会重读，等它过了保鲜期。 */
async function refocus(page: Page) {
  await page.waitForTimeout(3_200);
  await page.evaluate(() => {
    document.dispatchEvent(new Event("visibilitychange", { bubbles: true }));
  });
}

const drawer = (page: Page) => page.getByRole("dialog", { name: "任务详情" });
const row = (page: Page, key: string) =>
  page.locator(".atm-shelf tbody tr").filter({ hasText: key });

test("在任务里直接回复：离开「等你处理」，Agent 接着做时拿到原话", async ({ page }) => {
  const key = await task(A.code, "发布到哪个地区");
  await asAgent(A.code, { taskKey: key, operation: "wait_user", waitingFor: "先上哪个地区？" });
  await open(page, "#overview");
  const inbox = page.locator(".atm-inbox-row").filter({ hasText: key });
  await inbox.click();
  const box = drawer(page).getByRole("textbox", { name: "回复 Agent" });
  const send = drawer(page).getByRole("button", { name: "回复", exact: true });
  await expect(send).toBeDisabled();
  await box.fill("先上新加坡，\n别动旧接口。");
  // 抽屉滑进来之后再拍。
  await page.waitForTimeout(500);
  await page.screenshot({ path: resolve(shots, "reply-light.png") });
  // 因为别的原因没发成：答的还是原来那一句，之后换了问题照样拦下。发送途中改不了字。
  const patches = /\/ui\/work-items\/patch/u;
  await page.route(patches, async (route) => {
    await page.waitForTimeout(600);
    await route.fulfill({
      status: 503,
      contentType: "application/json",
      body: JSON.stringify({ error: { code: "E2E_INJECTED", message: "注入的写入故障" } }),
    });
  });
  await box.press("Control+Enter");
  await expect(box).not.toBeEditable();
  await expect(drawer(page).getByRole("alert")).toContainText("注入的写入故障");
  await page.unroute(patches);
  await expect(box).toBeEditable();
  // 写到一半，Agent 换了问题、抽屉也刷新了：第一次发送被拒绝，字还在；看过新问题再发才算数。
  await asAgent(A.code, { taskKey: key, operation: "wait_user", waitingFor: "直接上正式版？" });
  await refocus(page);
  await expect(drawer(page)).toContainText("直接上正式版？");
  await box.press("Control+Enter");
  await expect(drawer(page).getByRole("alert")).toContainText("Agent 换了问题：直接上正式版？");
  await expect(box).toHaveValue("先上新加坡，\n别动旧接口。");
  // 看过了第二个问题，Agent 又换成第三个：照样拦下。
  await asAgent(A.code, { taskKey: key, operation: "wait_user", waitingFor: "先上哪个地区？" });
  await refocus(page);
  await expect(drawer(page)).toContainText("先上哪个地区？");
  await box.press("Control+Enter");
  await expect(drawer(page).getByRole("alert")).toContainText("Agent 换了问题：先上哪个地区？");
  // Agent 不等了、自己接着做：草稿还在，照样能发。
  await asAgent(A.code, { taskKey: key, operation: "start" });
  await refocus(page);
  await expect(drawer(page).getByText("等你回复")).toHaveCount(0);
  await expect(box).toHaveValue("先上新加坡，\n别动旧接口。");
  await box.press("Control+Enter");
  await expect(box).toHaveCount(0);
  await expect(inbox).toHaveCount(0);
  const ack = await asAgent(A.code, { taskKey: key, operation: "start" });
  expect(ack.replies).toMatchObject([
    { task_key: key, question: "先上哪个地区？", reply: "先上新加坡，\n别动旧接口。" },
  ]);
  expect((await asAgent(A.code, { taskKey: key, operation: "start" })).replies).toBeUndefined();
});

test("搁置整条线，各处不再提；在搁置页多选恢复，Agent 一动也会自己回来", async ({ page }) => {
  const line = await task(A.code, "先放一放的整条线");
  const stuck = await task(A.code, "等硬件到货", { parent: line });
  await asAgent(A.code, { taskKey: stuck, operation: "block", blockedReason: "支架没到" });
  await asUser(A.code, { taskKey: stuck, operation: "shelve" });
  const other = await task(B.code, "另一个项目里放着的");
  await asUser(B.code, { taskKey: other, operation: "shelve" });

  await open(page, `#project:${A.code}`);
  await page.evaluate(
    ([code, key]) => (window as any).__navigate(`task:${code}:${key}`),
    [A.code, line],
  );
  await expect(drawer(page).getByRole("heading", { name: "先放一放的整条线" })).toBeVisible();
  await drawer(page).getByRole("button", { name: "搁置", exact: true }).click();
  await page
    .getByRole("dialog", { name: "搁到哪天？" })
    .getByRole("button", { name: "一直搁置" })
    .click();
  await expect(drawer(page).getByText("已搁置")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(drawer(page)).toHaveCount(0);
  await expect(page.locator(".atm-content").getByText("先放一放的整条线")).toHaveCount(0);

  await page.locator(".atm-sidebar").getByRole("button", { name: "工作区" }).click();
  await page.locator(".atm-sidebar").getByRole("button", { name: "搁置", exact: true }).click();
  for (const key of [line, stuck, other]) await expect(row(page, key)).toHaveCount(1);
  // 点复选框只是选中，不打开任务；勾父任务带上它下面的。
  const bar = page.locator(".atm-shelf-bar");
  await row(page, line).getByRole("checkbox").click();
  await expect(drawer(page)).toHaveCount(0);
  await expect(row(page, stuck).getByRole("checkbox")).toBeChecked();
  await row(page, other).getByRole("checkbox").press("Space");
  await expect(bar).toContainText("已选 3 项");
  // 只看甲：没筛出来的不算在内。清空之后回到全部，不留一张空表。
  await bar.getByRole("combobox", { name: "项目筛选" }).click();
  await page.getByRole("option", { name: A.name }).click();
  await expect(row(page, other)).toHaveCount(0);
  await expect(bar).toContainText("已选 2 项");
  await page.screenshot({ path: resolve(shots, "shelf-light.png") });
  await bar.getByRole("button", { name: "恢复" }).click();
  await expect(row(page, line)).toHaveCount(0);
  await expect(row(page, stuck)).toHaveCount(0);
  await expect(row(page, other)).toHaveCount(1);
  expect((await view(A.code, stuck)).status).toBe("BLOCKED");

  await asAgent(B.code, { taskKey: other, operation: "start" });
  expect((await view(B.code, other)).shelvedAt).toBeUndefined();
});

test("搁到选好的那天：键盘和鼠标都能选，抽屉、搁置页都写着哪天回来", async ({ page }) => {
  const key = await task(A.code, "等下一批发版");
  await open(page, `#project:${A.code}`);
  const show = () =>
    page.evaluate(([code, id]) => (window as any).__navigate(`task:${code}:${id}`), [A.code, key]);
  await show();
  const shelve = drawer(page).getByRole("button", { name: "搁置", exact: true });
  await shelve.click();
  const box = page.getByRole("dialog", { name: "搁到哪天？" });
  const days = box.getByRole("gridcell");
  await expect(box.getByRole("button", { name: "一直搁置" })).toBeFocused();
  // 键盘：往回走到日历，翻一个月、再往后一天，选中，回来确认。取消就什么都没变。
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("PageDown");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("Enter");
  await expect(box.locator('[aria-selected="true"]')).toBeFocused();
  await expect(box.getByRole("button", { name: /^搁置到 / })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(box).toHaveCount(0);
  await expect(drawer(page)).toBeVisible();
  expect((await view(A.code, key)).shelvedAt).toBeUndefined();

  await shelve.click();
  await box.getByRole("button", { name: "下个月" }).click();
  const target = days.filter({ hasText: /^15$/u });
  await target.click();
  await expect(target).toHaveAttribute("aria-selected", "true");
  await page.waitForTimeout(400);
  await page.screenshot({ path: resolve(shots, "shelve-until-light.png") });
  const confirm = box.getByRole("button", { name: /^搁置到 .*15日$/u });
  const label = ((await confirm.textContent()) ?? "").replace("搁置到 ", "");
  await confirm.click();
  await expect(drawer(page).getByText(`搁置到 ${label}`)).toBeVisible();
  // 最早能选明天，日历就从明天那个月打开：月底那天点一次「下个月」已经是下下个月。
  const first = new Date();
  first.setDate(first.getDate() + 1);
  const until = new Date(Date.UTC(first.getFullYear(), first.getMonth() + 1, 15));
  expect((await view(A.code, key)).shelvedUntil).toBe(until.toISOString().slice(0, 10));

  await open(page, "#shelf", "dark");
  await page.reload();
  await expect(row(page, key)).toContainText(`${label}回来`);
  await page.screenshot({ path: resolve(shots, "shelf-until-dark.png") });
  await show();
  await drawer(page).getByRole("button", { name: "恢复" }).click();
  await shelve.click();
  await box.getByRole("button", { name: "下个月" }).click();
  await target.click();
  await page.waitForTimeout(400);
  await page.screenshot({ path: resolve(shots, "shelve-until-dark.png") });
});

test("一次完成一批：没做完的说清差什么，其余照样关掉；父任务跟着收口", async ({ page }) => {
  const parent = await task(B.code, "旧的大任务");
  const child = await task(B.code, "它的最后一步", { parent });
  const owing = await task(B.code, "还欠一个检查项", { checklist: [{ title: "看过截图" }] });
  const single = await task(A.code, "早就做完的");
  for (const [code, key] of [
    [B.code, parent],
    [B.code, owing],
    [A.code, single],
  ] as const)
    await asUser(code, { taskKey: key, operation: "shelve" });

  await open(page, "#shelf", "dark");
  const bar = page.locator(".atm-shelf-bar");
  await expect(bar.getByRole("button", { name: "完成", exact: true })).toBeDisabled();
  for (const key of [parent, owing, single]) await row(page, key).getByRole("checkbox").click();
  await expect(row(page, child).getByRole("checkbox")).toBeChecked();
  await bar.getByRole("button", { name: "完成", exact: true }).click();
  await page.getByRole("button", { name: "完成", exact: true }).last().click();
  const failed = page.locator(".atm-shelf-failed");
  await expect(failed).toContainText("1 项没有处理成");
  await expect(failed).toContainText(`${owing} 还有 1 条检查项没完成`);
  await page.screenshot({ path: resolve(shots, "shelf-failed-dark.png") });
  for (const key of [parent, child, single]) await expect(row(page, key)).toHaveCount(0);
  await expect(row(page, owing).getByRole("checkbox")).toBeChecked();
  for (const [code, key] of [
    [B.code, parent],
    [B.code, child],
    [A.code, single],
  ] as const)
    expect((await view(code, key)).status).toBe("DONE");
  expect((await view(B.code, owing)).status).not.toBe("DONE");
});

test("列表没读全时先不让批量处理：看不到的下级也会跟着动", async ({ page }) => {
  const line = await task(B.code, "分在两页的线");
  const hidden = await task(B.code, "在第二页的", { parent: line });
  await asUser(B.code, { taskKey: line, operation: "shelve" });
  let broken = true;
  await page.route(new RegExp(`/projects/${B.code}/ui/work-items\\?`, "u"), async (route) => {
    if (route.request().url().includes("cursor="))
      return broken
        ? route.fulfill({
            status: 503,
            contentType: "application/json",
            body: JSON.stringify({ error: { code: "E2E_INJECTED", message: "注入的读取故障" } }),
          })
        : route.continue({
            url: route
              .request()
              .url()
              .replace(/cursor=[^&]*&?/u, ""),
          });
    const response = await route.fetch();
    const body = await response.json();
    const items = body.items.filter((item: { key: string }) => item.key !== hidden);
    return route.fulfill({
      response,
      json: { ...body, items, hasMore: true, nextCursor: "second" },
    });
  });
  await open(page, "#shelf");
  const restore = page.locator(".atm-shelf-bar").getByRole("button", { name: "恢复" });
  await row(page, line).getByRole("checkbox").click();
  await expect(page.locator(".atm-content").getByRole("alert")).toBeVisible();
  await expect(restore).toBeDisabled();
  broken = false;
  await page.locator(".atm-content").getByRole("button", { name: "重试" }).click();
  await expect(row(page, hidden).getByRole("checkbox")).toBeChecked();
  await expect(restore).toBeEnabled();
});

test("最后一个子任务做完：没写验收的父任务自动完成，写了的当场交回来核对", async () => {
  const plain = await task(A.code, "没写验收的父任务");
  const judged = await task(A.code, "要核对的父任务", { acceptance: ["截图看过"] });
  const first = await task(A.code, "甲", { parent: plain });
  const second = await task(A.code, "乙", { parent: judged });
  const closed = await asAgent(A.code, { taskKey: first, operation: "complete" });
  expect(closed.parents_closed).toEqual([{ task_key: plain, title: "没写验收的父任务" }]);
  expect((await view(A.code, plain)).status).toBe("DONE");
  const ready = await asAgent(A.code, { taskKey: second, operation: "complete" });
  expect(ready.parents_ready).toMatchObject([
    { task_key: judged, acceptance: ["截图看过"], next: { operation: "complete" } },
  ]);
  expect((await view(A.code, judged)).status).toBe("READY");

  // 用户刚在父任务上回了话：不跟着关，原话和提醒在同一个回执里，也不给「照发就能关」的下一步。
  const asked = await task(A.code, "问过话的父任务");
  const third = await task(A.code, "丙", { parent: asked });
  await asAgent(A.code, { taskKey: asked, operation: "wait_user", waitingFor: "支持 CSV 吗？" });
  const answer = { taskKey: asked, operation: "reply", reply: "要支持" };
  const stale = { ...answer, waitingFor: "支持 Excel 吗？" };
  const refused = await api.post(`${apiUrl}/projects/${A.code}/ui/work-items/patch`, {
    data: { opId: op(), items: [stale] },
  });
  expect(refused.status()).toBe(409);
  expect(await refused.text()).toContain("支持 CSV 吗？");
  await asUser(A.code, { ...answer, waitingFor: "支持 CSV 吗？" });
  const told = await asAgent(A.code, { taskKey: third, operation: "complete" });
  expect(told.parents_closed).toBeUndefined();
  expect(told.parents_ready).toMatchObject([{ task_key: asked }]);
  expect(told.parents_ready[0].next).toBeUndefined();
  expect(told.replies).toMatchObject([{ task_key: asked, reply: "要支持" }]);
});

test("确认框开着时点了别的任务的通知：框收起，两个任务都不动", async ({ page }) => {
  const first = await task(A.code, "正要取消的");
  const second = await task(A.code, "通知里的");
  await open(page, "#overview");
  const navigate = (key: string) =>
    page.evaluate((route) => (window as any).__navigate(route), `task:${A.code}:${key}`);
  await page.waitForFunction(() => Boolean((window as any).__navigate));
  await navigate(first);
  await expect(drawer(page)).toContainText("正要取消的");
  await drawer(page).getByRole("button", { name: "取消", exact: true }).click();
  const confirm = page.getByRole("alertdialog", { name: "取消任务" });
  await expect(confirm).toBeVisible();
  await navigate(second);
  await expect(drawer(page)).toContainText("通知里的");
  await expect(confirm).toHaveCount(0);
  for (const key of [first, second]) {
    const response = await api.get(`${apiUrl}/projects/${A.code}/ui/work-items/${key}`);
    expect((await response.json()).status).toBe("READY");
  }
});

test("写到一半的证据：再点一次回形针、详情读失败都不丢", async ({ page }) => {
  const key = await task(A.code, "补证据的", { checklist: [{ title: "跑一遍" }] });
  await open(page, "#overview");
  await page.waitForFunction(() => Boolean((window as any).__navigate));
  await page.evaluate((route) => (window as any).__navigate(route), `task:${A.code}:${key}`);
  const clip = drawer(page).getByRole("button", { name: "添加证据" });
  await clip.click();
  const field = drawer(page).getByLabel("证据", { exact: true });
  await field.fill("commit ab06501");
  await clip.click();
  await expect(field).toHaveValue("commit ab06501");
  await expect(field).toBeFocused();
  const detail = new RegExp(`/work-items/${key}`, "u");
  await page.route(detail, (route) =>
    route.fulfill({
      status: 503,
      contentType: "application/json",
      body: JSON.stringify({ error: { code: "E2E_INJECTED", message: "注入的读取故障" } }),
    }),
  );
  await refocus(page);
  await expect(drawer(page)).toContainText("注入的读取故障", { timeout: 15_000 });
  await page.unroute(detail);
  await refocus(page);
  await expect(field).toHaveValue("commit ab06501");
});
