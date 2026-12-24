import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { expect, request as createRequest, test, type Page } from "@playwright/test";
import { en } from "../../../packages/ui/src/i18n/en/index.js";
import { LANGUAGE_NAMES } from "../../../packages/ui/src/i18n/fixed.js";
import { seed, type SeedIo } from "../../../scripts/readme-seed.js";
import { english, englishSeedIo } from "../../../scripts/readme-seed-en.js";
import { agentApi, agentContext } from "./agent.js";

// ADR-018 第 5、6 节（T-1237）：英文界面走一遍主要页面与一个写入流程，可见文字与读屏文字里不得有中文。
// 例外只有三类：用户 / Agent 的数据（项目名、任务标题、进度说明……）、标了 data-diagnostic 的诊断原话、
// 标了 data-user-content 的时间线数据，以及语言本名。
//
// e2e 服务在整轮里共用一个库，别的 spec 已经写进了中文名字的项目和任务。哪些文字算数据，按页面实际收到的
// 应答判定：拦下每个 /api/v1 应答，收集数据字段里的字符串；页面上的中文去掉这些数据之后还剩中文，就是漏翻。
// 服务端生成的说明文字（message、detail、reason、action……）不算数据，不收。
test.use({ locale: "en-US" });

const apiUrl = "http://127.0.0.1:4394/api/v1";
const headers = { authorization: "Bearer e2e-user-token" };
const shots = resolve("output", "playwright");
const CJK = /[\p{Script=Han}\u3000-\u303F\uFF01-\uFF5E]/u;
const PROJECT = "MAPX";

/** 应答里算作用户 / Agent 数据的字段。时间线事件自己的 title / detail 是服务端拼的中文句子，不算；它的 facts 整个算。 */
const DATA_KEYS = new Set([
  "name",
  "displayName",
  "title",
  "code",
  "key",
  "taskKey",
  "entityKey",
  "projectCode",
  "project",
  "summary",
  "note",
  "description",
  "agentId",
  "assigneeAgentId",
  "slug",
  "tags",
  "useWhen",
  "bodyMarkdown",
  "blockedReason",
  "waitingFor",
  "objective",
  "milestone",
  "lastProgress",
  "definitionOfDone",
  "acceptance",
  "completed",
  "next",
  "sourcePath",
  "path",
  "cwd",
  "branch",
  "evidencePaths",
  "appliesTo",
  "actor",
  "who",
]);

function collect(value: unknown, into: Set<string>, asData = false): void {
  if (typeof value === "string") {
    if (asData && CJK.test(value)) into.add(value);
    return;
  }
  if (Array.isArray(value)) {
    for (const item of value) collect(item, into, asData);
    return;
  }
  if (!value || typeof value !== "object") return;
  const object = value as Record<string, unknown>;
  const event = "facts" in object;
  for (const [key, item] of Object.entries(object)) {
    if (key === "facts") collect(item, into, true);
    else if (event && (key === "title" || key === "detail" || key === "summary")) continue;
    else collect(item, into, asData || DATA_KEYS.has(key));
  }
}

/** 拦下页面的 API 应答，把数据字段里的字符串记下来（原样放行应答）。 */
async function recordData(page: Page): Promise<Set<string>> {
  const data = new Set<string>([LANGUAGE_NAMES["zh-CN"]]);
  await page.route("**/api/v1/**", async (route) => {
    const response = await route.fetch();
    const text = await response.text();
    try {
      collect(JSON.parse(text), data);
    } catch {
      // 不是 JSON（下载、空应答）：没有数据可记。
    }
    await route.fulfill({ response, body: text });
  });
  return data;
}

/** 页面上（含读屏文字）去掉数据之后还剩的中文。 */
async function chineseLeaks(page: Page, data: Set<string>): Promise<string[]> {
  return page.evaluate(
    (known) => {
      const cjk = /[\p{Script=Han}\u3000-\u303F\uFF01-\uFF5E]/u;
      const items = known.filter((text) => cjk.test(text)).sort((a, b) => b.length - a.length);
      const strip = (text: string) =>
        items.reduce(
          (rest, item) => (rest.includes(item) ? rest.split(item).join(" ") : rest),
          text,
        );
      const exempt = (element: Element) =>
        element.closest("[data-user-content], [data-diagnostic]") !== null;
      const found: string[] = [];
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        const parent = node.parentElement;
        if (!parent || exempt(parent) || !parent.checkVisibility()) continue;
        const text = node.textContent ?? "";
        if (cjk.test(strip(text))) found.push(text.trim().slice(0, 120));
      }
      for (const element of document.querySelectorAll(
        "[aria-label], [title], [placeholder], [alt]",
      )) {
        if (exempt(element)) continue;
        for (const name of ["aria-label", "title", "placeholder", "alt"]) {
          const value = element.getAttribute(name);
          if (value && cjk.test(strip(value))) found.push(`${name}=${value.slice(0, 120)}`);
        }
      }
      return [...new Set(found)];
    },
    [...data],
  );
}

/** 等这一页的数据都到了：没有加载占位、网络静下来。 */
async function settle(page: Page): Promise<void> {
  await page.waitForLoadState("networkidle");
  await expect(page.locator(".atm-skeleton, .atm-loading-rows")).toHaveCount(0, {
    timeout: 15_000,
  });
  await page.waitForTimeout(300);
}

/** 像用户一样点侧栏（路由只在载入时读 hash，改 hash 不会换页）。「工作区」一组默认折叠，先展开。 */
async function nav(page: Page, label: string): Promise<void> {
  const sidebar = page.locator(".atm-sidebar");
  const button = sidebar.getByRole("button", { name: label, exact: true });
  const disclosure = sidebar.locator(".atm-nav-disclosure");
  if (!(await button.isVisible()) && (await disclosure.getAttribute("aria-expanded")) === "false")
    await disclosure.click();
  await button.click();
  await expect(page.getByRole("heading", { name: label, level: 1 })).toBeVisible();
}

async function expectEnglish(page: Page, data: Set<string>, where: string): Promise<void> {
  await settle(page);
  expect(await chineseLeaks(page, data), where).toEqual([]);
}

test.beforeAll(async () => {
  mkdirSync(shots, { recursive: true });
  // 英文示例数据（README 那份的英文版）：本页面的数据全是英文，看到的就是英文用户的样子。
  const ui = await createRequest.newContext({ extraHTTPHeaders: headers });
  const agent = await agentContext();
  const read = async (response: Awaited<ReturnType<typeof ui.get>>) => {
    if (!response.ok()) throw new Error(`${response.url()} -> ${response.status()}`);
    return (await response.json()) as Record<string, unknown>;
  };
  const io: SeedIo = {
    uiGet: async (path) => read(await ui.get(`${apiUrl}${path}`)),
    uiPost: async (path, body) => read(await ui.post(`${apiUrl}${path}`, { data: body })),
    agentPost: async (path, body) => read(await agent.post(`${agentApi()}${path}`, { data: body })),
  };
  const existing = (await io.uiGet("/projects")) as unknown as Array<{ code: string }>;
  if (!existing.some((project) => project.code === PROJECT)) await seed(englishSeedIo(io));
  await ui.dispose();
  await agent.dispose();
});

test("英文界面：主要页面没有漏翻的中文（数据与诊断原话除外）", async ({ page }) => {
  test.setTimeout(240_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  const data = await recordData(page);
  await page.goto("/#overview");
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.getByRole("heading", { name: en.shell.nav.overview, level: 1 })).toBeVisible();
  await expectEnglish(page, data, "overview");

  for (const route of [
    "projects",
    "my",
    "quick",
    "blockers",
    "shelf",
    "agents",
    "timeline",
    "knowledge",
    "settings",
  ] as const) {
    await nav(page, en.shell.nav[route]);
    await expectEnglish(page, data, route);
  }

  // 项目页与它的每个视图。
  const projectName = english("移动端地图重构");
  await page
    .getByRole("navigation", { name: en.shell.nav.activeProjects })
    .getByRole("button", { name: projectName, exact: true })
    .click();
  await expect(page.getByRole("heading", { name: projectName, level: 1 })).toBeVisible();
  await expectEnglish(page, data, "project");
  const views = page.getByRole("tablist", { name: en.tasks.controls.viewsAria });
  for (const view of ["board", "timeline", "tree", "records", "list"] as const) {
    await views.getByRole("tab", { name: en.tasks.controls.views[view], exact: true }).click();
    await expectEnglish(page, data, `project view ${view}`);
  }

  // 任务抽屉。
  await page
    .getByRole("button", { name: new RegExp(english("重写等轴相机的拖拽与选中判定"), "u") })
    .first()
    .click();
  const drawer = page.getByRole("dialog", { name: en.tasks.drawer.dialogAria });
  await expect(drawer).toBeVisible();
  await expectEnglish(page, data, "task drawer");
  await page.screenshot({ path: resolve(shots, "e2e-english-task-drawer.png") });
  await drawer.getByRole("button", { name: en.tasks.drawer.collapse }).click();
  await expect(drawer).toBeHidden();

  // 数据工具（备份、导入导出）。
  await page.getByRole("button", { name: en.project.page.dataTools }).click();
  await expect(page.getByRole("dialog", { name: en.data.projectData.title })).toBeVisible();
  await expectEnglish(page, data, "data tools");
  await page.keyboard.press("Escape");

  // 全局搜索。
  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog", { name: en.shell.palette.aria });
  await expect(palette).toBeVisible();
  await palette.getByRole("combobox").fill("camera");
  await expectEnglish(page, data, "command palette");
  await page.keyboard.press("Escape");

  // 新建项目向导。
  await nav(page, en.shell.nav.projects);
  await page.getByRole("button", { name: en.projects.create }).first().click();
  const wizard = page.getByRole("dialog", { name: en.projects.wizard.title });
  await expect(wizard).toBeVisible();
  await expectEnglish(page, data, "wizard basics");
  await page.keyboard.press("Escape");
});

test("英文界面：写入流程（新建临时任务）的提示与列表都是英文", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const data = await recordData(page);
  await page.goto("/#quick");
  await expect(
    page.getByRole("heading", { name: en.overview.quickPage.title, level: 1 }),
  ).toBeVisible();
  const title = `Check the English quick task ${Date.now().toString(36)}`;
  await page.getByRole("textbox", { name: en.overview.quickPage.titleAria }).fill(title);
  await page.getByRole("button", { name: en.overview.quickPage.add, exact: true }).click();
  await expect(page.getByText(en.overview.quickPage.added)).toBeVisible();
  await expect(page.getByText(title)).toBeVisible();
  await expectEnglish(page, data, "quick task added");
  await page.screenshot({ path: resolve(shots, "e2e-english-quick-task.png") });
});
