import { execFileSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import {
  expect,
  request as createRequest,
  test,
  type APIRequestContext,
  type Page,
} from "@playwright/test";
import { agentApi, agentContext } from "./agent.js";

const apiUrl = "http://127.0.0.1:4394/api/v1";
// 分离凭证（ATM-T-0503）：场景搭建与界面走用户 token；daemon.json 里的是 Agent token。
const headers = { authorization: "Bearer e2e-user-token" };

/** Agent 建任务的回执（atm_task_create 的 ACK）里新任务的 key。 */
function workItemKey(ack: any): string {
  const entity = (ack.entities as Array<{ entity_type: string; key: string }>).find(
    (e) => e.entity_type === "WORK_ITEM",
  );
  if (!entity) throw new Error(`no WORK_ITEM in ${JSON.stringify(ack)}`);
  return entity.key;
}
const longSidebarProjectName =
  "Codex Agent Permission Preflight And Deployment Readiness Verification";

type ClosingSnapshot = {
  presence: string | null;
  inert: boolean;
  ariaHidden: string | null;
  pointerEvents: string;
  transform: string;
  transitionProperty: string;
  triggerExpanded: string | null;
  triggerFocused: boolean;
};

async function captureClosingState(
  page: Page,
  close: () => Promise<unknown>,
  selector: string,
  options: { inspectSelector?: string; reopenSelector?: string } = {},
): Promise<ClosingSnapshot> {
  const [snapshot] = await Promise.all([
    page.evaluate(
      ({ rootSelector, inspectSelector, reopenSelector }) =>
        new Promise<ClosingSnapshot>((resolveSnapshot, rejectSnapshot) => {
          const timeout = window.setTimeout(() => {
            observer.disconnect();
            rejectSnapshot(new Error(`closing state was not observed for ${rootSelector}`));
          }, 2_500);
          const observe = () => {
            const root = document.querySelector<HTMLElement>(rootSelector);
            if (root?.dataset.presence !== "closing") return;
            const inspected = root.querySelector<HTMLElement>(inspectSelector) ?? root;
            const style = getComputedStyle(inspected);
            const reopen = reopenSelector
              ? document.querySelector<HTMLElement>(reopenSelector)
              : null;
            const result: ClosingSnapshot = {
              presence: root.dataset.presence ?? null,
              inert: root.hasAttribute("inert"),
              ariaHidden: root.getAttribute("aria-hidden"),
              pointerEvents: getComputedStyle(root).pointerEvents,
              transform: style.transform,
              transitionProperty: style.transitionProperty,
              triggerExpanded: reopen?.getAttribute("aria-expanded") ?? null,
              triggerFocused: document.activeElement === reopen,
            };
            reopen?.click();
            window.clearTimeout(timeout);
            observer.disconnect();
            resolveSnapshot(result);
          };
          const observer = new MutationObserver(observe);
          observer.observe(document.documentElement, {
            attributes: true,
            childList: true,
            subtree: true,
            attributeFilter: ["data-presence"],
          });
          observe();
        }),
      {
        rootSelector: selector,
        inspectSelector: options.inspectSelector ?? ":scope",
        reopenSelector: options.reopenSelector ?? null,
      },
    ),
    close(),
  ]);
  return snapshot;
}

async function ensureE2eProjectFixture(api: APIRequestContext): Promise<string[]> {
  const projectsResponse = await api.get(`${apiUrl}/projects`);
  expect(projectsResponse.ok()).toBeTruthy();
  const projects = (await projectsResponse.json()) as Array<{ code: string }>;
  if (!projects.some((project) => project.code === "E2E")) {
    const project = await api.post(`${apiUrl}/projects`, {
      data: {
        name: "E2E 验收项目",
        sourcePath: null,
        code: "E2E",
        description: "真实浏览器验收",
      },
    });
    expect(project.ok()).toBeTruthy();
  }

  const objectivesResponse = await api.get(`${apiUrl}/projects/E2E/objectives`);
  expect(objectivesResponse.ok()).toBeTruthy();
  const objectives = (await objectivesResponse.json()) as Array<{ id: string; title: string }>;
  let objectiveId = objectives.find((objective) => objective.title === "交付桌面体验")?.id;
  if (!objectiveId) {
    const objective = await api.post(`${apiUrl}/projects/E2E/ui/objectives`, {
      data: {
        opId: "e2e-objective-v2",
        title: "交付桌面体验",
        description: "",
        definitionOfDone: [],
      },
    });
    expect(objective.ok()).toBeTruthy();
    objectiveId = ((await objective.json()) as { id: string }).id;
  }

  const expectedTasks = [
    { clientRef: "ready", title: "验证宽屏项目密度", priority: "HIGH" },
    { clientRef: "focus", title: "验证键盘与焦点", priority: "CRITICAL" },
    { clientRef: "search", title: "验证搜索与保存视图", priority: "NORMAL" },
  ] as const;
  const tasksResponse = await api.get(`${apiUrl}/projects/E2E/ui/work-items?limit=100`);
  expect(tasksResponse.ok()).toBeTruthy();
  const taskPage = (await tasksResponse.json()) as {
    items: Array<{ key: string; title: string }>;
  };
  const existingTitles = new Set(taskPage.items.map((task) => task.title));
  const missingTasks = expectedTasks.filter((task) => !existingTitles.has(task.title));
  if (missingTasks.length) {
    const tasks = await api.post(`${apiUrl}/projects/E2E/ui/work-items`, {
      data: {
        opId: `e2e-tasks-${missingTasks.map((task) => task.clientRef).join("-")}-v2`,
        items: missingTasks.map((task) => ({
          ...task,
          objectiveId,
          status: "READY",
          acceptance: [],
          checklist: [],
        })),
      },
    });
    expect(tasks.ok()).toBeTruthy();
  }

  const verifiedResponse = await api.get(`${apiUrl}/projects/E2E/ui/work-items?limit=100`);
  expect(verifiedResponse.ok()).toBeTruthy();
  const verified = (await verifiedResponse.json()) as {
    items: Array<{ key: string; title: string }>;
  };
  return expectedTasks
    .map((expected) => {
      const matches = verified.items.filter((task) => task.title === expected.title);
      expect(matches).toHaveLength(1);
      return matches[0]!.key;
    })
    .sort();
}

test.beforeAll(async () => {
  mkdirSync(resolve("output", "playwright"), { recursive: true });
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  await expect
    .poll(
      async () => {
        try {
          return (await api.get(`${apiUrl}/system/status`)).status();
        } catch {
          return 0;
        }
      },
      { timeout: 30_000 },
    )
    .toBe(200);
  const existing = await api.get(`${apiUrl}/projects`);
  expect(existing.ok()).toBeTruthy();
  const projects = (await existing.json()) as Array<{ code: string }>;
  if (!projects.some((project) => project.code === "AGENTPERM")) {
    const longProject = await api.post(`${apiUrl}/projects`, {
      data: {
        name: "Codex Agent Permission Preflight",
        sourcePath: null,
        code: "AGENTPERM",
        description: "侧栏长项目名称布局回归",
      },
    });
    expect(longProject.ok()).toBeTruthy();
  }
  if (!projects.some((project) => project.code === "SIDEBARLONG")) {
    const veryLongProject = await api.post(`${apiUrl}/projects`, {
      data: {
        name: longSidebarProjectName,
        sourcePath: null,
        code: "SIDEBARLONG",
        description: "侧栏两行项目名称截断回归",
      },
    });
    expect(veryLongProject.ok()).toBeTruthy();
  }
  const firstFixture = await ensureE2eProjectFixture(api);
  const replayedFixture = await ensureE2eProjectFixture(api);
  expect(replayedFixture).toEqual(firstFixture);
  await api.dispose();
});

test("长项目名称保持在侧栏项目按钮内", async ({ page }) => {
  await page.setViewportSize({ width: 1000, height: 768 });
  await page.goto("/#overview");

  const project = page
    .locator(".atm-sidebar")
    .getByRole("button", { name: longSidebarProjectName });
  await expect(project).toHaveAttribute(
    "title",
    `${longSidebarProjectName}\n名称较长，建议改用简洁中文名称。`,
  );
  await expect(project.locator(".atm-nav-project-code")).toHaveCount(0);

  const layout = await project.evaluate((button) => {
    const name = button.querySelector<HTMLElement>(".atm-nav-project-name");
    if (!name) throw new Error("项目导航文本缺失");
    const buttonRect = button.getBoundingClientRect();
    const nameRect = name.getBoundingClientRect();
    const nameStyle = getComputedStyle(name);
    return {
      buttonFits: button.scrollWidth <= button.clientWidth,
      nameFits: nameRect.right <= buttonRect.right,
      nameIsTruncated: name.scrollHeight > name.clientHeight,
      lineClamp: nameStyle.webkitLineClamp,
      lineCount: Math.round(name.clientHeight / Number.parseFloat(nameStyle.lineHeight)),
      overflow: nameStyle.overflow,
      textOverflow: nameStyle.textOverflow,
      whiteSpace: nameStyle.whiteSpace,
    };
  });

  expect(layout).toEqual({
    buttonFits: true,
    nameFits: true,
    nameIsTruncated: true,
    lineClamp: "2",
    lineCount: 2,
    overflow: "hidden",
    textOverflow: "ellipsis",
    whiteSpace: "normal",
  });
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-sidebar-project-ellipsis.png"),
    fullPage: true,
  });
});

test("总览项目卡长名称最多两行并保留全称提示", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  const viewports = [
    { width: 1366, height: 768 },
    { width: 1920, height: 1080 },
    { width: 3440, height: 1440 },
  ];

  for (const [index, viewport] of viewports.entries()) {
    await page.setViewportSize(viewport);
    if (index === 0) await page.goto("/#overview");
    else await page.getByRole("button", { name: "总览", exact: true }).click();

    const project = page
      .locator(".atm-overview-project")
      .filter({ hasText: longSidebarProjectName })
      .first();
    await expect(project).toHaveCount(1);
    await expect(project).toHaveAttribute(
      "title",
      `${longSidebarProjectName}\n名称较长，建议改用简洁中文名称。`,
    );

    const layout = await project.evaluate((card) => {
      const name = card.querySelector<HTMLElement>(".atm-overview-project-name");
      if (!name) throw new Error("总览项目名称缺失");
      const cardRect = card.getBoundingClientRect();
      const nameRect = name.getBoundingClientRect();
      const nameStyle = getComputedStyle(name);
      const naturalName = name.cloneNode(true) as HTMLElement;
      naturalName.style.display = "block";
      naturalName.style.position = "absolute";
      naturalName.style.visibility = "hidden";
      naturalName.style.width = `${name.clientWidth}px`;
      naturalName.style.height = "auto";
      naturalName.style.maxHeight = "none";
      naturalName.style.overflow = "visible";
      naturalName.style.webkitLineClamp = "unset";
      naturalName.style.setProperty("line-clamp", "unset");
      naturalName.style.margin = "0";
      document.body.append(naturalName);
      const naturalNameHeight = naturalName.getBoundingClientRect().height;
      naturalName.remove();
      const lineHeight = Number.parseFloat(nameStyle.lineHeight);
      return {
        cardFits: card.scrollWidth <= card.clientWidth,
        nameFits: nameRect.right <= cardRect.right,
        nameIsTruncated: naturalNameHeight > lineHeight * 2 + 1,
        lineClamp: nameStyle.webkitLineClamp,
        lineCount: Math.round(nameRect.height / lineHeight),
        naturalLineCount: naturalNameHeight / lineHeight,
        overflow: nameStyle.overflow,
        textOverflow: nameStyle.textOverflow,
        whiteSpace: nameStyle.whiteSpace,
      };
    });

    expect(layout.cardFits).toBe(true);
    expect(layout.nameFits).toBe(true);
    expect(layout.lineClamp).toBe("2");
    expect(layout.lineCount).toBeLessThanOrEqual(2);
    expect(layout.naturalLineCount).toBeGreaterThanOrEqual(layout.lineCount);
    expect(layout.nameIsTruncated).toBe(layout.naturalLineCount > 2 + 1 / 24);
    expect(layout.overflow).toBe("hidden");
    expect(layout.textOverflow).toBe("ellipsis");
    expect(layout.whiteSpace).toBe("normal");
    await page.screenshot({
      path: resolve("output", "playwright", `e2e-overview-project-${viewport.width}-dark.png`),
      fullPage: true,
    });
  }
});

// ATM-T-0421：总览卡片原先直接用 client.overview 的 updated_at 顺序，侧栏排好的顺序到首屏就乱了。
test("总览项目卡片与侧栏使用同一份手动顺序", async ({ page }) => {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  const settingsResponse = await api.get(`${apiUrl}/settings`);
  expect(settingsResponse.ok()).toBeTruthy();
  const previous = ((await settingsResponse.json()) as Array<{ key: string; value: unknown }>).find(
    (row) => row.key === "projects.order",
  )?.value;
  const projectsResponse = await api.get(`${apiUrl}/projects`);
  expect(projectsResponse.ok()).toBeTruthy();
  const projects = (
    (await projectsResponse.json()) as Array<{ id: string; name: string; lifecycle: string }>
  ).filter((project) => project.lifecycle === "ACTIVE");
  expect(projects.length).toBeGreaterThanOrEqual(3);
  // 倒过来存：和默认的 updated_at 顺序必然不同，总览若没接手动顺序就对不上。
  const ordered = [...projects].reverse();
  const saved = await api.put(`${apiUrl}/settings/projects.order`, {
    data: { value: { ids: ordered.map((project) => project.id) } },
  });
  expect(saved.ok()).toBeTruthy();

  try {
    await page.setViewportSize({ width: 1920, height: 1080 });
    await page.goto("/#overview");
    const expected = ordered.map((project) => project.name);
    await expect(page.locator(".atm-overview-project .atm-overview-project-name")).toHaveText(
      expected,
    );
    await expect(page.locator(".atm-sidebar .atm-nav-project-name")).toHaveText(expected);
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-overview-project-order.png"),
      fullPage: true,
    });
  } finally {
    const restored = await api.put(`${apiUrl}/settings/projects.order`, {
      data: { value: previous ?? { ids: [] } },
    });
    expect(restored.ok()).toBeTruthy();
    await api.dispose();
  }
});

// ATM-T-0492：/projects 从不返回 TRASHED，原来项目页的恢复按钮永远渲染不出来。
test("项目页的垃圾箱分区能列出并恢复被删项目", async ({ page }) => {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  const existing = (await (await api.get(`${apiUrl}/projects`)).json()) as Array<{ code: string }>;
  const trashedAlready = (await (await api.get(`${apiUrl}/trash/projects`)).json()) as Array<{
    code: string;
  }>;
  if (
    !existing.some((project) => project.code === "TRASHUI") &&
    !trashedAlready.some((project) => project.code === "TRASHUI")
  ) {
    const created = await api.post(`${apiUrl}/projects`, {
      data: { name: "垃圾箱验收项目", sourcePath: null, code: "TRASHUI", description: "e2e" },
    });
    expect(created.ok()).toBeTruthy();
  }
  if (!trashedAlready.some((project) => project.code === "TRASHUI")) {
    expect((await api.post(`${apiUrl}/projects/TRASHUI/trash`)).ok()).toBeTruthy();
  }

  try {
    await page.setViewportSize({ width: 1920, height: 1080 });
    await page.goto("/#projects");
    const grid = page.locator(".atm-project-grid").first();
    await expect(grid.getByText("E2E 验收项目")).toBeVisible();
    await expect(grid.getByText("垃圾箱验收项目")).toHaveCount(0);
    await expect(page.locator(".atm-sidebar").getByText("垃圾箱验收项目")).toHaveCount(0);

    const toggle = page.getByRole("button", { name: "展开垃圾箱" });
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(page.getByText(/垃圾箱（\d+）/u)).toBeVisible();
    const caret = page.locator(".atm-project-trash .atm-engineering-toggle > svg");
    await expect
      .poll(() => caret.evaluate((svg) => getComputedStyle(svg).transform))
      .not.toBe("none");
    await toggle.click();
    const trash = page.locator("#project-trash-content");
    await expect(trash.getByText("垃圾箱验收项目")).toBeVisible();
    // 箭头旋转有过渡，等它转完再截图，免得拍到半程。
    await expect.poll(() => caret.evaluate((svg) => getComputedStyle(svg).transform)).toBe("none");
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-project-trash-1920.png"),
      fullPage: true,
    });

    await trash.getByRole("button", { name: "恢复项目 垃圾箱验收项目" }).click();
    await expect(page.getByText("已从垃圾箱恢复 TRASHUI")).toBeVisible();
    await expect(grid.getByText("垃圾箱验收项目")).toBeVisible();
    await expect(page.locator(".atm-sidebar").getByText("垃圾箱验收项目")).toBeVisible();
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-project-trash-restored-1920.png"),
      fullPage: true,
    });
  } finally {
    await api.dispose();
  }
});

// ATM-T-0494：Agent 撞上垃圾箱项目只能留下请求，用户在总览看见、在垃圾箱里授权或拒绝。
test("Agent 的恢复请求经用户在垃圾箱授权后才恢复", async ({ page }) => {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  const suffix = Date.now().toString(36);
  const code = `RQ${suffix.slice(-4).toUpperCase()}`;
  const name = `请求恢复验收 ${suffix}`;
  // Agent 只有 daemon.json 里的那份 token，走的是 Agent HTTP，不是界面的入口。
  const agent = await agentContext();
  const agentBegin = () =>
    agent.post(`${agentApi()}/sessions`, {
      data: { mode: "project", projectCode: code, agentId: "e2e-restore-agent" },
    });
  const caret = page.locator(".atm-project-trash .atm-engineering-toggle > svg");
  const card = page.locator("#project-trash-content .atm-project").filter({ hasText: name });
  try {
    const created = await api.post(`${apiUrl}/projects`, {
      data: { name, sourcePath: null, code, description: "e2e" },
    });
    expect(created.ok()).toBeTruthy();
    expect((await api.post(`${apiUrl}/projects/${code}/trash`)).ok()).toBeTruthy();

    const blocked = await agentBegin();
    expect(blocked.ok()).toBeFalsy();
    // 3.0 的 Agent 信封是平的（02 §4）：`{ok: false, code, message, details, fix, …}`。
    const blockedBody = (await blocked.json()) as {
      details: { recovery: { request_id: string } };
    };
    expect(blockedBody.details.recovery).toMatchObject({
      action: "await_user_restore_authorization",
    });
    // ATM-T-0503：拿着 daemon.json 令牌直接调授权接口，也过不去。
    const selfApproved = await agent.post(
      `${agentApi()}/trash/restore-requests/${blockedBody.details.recovery.request_id}/approve`,
    );
    expect(selfApproved.status()).toBe(403);
    expect(await selfApproved.text()).toContain("USER_AUTHORIZATION_REQUIRED");

    await page.setViewportSize({ width: 1920, height: 1080 });
    await page.goto("/#overview");
    await expect(
      page.getByText(`e2e-restore-agent 请求恢复垃圾箱里的 ${name}，请在项目 → 垃圾箱授权或拒绝`),
    ).toBeVisible();

    await page.locator(".atm-sidebar").getByRole("button", { name: "项目", exact: true }).click();
    // 有请求时垃圾箱默认展开。
    await expect(page.getByRole("button", { name: "折叠垃圾箱" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    await expect(card.getByText("e2e-restore-agent 请求恢复这个项目")).toBeVisible();
    await expect(card.getByRole("button", { name: `恢复项目 ${name}` })).toHaveCount(0);
    await expect.poll(() => caret.evaluate((svg) => getComputedStyle(svg).transform)).toBe("none");
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-restore-request-1920.png"),
      fullPage: true,
    });

    await card.getByRole("button", { name: `拒绝恢复 ${name}` }).click();
    await expect(page.getByText(`已拒绝 e2e-restore-agent 恢复 ${code} 的请求`)).toBeVisible();
    await expect(card.getByRole("button", { name: `恢复项目 ${name}` })).toBeVisible();
    expect((await agentBegin()).ok()).toBeFalsy();

    // 界面靠 30 秒轮询和窗口聚焦刷新，这里直接重载拿到 Agent 新登记的请求。
    await page.reload();
    await expect(card.getByRole("button", { name: `授权恢复 ${name}` })).toBeVisible();
    await card.getByRole("button", { name: `授权恢复 ${name}` }).click();
    await expect(
      page.getByText(`已授权恢复 ${code}，e2e-restore-agent 可以重新开工`),
    ).toBeVisible();
    await expect(page.locator(".atm-project-grid").first().getByText(name)).toBeVisible();
    const resumed = await agentBegin();
    expect(resumed.status()).toBe(201);
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-restore-request-approved-1920.png"),
      fullPage: true,
    });
  } finally {
    await agent.dispose();
    await api.dispose();
  }
});

test("在缓存新鲜期内切回项目，任务列表立刻还在", async ({ page }) => {
  // staleTime 3 秒内切回来会命中新鲜缓存、queryFn 不执行；归属如果跟着「请求是否跑过」
  // 走，列表就会卡在空白加载态直到下一次网络刷新。
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  const suffix = Date.now().toString(36);
  const projectCode = `SW${suffix.slice(-4).toUpperCase()}`;
  try {
    const project = await api.post(`${apiUrl}/projects`, {
      data: { name: `切换验收 ${suffix}`, sourcePath: null, code: projectCode, description: "" },
    });
    expect(project.ok()).toBeTruthy();
    const objective = await api.post(`${apiUrl}/projects/${projectCode}/ui/objectives`, {
      data: {
        opId: `e2e-switch-objective-${suffix}`,
        title: "验证缓存新鲜期切换",
        description: "",
        definitionOfDone: [],
      },
    });
    expect(objective.ok()).toBeTruthy();
    const objectiveId = String(((await objective.json()) as Record<string, unknown>).id);
    const created = await api.post(`${apiUrl}/projects/${projectCode}/ui/work-items`, {
      data: {
        opId: `e2e-switch-create-${suffix}`,
        items: [
          {
            clientRef: `switch-${suffix}`,
            objectiveId,
            title: `切换验收任务 ${suffix}`,
            description: "",
            type: "TASK",
            priority: "NORMAL",
            status: "READY",
            acceptance: ["切回项目后列表仍在"],
            checklist: [],
            verificationRequired: false,
          },
        ],
      },
    });
    expect([200, 201]).toContain(created.status());

    await page.setViewportSize({ width: 1280, height: 900 });
    await page.goto("/#project:E2E");
    const rows = page.locator("#project-task-panel .atm-table tbody tr");
    await expect(rows.first()).toBeVisible();
    const before = await rows.count();
    expect(before).toBeGreaterThan(0);

    const sidebar = page.locator(".atm-sidebar");
    await sidebar.getByRole("button", { name: `切换验收 ${suffix}`, exact: true }).click();
    await expect(page.getByText(`切换验收任务 ${suffix}`).first()).toBeVisible();
    // 立刻切回：这一步必须落在 staleTime 之内。
    await sidebar.getByRole("button", { name: "E2E 验收项目", exact: true }).click();
    await expect(rows.first()).toBeVisible({ timeout: 1000 });
    expect(await rows.count()).toBe(before);
  } finally {
    await api.dispose();
  }
});

type Reveal = {
  opacity: number;
  transitionProperty: string;
  transitions: Array<{ property: string; duration: number }>;
  focusVisible: boolean;
};

/**
 * 折叠内容一显示（`hidden` 去掉的那一刻，同一个任务里）就记下它的动效，{@link revealed} 取回。
 * 事后在另一次 evaluate 里读会赶上过渡已经播完：token 时长 0.14 s，CI 的 runner 上 click 返回到
 * evaluate 执行就超过了它（W8 关口第四次 CI，读到 opacity 1）。在这里读，样式在这一刻才算出来，
 * @starting-style 的过渡从起点开始，与机器快慢无关。
 */
async function recordReveal(page: Page, selector: string): Promise<void> {
  await page.evaluate((selector) => {
    const body = document.querySelector(selector);
    if (!body) throw new Error(`缺少折叠内容 ${selector}`);
    if (!body.hasAttribute("hidden")) throw new Error(`折叠内容 ${selector} 已经是展开的`);
    const store = window as unknown as { __reveal?: Reveal };
    delete store.__reveal;
    const observer = new MutationObserver(() => {
      if (body.hasAttribute("hidden")) return;
      observer.disconnect();
      const style = getComputedStyle(body);
      store.__reveal = {
        opacity: Number(style.opacity),
        transitionProperty: style.transitionProperty,
        transitions: body.getAnimations().map((animation) => ({
          property:
            (animation as unknown as { transitionProperty?: string }).transitionProperty ?? "",
          duration: Number(animation.effect?.getComputedTiming().duration ?? 0),
        })),
        // 焦点所在的元素（触发器）是不是键盘焦点态。
        focusVisible: Boolean(document.activeElement?.matches(":focus-visible")),
      };
    });
    observer.observe(body, { attributes: true, attributeFilter: ["hidden"] });
  }, selector);
}

async function revealed(page: Page): Promise<Reveal> {
  const handle = await page.waitForFunction(
    () => (window as unknown as { __reveal?: Reveal }).__reveal ?? null,
  );
  return (await handle.jsonValue()) as Reveal;
}

test("折叠区展开有入场过渡，项目页不因分批返回而抖动", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.addInitScript(() => {
    const store = window as unknown as { __shift: number };
    store.__shift = 0;
    new PerformanceObserver((list) => {
      for (const entry of list.getEntries() as unknown as Array<
        PerformanceEntry & { value: number; hadRecentInput: boolean }
      >) {
        if (!entry.hadRecentInput) store.__shift += entry.value;
      }
    }).observe({ type: "layout-shift", buffered: true });
  });
  await page.goto("/#project:E2E");
  await page.waitForSelector(".atm-table tbody tr, .atm-task-card");
  await page.waitForTimeout(2000);

  // 各个请求先后返回时内容不应该把下面的东西顶走。0.1 是 Web Vitals 的「良好」线。
  const shift = await page.evaluate(() => (window as unknown as { __shift: number }).__shift);
  expect(shift, `项目页累计布局偏移 ${shift}`).toBeLessThan(0.1);

  // 折叠区展开：以前是硬切，现在与弹层同一套 token 时长的淡入。
  const diagnostics = page.getByRole("region", { name: "项目诊断" });
  await recordReveal(page, "#project-diagnostics-content");
  await diagnostics.getByRole("button", { name: "展开项目诊断" }).click();
  const motion = await revealed(page);
  // 时长取设计 token，不写死毫秒数：token 调了，用例跟着 token 走。
  const tokenDuration = await page.evaluate(() =>
    Number.parseFloat(
      getComputedStyle(document.documentElement).getPropertyValue("--atm-duration-hover"),
    ),
  );
  expect(motion.opacity).toBeLessThan(1);
  expect(motion.transitions.map((transition) => transition.property).sort()).toEqual([
    "opacity",
    "transform",
  ]);
  expect(tokenDuration).toBeGreaterThan(0);
  expect(new Set(motion.transitions.map((transition) => transition.duration))).toEqual(
    new Set([tokenDuration]),
  );
  await expect(page.getByRole("region", { name: "工程统计" })).toBeVisible();
});

test("键盘展开折叠区即时呈现，鼠标展开仍有过渡", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  const workspace = page.getByRole("button", { name: "工作区", exact: true });
  const collapse = async () => {
    if ((await workspace.getAttribute("aria-expanded")) === "true") {
      await workspace.click();
      await expect(workspace).toHaveAttribute("aria-expanded", "false");
    }
  };
  // 展开那一刻的动效（recordReveal）；之后再读会赶上过渡已经播完。
  const body = "#atm-workspace-navigation";

  // 鼠标展开：页面刚打开、没有任何键盘交互，:focus-visible 不成立，过渡照旧。
  await page.goto("/#overview");
  await collapse();
  await recordReveal(page, body);
  await workspace.click();
  await expect(workspace).toHaveAttribute("aria-expanded", "true");
  const mouse = await revealed(page);
  expect(mouse.focusVisible, "鼠标点击不进入键盘焦点态").toBe(false);
  expect(mouse.transitions.length, "鼠标展开保留过渡").toBeGreaterThan(0);

  // 键盘展开：必须是真键盘，程序 focus() 不一定成立 :focus-visible。
  await page.reload();
  await collapse();
  await page.locator(".atm-sidebar").getByRole("button", { name: "总览", exact: true }).click();
  let reached = false;
  for (let index = 0; index < 12 && !reached; index += 1) {
    await page.keyboard.press("Tab");
    reached = await page.evaluate(() =>
      Boolean(document.activeElement?.classList.contains("atm-nav-disclosure")),
    );
  }
  expect(reached, "键盘能走到工作区折叠按钮").toBe(true);
  await recordReveal(page, body);
  await page.keyboard.press("Enter");
  await expect(workspace).toHaveAttribute("aria-expanded", "true");
  const keyboard = await revealed(page);
  expect(keyboard.focusVisible, "触发器处于键盘焦点").toBe(true);
  expect(keyboard.transitions.length, "键盘展开不播动效").toBe(0);
  expect(keyboard.transitionProperty).toBe("none");
  expect(keyboard.opacity, "内容立刻就位").toBe(1);
});

test("服务状态灯在侧栏设置行右侧单行显示，顶栏按钮不压住搜索框", async ({ page }) => {
  // 桌面窗口最小宽度 1100；1280 是以前「活动」被挤成一字一行、月亮按钮压住 Ctrl K 的宽度。
  for (const width of [1101, 1280, 1920]) {
    await page.setViewportSize({ width, height: 800 });
    if (width === 1101) await page.goto("/#project:E2E");
    await expect(page.locator(".atm-topbar .atm-service-status")).toHaveCount(0);
    const status = page.locator(".atm-sidebar-footer .atm-service-status");
    await expect(status).toHaveText("本地服务正常");
    await expect(status).toHaveAttribute("data-state", "ok");
    const layout = await page.evaluate(() => {
      const rect = (selector: string) => {
        const element = document.querySelector<HTMLElement>(selector);
        if (!element) throw new Error(`缺少 ${selector}`);
        return element.getBoundingClientRect();
      };
      const bar = document.querySelector<HTMLElement>(".atm-topbar")!;
      const actions = [...document.querySelectorAll<HTMLElement>(".atm-top-actions > *")].map(
        (element) => element.getBoundingClientRect(),
      );
      const statusElement = document.querySelector<HTMLElement>(
        ".atm-sidebar-footer .atm-service-status",
      );
      if (!statusElement) throw new Error("缺少 .atm-service-status");
      const status = statusElement.getBoundingClientRect();
      // 文字每折一行就多一个不同 top 的矩形。
      const range = document.createRange();
      // 只量看得见的那几个字；读屏前缀是 1px 的隐藏元素，不算行。
      range.selectNodeContents(statusElement.lastChild!);
      const lineTops = new Set([...range.getClientRects()].map((line) => Math.round(line.top)));
      const barRect = bar.getBoundingClientRect();
      const barPadding = Number.parseFloat(getComputedStyle(bar).paddingRight);
      const settings = rect(".atm-sidebar-settings");
      const settingsLabel = rect(".atm-sidebar-settings > span");
      return {
        statusLines: lineTops.size,
        statusHeight: status.height,
        // 灯在设置那一行里、文字右边，竖直居中。
        statusInsideRow: status.left > settingsLabel.right && status.right <= settings.right,
        statusCenterOffset: Math.abs(
          status.top + status.height / 2 - (settings.top + settings.height / 2),
        ),
        searchRight: rect(".atm-search-button").right,
        firstActionLeft: Math.min(...actions.map((action) => action.left)),
        lastActionRight: Math.max(...actions.map((action) => action.right)),
        barContentRight: barRect.right - barPadding,
      };
    });
    expect(layout.statusHeight, `${width}px 状态标签高度`).toBeLessThanOrEqual(28);
    expect(layout.statusLines, `${width}px 状态标签行数`).toBe(1);
    expect(layout.statusInsideRow, `${width}px 状态灯在设置行右侧`).toBe(true);
    expect(layout.statusCenterOffset, `${width}px 状态灯与设置行竖直居中`).toBeLessThanOrEqual(1);
    // 不只是不重叠：搜索框和第一个按钮之间要留得出间距。
    expect(
      layout.firstActionLeft - layout.searchRight,
      `${width}px 搜索框与按钮组间距`,
    ).toBeGreaterThanOrEqual(12);
    expect(layout.lastActionRight, `${width}px 按钮组不溢出顶栏`).toBeLessThanOrEqual(
      layout.barContentRight + 0.5,
    );
  }
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.locator(".atm-sidebar-footer").screenshot({
    path: resolve("output", "playwright", "e2e-sidebar-service-status-1280.png"),
  });
});

test("侧栏默认精简、工作区可折叠且设置固定在底部", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#overview");

  const sidebar = page.locator(".atm-sidebar");
  const workspace = sidebar.getByRole("button", { name: "工作区", exact: true });
  await expect(sidebar.getByRole("button", { name: "总览", exact: true })).toBeVisible();
  await expect(sidebar.getByRole("button", { name: "项目", exact: true })).toBeVisible();
  await expect(workspace).toHaveAttribute("aria-expanded", "false");
  await expect(sidebar.getByRole("button", { name: "Agent", exact: true })).toHaveCount(0);
  await expect(sidebar.getByRole("button", { name: "设置", exact: true })).toBeVisible();
  await expect(sidebar.getByText("本地优先 · 每项目独立数据库")).toHaveCount(0);

  await workspace.focus();
  await page.keyboard.press("Enter");
  await expect(workspace).toHaveAttribute("aria-expanded", "true");
  await expect(sidebar.getByRole("button", { name: "Agent", exact: true })).toBeVisible();
  await sidebar.getByRole("button", { name: "Agent", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Agent", exact: true })).toBeVisible();
  await page.reload();
  await expect(workspace).toHaveAttribute("aria-expanded", "true");

  await workspace.click();
  await expect(workspace).toHaveAttribute("aria-expanded", "false");
  await sidebar.getByRole("button", { name: "设置", exact: true }).click();
  await expect(page.getByRole("heading", { name: "设置", exact: true })).toBeVisible();
  await expect(sidebar.getByRole("button", { name: "设置", exact: true })).toHaveAttribute(
    "aria-current",
    "page",
  );
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= document.documentElement.clientWidth,
    ),
  ).toBe(true);
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-sidebar-workspace-collapsed.png"),
    fullPage: true,
  });
});

test("1366、1920、3440 桌面密度和项目管理信息均可用", async ({ page }) => {
  const viewports = [
    { width: 1366, height: 768 },
    { width: 1920, height: 1080 },
    { width: 3440, height: 1440 },
  ];
  for (const [index, viewport] of viewports.entries()) {
    await page.setViewportSize(viewport);
    if (index === 0) await page.goto("/#overview");
    else await page.getByRole("button", { name: "总览", exact: true }).click();
    await expect(page.getByRole("heading", { name: "总览", exact: true })).toBeVisible();
    await expect(page.getByText("进行中项目")).toBeVisible();
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= document.documentElement.clientWidth,
      ),
    ).toBe(true);
    await page
      .getByRole("button", { name: /E2E 验收项目/u })
      .first()
      .click();
    await expect(page.getByRole("region", { name: "项目管理摘要" })).toBeVisible();
    await expect(page.getByRole("region", { name: "项目诊断" })).toBeVisible();
    await expect(page.getByRole("columnheader", { name: "阻塞 / 等待" })).toBeVisible();
    await page.screenshot({
      path: resolve("output", "playwright", `e2e-project-${viewport.width}.png`),
      fullPage: true,
    });
  }
});

test("工程统计可点击折叠并用键盘展开", async ({ page }) => {
  let engineeringRequests = 0;
  page.on("request", (request) => {
    if (request.url().includes("/engineering-metrics")) engineeringRequests += 1;
  });
  await page.goto("/#project:E2E");
  // 工程统计收在默认折叠的诊断区里；诊断区折叠时子面板不挂载，更不会取数。
  const diagnostics = page.getByRole("region", { name: "项目诊断" });
  await expect(diagnostics.getByRole("button", { name: "展开项目诊断" })).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await expect(page.getByRole("region", { name: "工程统计" })).toHaveCount(0);
  await diagnostics.getByRole("button", { name: "展开项目诊断" }).click();
  const region = page.getByRole("region", { name: "工程统计" });
  const expand = region.getByRole("button", { name: "展开工程统计" });
  await expect(expand).toHaveAttribute("aria-expanded", "false");
  await expect(page.locator("#engineering-metrics-content")).toBeHidden();
  await page.waitForTimeout(250);
  expect(engineeringRequests).toBe(0);
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-engineering-collapsed.png"),
    fullPage: true,
  });

  await expand.focus();
  await page.keyboard.press("Enter");
  const collapse = region.getByRole("button", { name: "折叠工程统计" });
  await expect(collapse).toHaveAttribute("aria-expanded", "true");
  await expect.poll(() => engineeringRequests).toBe(1);
  await expect(page.locator("#engineering-metrics-content")).toBeVisible();

  await collapse.click();
  await expect(region.getByRole("button", { name: "展开工程统计" })).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  expect(engineeringRequests).toBe(1);
});

// W8g（W2 peer r3 P2-02）：读从不当场扫。有源码目录、还没统计过的项目显示「还没有统计」并指向刷新，
// 不说目录有问题；用户点「刷新统计」才当场扫一次（refresh=true 只出现在这一次请求里）。
test("有源码目录但还没统计过：提示去刷新，点「刷新统计」当场算出来", async ({ page }) => {
  const code = `EM${Date.now().toString(36).slice(-4).toUpperCase()}`;
  const repo = resolve("output", `e2e-metrics-${code}`);
  rmSync(repo, { recursive: true, force: true });
  mkdirSync(join(repo, "src"), { recursive: true });
  writeFileSync(join(repo, "src", "main.rs"), "fn main() {}\nfn other() {}\n");
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=e2e", "-c", "user.email=e2e@example.invalid", ...args], {
      cwd: repo,
      stdio: "ignore",
      windowsHide: true,
    });
  git("init", "-q");
  git("add", ".");
  git("commit", "-q", "-m", "init");
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  try {
    const created = await api.post(`${apiUrl}/projects`, {
      data: { name: "工程统计验收", sourcePath: repo, code, description: "" },
    });
    expect(created.ok(), await created.text()).toBeTruthy();

    const metricsRequests: string[] = [];
    page.on("request", (request) => {
      if (request.url().includes("/engineering-metrics")) metricsRequests.push(request.url());
    });
    await page.goto(`/#project:${code}`);
    const diagnostics = page.getByRole("region", { name: "项目诊断" });
    await diagnostics.getByRole("button", { name: "展开项目诊断" }).click();
    const region = page.getByRole("region", { name: "工程统计" });
    await region.getByRole("button", { name: "展开工程统计" }).click();
    await expect(region.getByText("还没有统计", { exact: true })).toBeVisible();
    await expect(region.getByText("点「刷新统计」，按本地 Git 与文件算一次")).toBeVisible();
    await expect(region.getByText("此项目暂不可统计")).toHaveCount(0);
    expect(metricsRequests).toHaveLength(1);
    expect(metricsRequests[0]).not.toContain("refresh");
    await region.screenshot({
      path: resolve("output", "playwright", "e2e-engineering-no-data.png"),
    });

    await region.getByRole("button", { name: "刷新统计" }).click();
    await expect(region.getByText("Source LOC")).toBeVisible();
    await expect(region.getByText(/^HEAD [0-9a-f]{10}/u)).toBeVisible();
    expect(metricsRequests).toHaveLength(2);
    expect(metricsRequests[1]).toContain("refresh=true");
    await region.screenshot({
      path: resolve("output", "playwright", "e2e-engineering-refreshed.png"),
    });
  } finally {
    await api.dispose();
    rmSync(repo, { recursive: true, force: true });
  }
});

test("MCP bridge 观测默认折叠、按需读取并使用 30 秒刷新", async ({ page }) => {
  await page.addInitScript(
    ({ endpoint, token }) => {
      const observation = {
        sampledAt: "2026-08-27T03:02:03.000Z",
        metric: "PRIVATE_BYTES" as const,
        totalPrivateBytes: 64 * 1024 * 1024,
        bridges: [
          {
            pid: 4101,
            ownerPid: 101,
            ownerName: "codex",
            startedAt: "2026-08-27T02:00:00.000Z",
            privateBytes: 31 * 1024 * 1024,
          },
          {
            pid: 4102,
            ownerPid: 202,
            ownerName: "claude",
            startedAt: "2026-08-27T02:01:00.000Z",
            privateBytes: 33 * 1024 * 1024,
          },
        ],
      };
      const state = window as typeof window & {
        __mcpBridgeCalls?: number;
        __mcpBridgeIntervals?: number[];
        __releaseMcpBridgeRequest?: () => void;
        __runMcpBridgeTimers?: () => void;
      };
      state.__mcpBridgeCalls = 0;
      state.__mcpBridgeIntervals = [];
      const nativeSetInterval = window.setInterval.bind(window);
      const nativeClearInterval = window.clearInterval.bind(window);
      let releaseFirstRequest: (() => void) | undefined;
      const firstRequest = new Promise<void>((resolve) => {
        releaseFirstRequest = resolve;
      });
      state.__releaseMcpBridgeRequest = () => {
        releaseFirstRequest?.();
        releaseFirstRequest = undefined;
      };
      const bridgeTimers = new Map<number, () => void>();
      let nextBridgeTimer = 900_000;
      window.setInterval = ((handler: TimerHandler, timeout?: number, ...args: unknown[]) => {
        state.__mcpBridgeIntervals!.push(Number(timeout ?? 0));
        if (timeout === 30_000 && typeof handler === "function") {
          const timer = nextBridgeTimer;
          nextBridgeTimer += 1;
          bridgeTimers.set(timer, () => handler(...args));
          return timer;
        }
        return nativeSetInterval(handler, timeout, ...args);
      }) as typeof window.setInterval;
      window.clearInterval = ((timer?: number) => {
        if (timer !== undefined && bridgeTimers.delete(timer)) return;
        nativeClearInterval(timer);
      }) as typeof window.clearInterval;
      state.__runMcpBridgeTimers = () => {
        for (const tick of bridgeTimers.values()) tick();
      };
      Object.defineProperty(window, "ayanamiDesktop", {
        configurable: true,
        value: {
          notifyRendererReady: () => undefined,
          runtime: { endpoint, token },
          getMcpBridges: async () => {
            state.__mcpBridgeCalls! += 1;
            if (state.__mcpBridgeCalls === 1) await firstRequest;
            return observation;
          },
          minimizeWindow: async () => undefined,
          toggleMaximizeWindow: async () => false,
          isWindowMaximized: async () => false,
          closeWindow: async () => undefined,
          onWindowMaximizedChange: () => () => undefined,
        },
      });
    },
    { endpoint: "http://127.0.0.1:4394", token: "e2e-user-token" },
  );
  await page.goto("/#settings");

  const region = page.getByRole("region", { name: "MCP bridge 观测" });
  const expand = region.getByRole("button", { name: "展开 MCP bridge 观测" });
  await expect(expand).toHaveAttribute("aria-expanded", "false");
  await expect.poll(() => page.evaluate(() => (window as any).__mcpBridgeCalls as number)).toBe(0);

  await expand.focus();
  await page.keyboard.press("Enter");
  await expect(region.getByRole("button", { name: "折叠 MCP bridge 观测" })).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await expect.poll(() => page.evaluate(() => (window as any).__mcpBridgeCalls as number)).toBe(1);
  await page.evaluate(() => (window as any).__runMcpBridgeTimers());
  await page.waitForTimeout(20);
  expect(await page.evaluate(() => (window as any).__mcpBridgeCalls as number)).toBe(1);
  await page.evaluate(() => (window as any).__releaseMcpBridgeRequest());
  await expect(region.getByText("2 个连接")).toBeVisible();
  await expect(region.getByText("64.00 MiB")).toBeVisible();
  await expect(region.getByText("codex")).toBeVisible();
  await expect.poll(() => page.evaluate(() => (window as any).__mcpBridgeCalls as number)).toBe(1);
  expect(
    await page.evaluate(() => ((window as any).__mcpBridgeIntervals as number[]).includes(30_000)),
  ).toBe(true);
  await page.evaluate(() => (window as any).__runMcpBridgeTimers());
  await expect.poll(() => page.evaluate(() => (window as any).__mcpBridgeCalls as number)).toBe(2);
  await expect(region.getByRole("button", { name: "刷新观测" })).toBeEnabled();
  await region.getByRole("button", { name: "折叠 MCP bridge 观测" }).click();
  await page.evaluate(() => (window as any).__runMcpBridgeTimers());
  await page.waitForTimeout(20);
  expect(await page.evaluate(() => (window as any).__mcpBridgeCalls as number)).toBe(2);
  await region.getByRole("button", { name: "展开 MCP bridge 观测" }).click();
  await expect.poll(() => page.evaluate(() => (window as any).__mcpBridgeCalls as number)).toBe(3);
  await expect(region.getByRole("button", { name: "刷新观测" })).toBeEnabled();
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-mcp-bridge-observation.png"),
    fullPage: true,
  });
  await page.getByRole("button", { name: "切换至暗黑模式" }).click();
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-mcp-bridge-observation-dark.png"),
    fullPage: true,
  });
});

test("全局与项目时间线展示真实任务、进度和记录语义", async ({ page }) => {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  // Agent 专用的路由（begin、建任务、改任务、进度、end）走真实的 Agent HTTP（daemon.json）。
  const agent = await agentContext();
  const suffix = Date.now().toString(36);
  const projectCode = `TL${suffix.toUpperCase()}`;
  const projectName = `时间线语义验收 ${suffix}`;
  const taskTitle = `时间线验收任务 ${suffix}`;
  const progressSummary = `已完成时间线真实事件投影 ${suffix}`;
  const recordTitle = `时间线验收事实 ${suffix}`;
  let sessionId = "";

  const task = async (key: string) => {
    const response = await api.get(`${apiUrl}/projects/${projectCode}/work-items/${key}`);
    expect(response.ok()).toBeTruthy();
    return (await response.json()) as Record<string, any>;
  };
  const patchTask = async (key: string, operation: string, opId: string) => {
    const current = await task(key);
    const response = await agent.post(`${agentApi()}/projects/${projectCode}/work-items/patch`, {
      data: {
        session: sessionId,
        opId,
        items: [{ taskKey: key, expectedVersion: current.version, operation }],
      },
    });
    expect(response.ok()).toBeTruthy();
  };

  try {
    const project = await api.post(`${apiUrl}/projects`, {
      data: {
        name: projectName,
        sourcePath: null,
        code: projectCode,
        description: "隔离的真实时间线浏览器验收",
      },
    });
    expect(project.ok()).toBeTruthy();
    const objective = await api.post(`${apiUrl}/projects/${projectCode}/ui/objectives`, {
      data: {
        opId: `e2e-timeline-objective-${suffix}`,
        title: "验证真实事件语义",
        description: "",
        definitionOfDone: [],
      },
    });
    expect(objective.ok()).toBeTruthy();
    const objectiveId = String(((await objective.json()) as Record<string, any>).id);

    const begin = await agent.post(`${agentApi()}/sessions`, {
      data: {
        cwd: process.cwd(),
        projectCode,
        mode: "project",
        agentId: `e2e-timeline-${suffix}`,
        displayName: `E2E Timeline ${suffix}`,
        clientKind: "playwright",
        role: "SUBAGENT",
        resume: false,
        allowProjectCreate: false,
      },
    });
    expect(begin.ok()).toBeTruthy();
    sessionId = String((await begin.json()).session);

    const created = await agent.post(`${agentApi()}/projects/${projectCode}/work-items`, {
      data: {
        session: sessionId,
        opId: `e2e-timeline-create-${suffix}`,
        items: [
          {
            clientRef: `timeline-${suffix}`,
            objectiveId,
            title: taskTitle,
            description: "验证时间线不再只显示项目摘要已更新",
            type: "TASK",
            priority: "HIGH",
            status: "READY",
            acceptance: ["全局与项目时间线可读"],
            checklist: [],
            verificationRequired: true,
          },
        ],
      },
    });
    expect(created.ok()).toBeTruthy();
    const key = String(workItemKey(await created.json()));

    await patchTask(key, "claim", `e2e-timeline-claim-${suffix}`);
    await patchTask(key, "start", `e2e-timeline-start-${suffix}`);
    const progress = await agent.post(`${agentApi()}/projects/${projectCode}/progress-updates`, {
      data: {
        project: projectCode,
        session: sessionId,
        opId: `e2e-timeline-progress-${suffix}`,
        scope: "task",
        taskKey: key,
        percent: 100,
        summary: progressSummary,
        completed: ["真实事件语义已落库"],
        next: [],
        evidence: [{ kind: "test_result", value: `playwright:timeline:${suffix}` }],
      },
    });
    expect(progress.ok()).toBeTruthy();
    const record = await api.post(`${apiUrl}/projects/${projectCode}/ui/records`, {
      data: {
        opId: `e2e-timeline-record-${suffix}`,
        kind: "FACT",
        title: recordTitle,
        summary: "时间线能够区分记录与任务状态",
        detail: "Playwright 真实服务验收",
        importance: "HIGH",
        scope: "WORK_ITEM",
        workItemKey: key,
      },
    });
    expect(record.ok()).toBeTruthy();
    await patchTask(key, "verify", `e2e-timeline-verify-${suffix}`);
    await patchTask(key, "complete", `e2e-timeline-complete-${suffix}`);

    await page.setViewportSize({ width: 1280, height: 900 });
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto(`/#project:${projectCode}`);
    await page.getByRole("tablist").getByRole("tab", { name: "时间线" }).click();
    await expect(page.getByText(progressSummary)).toBeVisible();
    await expect(page.getByText(recordTitle)).toBeVisible();
    // 类别标签不再重复显示；正文里的「更新进度」就是事件语义。
    await expect(page.getByText(/更新进度/u).first()).toBeVisible();
    await expect(page.getByText("任务进度已更新", { exact: true })).toHaveCount(0);
    await expect(page.locator(".atm-timeline").first()).toContainText(key);
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-project-timeline-readable-dark.png"),
      fullPage: true,
    });

    await page.getByRole("button", { name: "工作区", exact: true }).click();
    await page.getByRole("button", { name: "全局时间线", exact: true }).click();
    await expect(page.getByText(progressSummary)).toBeVisible();
    await expect(page.locator(".atm-timeline").first()).toContainText(key);
    await expect(page.getByText("项目摘要已更新", { exact: true })).toHaveCount(0);
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= document.documentElement.clientWidth,
      ),
    ).toBe(true);
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-global-timeline-readable-dark.png"),
      fullPage: true,
    });
  } finally {
    if (sessionId) {
      const close = await agent.post(`${agentApi()}/sessions/${sessionId}/close`, {
        data: {
          project: projectCode,
          opId: `e2e-timeline-close-${suffix}`,
          outcome: "completed",
          summary: "时间线 E2E 清理",
          next: [],
          releaseClaims: true,
        },
      });
      expect(close.ok()).toBeTruthy();
    }
    await api.dispose();
  }
});

test("任务抽屉、搜索和新建任务具有 Esc、焦点圈定与焦点恢复", async ({ page }) => {
  await page.setViewportSize({ width: 1366, height: 768 });
  await page.goto("/#project:E2E");
  await page.locator("html").evaluate((root) => {
    root.dataset.atmDesktop = "true";
  });
  const task = page.getByRole("button", { name: /验证键盘与焦点/u }).first();
  await task.click();
  const drawer = page.getByRole("dialog", { name: "任务详情" });
  await expect(drawer).toBeVisible();
  await expect(drawer.getByRole("button", { name: "关闭", exact: true })).toHaveCount(0);
  const drawerCollapse = drawer.getByRole("button", { name: "收起任务详情" });
  await expect(drawerCollapse).toBeFocused();
  const collapseLayout = await drawerCollapse.evaluate(async (button) => {
    const drawer = button.closest<HTMLElement>(".atm-drawer");
    if (!drawer) throw new Error("任务抽屉缺失");
    // 等滑入结束再量：平移到小数像素时，44px 的按钮会量成 43.99994。
    await Promise.all(drawer.getAnimations().map((animation) => animation.finished));
    const buttonBox = button.getBoundingClientRect();
    const drawerBox = drawer.getBoundingClientRect();
    return {
      atLeftEdge: buttonBox.left <= drawerBox.left + 1,
      insideDrawer: buttonBox.right <= drawerBox.right,
      width: buttonBox.width,
      height: buttonBox.height,
    };
  });
  expect(collapseLayout.atLeftEdge).toBe(true);
  expect(collapseLayout.insideDrawer).toBe(true);
  expect(collapseLayout.width).toBeGreaterThanOrEqual(44);
  expect(collapseLayout.height).toBeGreaterThanOrEqual(44);
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-drawer-left-collapse.png"),
    fullPage: true,
  });
  /*
   * 抽屉打开时窗口按钮要被盖住。
   *
   * 它们就悬在抽屉标题栏正上方：以前靠给标题栏留 158px 右边距躲开，可按钮仍然是可点的，
   * 伸手去点抽屉里的东西很容易先碰到关闭。现在按钮退到抽屉下面，标题也把那块宽度拿回来。
   */
  const windowChromeCovered = await page.evaluate(() => {
    const chrome = document.createElement("div");
    chrome.className = "atm-window-chrome";
    chrome.dataset.testid = "window-chrome-probe";
    document.body.append(chrome);
    const box = chrome.getBoundingClientRect();
    const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    const layer = (element: Element | null) =>
      element ? Number.parseInt(getComputedStyle(element).zIndex, 10) : Number.NaN;
    const result = {
      chromeLayer: layer(chrome),
      backdropLayer: layer(document.querySelector(".atm-drawer-backdrop")),
      hitsDrawer: Boolean(hit?.closest(".atm-drawer-backdrop")),
      headPaddingRight: Number.parseFloat(
        getComputedStyle(document.querySelector(".atm-drawer-head")!).paddingRight,
      ),
    };
    chrome.remove();
    return result;
  });
  expect(windowChromeCovered.chromeLayer).toBeLessThan(windowChromeCovered.backdropLayer);
  expect(windowChromeCovered.hitsDrawer).toBe(true);
  // 不用再为按钮让出右边那一条，标题能用满整行。
  expect(windowChromeCovered.headPaddingRight).toBeLessThan(158);
  await page.keyboard.press("Shift+Tab");
  expect(await page.evaluate(() => Boolean(document.activeElement?.closest("[role=dialog]")))).toBe(
    true,
  );
  await page.keyboard.press("Escape");
  await expect(drawer).toBeHidden();
  await expect(task).toBeFocused();

  const searchButton = page.getByRole("button", { name: /搜索任务、记录和项目/u });
  await searchButton.click();
  const search = page.getByRole("combobox", { name: "全局搜索" });
  await expect(search).toBeFocused();
  await search.fill("键盘");
  await expect(page.getByRole("option", { name: /验证键盘与焦点/u }).first()).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(searchButton).toBeFocused();

  await page.keyboard.press("Control+n");
  const createDialog = page.getByRole("dialog", { name: "新建任务" });
  await expect(createDialog).toBeVisible();
  await expect(page.locator("#task-title")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(createDialog).toBeHidden();
});

test("transient surfaces 可退出和快速反转，command palette 保持即时卸载", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1366, height: 768 });
  await page.goto("/#project:E2E");

  const task = page.getByRole("button", { name: /验证键盘与焦点/u }).first();
  await task.evaluate((element) => element.setAttribute("data-e2e-presence-trigger", "task"));
  await task.click();
  const drawerBackdrop = page.locator(".atm-drawer-backdrop");
  const drawer = page.getByRole("dialog", { name: "任务详情" });
  await expect(drawerBackdrop).toHaveAttribute("data-presence", "open");
  const drawerClosing = await captureClosingState(
    page,
    () => page.keyboard.press("Escape"),
    ".atm-drawer-backdrop",
    { reopenSelector: '[data-e2e-presence-trigger="task"]' },
  );
  expect(drawerClosing).toMatchObject({
    presence: "closing",
    inert: true,
    ariaHidden: "true",
    pointerEvents: "none",
    triggerFocused: true,
  });
  await expect(drawerBackdrop).toHaveAttribute("data-presence", "open");
  await page.waitForTimeout(360);
  await expect(drawer).toBeVisible();
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-presence-drawer-reopened-dark.png"),
    fullPage: true,
  });
  const finalDrawerClosing = await captureClosingState(
    page,
    () => page.keyboard.press("Escape"),
    ".atm-drawer-backdrop",
  );
  expect(finalDrawerClosing.presence).toBe("closing");
  await expect(drawerBackdrop).toHaveCount(0);
  await expect(task).toBeFocused();

  const createTask = page.getByRole("button", { name: "新建任务", exact: true });
  await createTask.evaluate((element) =>
    element.setAttribute("data-e2e-presence-trigger", "create-task"),
  );
  await createTask.click();
  const modal = page.getByRole("dialog", { name: "新建任务" });
  const modalBackdrop = page
    .locator(".atm-modal-backdrop")
    .filter({ has: page.locator("#create-task-title") });
  const priority = page.getByRole("combobox", { name: "优先级" });
  await priority.evaluate((element) =>
    element.setAttribute("data-e2e-presence-trigger", "priority"),
  );
  await priority.click();
  await expect(page.getByRole("listbox", { name: "优先级" })).toBeVisible();
  const listbox = modal.locator(".atm-select-popover");
  await expect(listbox).toHaveAttribute("data-presence", "open");
  const listboxClosing = await captureClosingState(
    page,
    () => page.keyboard.press("Escape"),
    ".atm-select-popover",
  );
  expect(listboxClosing).toMatchObject({
    presence: "closing",
    inert: true,
    ariaHidden: "true",
  });
  await expect(priority).toBeFocused();
  await expect(modal).toBeVisible();
  await expect(listbox).toHaveCount(0);
  await priority.click();
  await expect(listbox).toHaveAttribute("data-presence", "open");
  const reversingListboxClosing = await captureClosingState(
    page,
    () => priority.click(),
    ".atm-select-popover",
    { reopenSelector: '[data-e2e-presence-trigger="priority"]' },
  );
  expect(reversingListboxClosing).toMatchObject({
    presence: "closing",
    inert: true,
    ariaHidden: "true",
    triggerExpanded: "false",
    triggerFocused: true,
  });
  await expect(priority).toHaveAttribute("aria-expanded", "true");
  await expect(listbox).toHaveAttribute("data-presence", "open");
  await page.waitForTimeout(280);
  await expect(listbox).toHaveCount(1);
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-presence-select-reopened-dark.png"),
    fullPage: true,
  });
  await priority.click();
  await expect(listbox).toHaveCount(0);

  const modalClosing = await captureClosingState(
    page,
    () => modal.getByRole("button", { name: "取消" }).click(),
    ".atm-modal-backdrop",
    { reopenSelector: '[data-e2e-presence-trigger="create-task"]' },
  );
  expect(modalClosing).toMatchObject({
    presence: "closing",
    inert: true,
    ariaHidden: "true",
    triggerFocused: true,
  });
  await expect(modalBackdrop).toHaveAttribute("data-presence", "open");
  await page.waitForTimeout(360);
  await expect(modal).toBeVisible();
  const finalModalClosing = await captureClosingState(
    page,
    () => page.keyboard.press("Escape"),
    ".atm-modal-backdrop",
  );
  expect(finalModalClosing.presence).toBe("closing");
  await expect(modalBackdrop).toHaveCount(0);
  await expect(createTask).toBeFocused();

  const notify = page.getByRole("button", { name: "启动 Agent 会话" });
  await notify.click();
  const notice = page.locator(".atm-notice");
  await expect(notice).toHaveAttribute("data-presence", "open");
  await page.waitForFunction(
    () => document.querySelector(".atm-notice")?.getAttribute("data-presence") === "closing",
    undefined,
    { timeout: 3_500, polling: 25 },
  );
  await notify.click();
  await expect(notice).toHaveAttribute("data-presence", "open");
  await page.waitForTimeout(360);
  await expect(notice).toBeVisible();
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-presence-notice-reopened-dark.png"),
    fullPage: true,
  });

  const searchButton = page.getByRole("button", { name: /搜索任务、记录和项目/u });
  await searchButton.click();
  const command = page.locator(".atm-command");
  await expect(command).toBeVisible();
  expect(await command.evaluate((element) => getComputedStyle(element).transitionDuration)).toBe(
    "0s",
  );
  await page.keyboard.press("Escape");
  expect(await command.count()).toBe(0);

  await page.emulateMedia({ reducedMotion: "reduce" });
  await createTask.click();
  await expect(page.getByRole("dialog", { name: "新建任务" })).toBeVisible();
  const reducedBackdrop = page
    .locator(".atm-modal-backdrop")
    .filter({ has: page.locator("#create-task-title") });
  const reducedPriority = page.getByRole("combobox", { name: "优先级" });
  await reducedPriority.click();
  const reducedSelect = reducedBackdrop.locator(".atm-select");
  const reducedPopover = reducedBackdrop.locator(".atm-select-popover");
  await reducedSelect.evaluate((element) => {
    element.dataset.placement = "top";
  });
  const reducedPopoverClosing = await captureClosingState(
    page,
    () => reducedPriority.click(),
    ".atm-select-popover",
  );
  expect(reducedPopoverClosing).toMatchObject({
    presence: "closing",
    ariaHidden: "true",
    transform: "none",
  });
  await expect(reducedPopover).toHaveCount(0);
  const reducedBackdropClosing = await captureClosingState(
    page,
    () => page.keyboard.press("Escape"),
    ".atm-modal-backdrop",
    { inspectSelector: ".atm-modal" },
  );
  expect(reducedBackdropClosing).toMatchObject({
    presence: "closing",
    ariaHidden: "true",
    transform: "none",
    transitionProperty: "opacity",
  });
  await expect(reducedBackdrop).toHaveCount(0);
});

test("forced-colors 与 reduced-transparency 保留焦点并关闭透明材质", async ({ context, page }) => {
  await page.emulateMedia({ forcedColors: "active" });
  await page.setViewportSize({ width: 1366, height: 768 });
  await page.goto("/#project:E2E");
  expect(await page.evaluate(() => matchMedia("(forced-colors: active)").matches)).toBe(true);

  await page.getByRole("button", { name: "新建任务", exact: true }).click();
  const modal = page.getByRole("dialog", { name: "新建任务" });
  const priority = page.getByRole("combobox", { name: "优先级" });
  await priority.click();
  await page.keyboard.press("Escape");
  await expect(modal).toBeVisible();
  await expect(page.getByRole("listbox", { name: "优先级" })).toHaveCount(0);
  await expect(priority).toBeFocused();
  const focusStyle = await priority.evaluate((element) => {
    const style = getComputedStyle(element);
    return {
      color: style.outlineColor,
      style: style.outlineStyle,
      width: style.outlineWidth,
    };
  });
  expect(focusStyle.style).toBe("solid");
  expect(focusStyle.width).toBe("2px");
  expect(focusStyle.color).not.toBe("rgba(0, 0, 0, 0)");
  expect(
    await page
      .locator(".atm-modal-backdrop")
      .evaluate((element) => getComputedStyle(element).backdropFilter),
  ).toBe("none");
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-forced-colors-focus.png"),
    fullPage: true,
  });

  await page.keyboard.press("Escape");
  await page.emulateMedia({ forcedColors: "none" });
  const cdp = await context.newCDPSession(page);
  await cdp.send("Emulation.setEmulatedMedia", {
    features: [{ name: "prefers-reduced-transparency", value: "reduce" }],
  });
  expect(
    await page.evaluate(() => matchMedia("(prefers-reduced-transparency: reduce)").matches),
  ).toBe(true);
  for (const selector of [".atm-sidebar", ".atm-topbar"]) {
    expect(
      await page.locator(selector).evaluate((element) => getComputedStyle(element).backdropFilter),
    ).toBe("none");
  }
});

test("桌面顶栏停在顶部时与彩雾一体，顶沿是拖动区，Windows 10 的缩放把手交给宿主", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(
    ({ endpoint, token }) => {
      const state = window as any;
      state.__resizeCalls = [];
      state.__maximizedListeners = new Set();
      state.ayanamiDesktop = {
        notifyRendererReady: () => undefined,
        // 界面的数据照常走真实的 e2e 服务（换上用户凭证），总览要有内容才滚得动。
        runtimeRequest: async (input: {
          path: string;
          method?: string;
          headers?: Record<string, string>;
          body?: string;
        }) => {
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
        onWindowMaximizedChange: (listener: (value: boolean) => void) => {
          state.__maximizedListeners.add(listener);
          return () => state.__maximizedListeners.delete(listener);
        },
        onNavigate: () => () => undefined,
        getWindowFrame: async () => "client",
        startWindowResize: async (edge: string) => {
          state.__resizeCalls.push(edge);
          return true;
        },
      };
    },
    { endpoint: apiUrl.replace(/\/api\/v1$/u, ""), token: headers.authorization.slice(7) },
  );
  for (const theme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: theme });
    await page.goto("/#overview");
    await expect(page.locator("html")).toHaveAttribute("data-atm-desktop", "true");
    await page.locator(".atm-page-head, .atm-content h1").first().waitFor();
    const main = page.locator(".atm-main");
    const veil = () =>
      page
        .locator(".atm-topbar")
        .evaluate((element) => getComputedStyle(element, "::before").opacity);
    // 停在顶部：磨砂底完全透明，顶栏和彩雾是一整块，不出现压在标题上的色带。
    await main.evaluate((element) => (element.scrollTop = 0));
    await expect.poll(veil).toBe("0");
    await page.screenshot({
      path: resolve("output", "playwright", `e2e-topbar-at-rest-${theme}.png`),
    });
    expect(await main.evaluate((element) => element.scrollHeight > element.clientHeight + 80)).toBe(
      true,
    );
    // 内容滚到顶栏下面：磨砂底浮出来。
    await main.evaluate((element) => (element.scrollTop = 200));
    await expect.poll(veil).toBe("1");
    await page.screenshot({
      path: resolve("output", "playwright", `e2e-topbar-scrolled-${theme}.png`),
    });
    await main.evaluate((element) => (element.scrollTop = 0));
    await expect.poll(veil).toBe("0");
  }

  const region = (selector: string) =>
    page
      .locator(selector)
      .first()
      .evaluate((element) => getComputedStyle(element).getPropertyValue("-webkit-app-region"));
  // 顶沿那一条贴着窗口上沿、和顶栏上内边距一样高；外壳气口拖、主区域与顶栏本身不拖。
  expect(await region(".atm-shell")).toBe("drag");
  expect(await region(".atm-main")).toBe("no-drag");
  expect(await region(".atm-topbar")).toBe("no-drag");
  expect(await region(".atm-titlebar-edge")).toBe("drag");
  const edge = await page.locator(".atm-titlebar-edge").evaluate((element) => ({
    box: element.getBoundingClientRect().toJSON(),
    paddingTop: getComputedStyle(element.parentElement!).paddingTop,
  }));
  expect(edge.box.y).toBe(0);
  expect(`${edge.box.height}px`).toBe(edge.paddingTop);
  expect(await region('[data-testid="window-minimize"]')).toBe("no-drag");

  // Windows 10（宿主报 "client"）：七个贴边把手，排在整个界面后面，按下交给宿主。
  const handles = page.locator(".atm-window-edge");
  await expect(handles).toHaveCount(7);
  expect(await region(".atm-window-edge")).toBe("no-drag");
  expect(
    await page.evaluate(() => {
      const shell = document.querySelector(".atm-shell")!;
      const edges = document.querySelector(".atm-window-edges")!;
      return Boolean(shell.compareDocumentPosition(edges) & Node.DOCUMENT_POSITION_FOLLOWING);
    }),
  ).toBe(true);
  const left = await page.locator('.atm-window-edge[data-edge="left"]').boundingBox();
  expect(left?.x).toBe(0);
  await page.mouse.move(left!.x + left!.width / 2, left!.y + left!.height / 2);
  await page.mouse.down();
  await page.mouse.up();
  const bottomRight = await page.locator('.atm-window-edge[data-edge="bottomRight"]').boundingBox();
  await page.mouse.move(bottomRight!.x + 6, bottomRight!.y + 6);
  await page.mouse.down({ button: "right" });
  await page.mouse.up({ button: "right" });
  await page.mouse.down();
  await page.mouse.up();
  await expect
    .poll(() => page.evaluate(() => (window as any).__resizeCalls as string[]))
    .toEqual(["left", "bottomRight"]);
  // 最大化时没有缩放把手。
  await page.evaluate(() => {
    for (const listener of (window as any).__maximizedListeners) listener(true);
  });
  await expect(handles).toHaveCount(0);
});

test("两张任务表格行与项目 tabs 可完整键盘操作并恢复焦点", async ({ page }) => {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  // Agent 专用的路由（begin、建任务、改任务、进度、end）走真实的 Agent HTTP（daemon.json）。
  const agent = await agentContext();
  const suffix = Date.now().toString(36);
  const title = `表格键盘验收 ${suffix}`;
  let sessionId = "";
  try {
    const objectivesResponse = await api.get(`${apiUrl}/projects/E2E/objectives`);
    expect(objectivesResponse.ok()).toBeTruthy();
    const objectives = (await objectivesResponse.json()) as Array<{ id: string }>;
    expect(objectives.length).toBeGreaterThan(0);

    const begin = await agent.post(`${agentApi()}/sessions`, {
      data: {
        cwd: process.cwd(),
        projectCode: "E2E",
        mode: "project",
        agentId: `e2e-table-keyboard-${suffix}`,
        displayName: `E2E Table Keyboard ${suffix}`,
        clientKind: "playwright",
        role: "SUBAGENT",
        resume: false,
        allowProjectCreate: false,
      },
    });
    expect(begin.ok()).toBeTruthy();
    sessionId = String((await begin.json()).session);

    const created = await agent.post(`${agentApi()}/projects/E2E/work-items`, {
      data: {
        session: sessionId,
        opId: `e2e-table-keyboard-create-${suffix}`,
        items: [
          {
            clientRef: `table-keyboard-${suffix}`,
            objectiveId: objectives[0]!.id,
            title,
            description: "验证项目与跨项目任务表格键盘入口",
            type: "TASK",
            priority: "NORMAL",
            status: "READY",
            acceptance: ["Enter 与 Space 可打开，Escape 恢复焦点"],
            checklist: [],
            verificationRequired: false,
          },
        ],
      },
    });
    expect(created.ok()).toBeTruthy();
    const taskKey = String(workItemKey(await created.json()));
    const patchTask = async (operation: "claim" | "start") => {
      const currentResponse = await api.get(`${apiUrl}/projects/E2E/work-items/${taskKey}`);
      expect(currentResponse.ok()).toBeTruthy();
      const current = (await currentResponse.json()) as { version: number };
      const response = await agent.post(`${agentApi()}/projects/E2E/work-items/patch`, {
        data: {
          session: sessionId,
          opId: `e2e-table-keyboard-${operation}-${suffix}`,
          items: [{ taskKey, expectedVersion: current.version, operation }],
        },
      });
      expect(response.ok()).toBeTruthy();
    };
    await patchTask("claim");
    await patchTask("start");

    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/#project:E2E");
    const tabs = page.getByRole("tablist", { name: "项目任务视图" });
    for (const tab of await tabs.getByRole("tab").all()) {
      await expect(tab).toHaveAttribute("aria-controls", "project-task-panel");
    }
    const listTab = tabs.getByRole("tab", { name: "列表" });
    await expect(listTab).toHaveAttribute("tabindex", "0");
    await listTab.focus();
    await page.keyboard.press("ArrowRight");
    const boardTab = tabs.getByRole("tab", { name: "看板" });
    await expect(boardTab).toBeFocused();
    await expect(boardTab).toHaveAttribute("aria-selected", "true");
    await page.keyboard.press("End");
    const recordsTab = tabs.getByRole("tab", { name: "记录" });
    await expect(recordsTab).toBeFocused();
    await page.keyboard.press("Home");
    await expect(listTab).toBeFocused();
    await expect(page.getByRole("tabpanel")).toHaveAttribute("id", "project-task-panel");
    await expect(page.getByRole("tabpanel")).toHaveAttribute(
      "aria-labelledby",
      "project-task-tab-list",
    );

    const projectRow = page.getByRole("row", { name: new RegExp(`打开任务 ${taskKey}`) });
    await projectRow.focus();
    await page.keyboard.press(" ");
    const projectDrawer = page.getByRole("dialog", { name: "任务详情" });
    await expect(projectDrawer).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(projectDrawer).toBeHidden();
    await expect(projectRow).toBeFocused();

    await page.getByRole("button", { name: "工作区", exact: true }).click();
    await page.getByRole("button", { name: "活动任务", exact: true }).click();
    const globalRow = page.getByRole("row", { name: new RegExp(`打开任务 ${taskKey}`) });
    await globalRow.focus();
    await page.keyboard.press("Enter");
    const globalDrawer = page.getByRole("dialog", { name: "任务详情" });
    await expect(globalDrawer).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(globalDrawer).toBeHidden();
    await expect(globalRow).toBeFocused();
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-task-table-keyboard-dark.png"),
      fullPage: true,
    });
  } finally {
    if (sessionId) {
      const close = await agent.post(`${agentApi()}/sessions/${sessionId}/close`, {
        data: {
          project: "E2E",
          opId: `e2e-table-keyboard-close-${suffix}`,
          // 任务开了工没做完：completed 会被 UNFINISHED_CLAIMS 拒绝（ATM-T-1191），照实以 paused 收尾。
          outcome: "paused",
          summary: "任务表格键盘 E2E 清理",
          next: [],
          releaseClaims: true,
        },
      });
      expect(close.ok()).toBeTruthy();
    }
    await api.dispose();
  }
});

test("四类项目 Modal 保持自绘控件、焦点恢复与数据工具入口", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1366, height: 768 });
  await page.goto("/#project:E2E");

  const createTask = page.getByRole("button", { name: "新建任务", exact: true });
  await createTask.click();
  const taskDialog = page.getByRole("dialog", { name: "新建任务" });
  await expect(taskDialog).toBeVisible();
  await expect(taskDialog.locator("#task-title")).toBeFocused();
  await expect(taskDialog.locator("select")).toHaveCount(0);
  const priority = taskDialog.getByRole("combobox", { name: "优先级" });
  await priority.click();
  await expect(page.getByRole("option", { name: "普通", exact: true })).toBeVisible();
  await page.getByRole("option", { name: "低", exact: true }).click();
  await expect(priority).toContainText("低");
  await page.keyboard.press("Escape");
  await expect(taskDialog).toBeHidden();
  await expect(createTask).toBeFocused();

  await page.getByRole("tab", { name: "记录", exact: true }).click();
  const createRecord = page.getByRole("button", { name: "新建记录", exact: true });
  await createRecord.click();
  const recordDialog = page.getByRole("dialog", { name: "新建项目记录" });
  await expect(recordDialog).toBeVisible();
  await expect(recordDialog.locator("#record-title")).toBeFocused();
  await expect(recordDialog.locator("select")).toHaveCount(0);
  const recordKind = recordDialog.getByRole("combobox", { name: "记录类型" });
  await recordKind.click();
  await expect(page.getByRole("option", { name: "决策", exact: true })).toBeVisible();
  await page.getByRole("option", { name: "约束", exact: true }).click();
  await expect(recordKind).toContainText("约束");
  await page.keyboard.press("Escape");
  await expect(recordDialog).toBeHidden();
  await expect(createRecord).toBeFocused();

  const openUpdate = page.getByRole("button", { name: "发布项目更新", exact: true });
  await openUpdate.click();
  const updateDialog = page.getByRole("dialog", { name: "发布项目更新" });
  await expect(updateDialog).toBeVisible();
  await expect(updateDialog.getByRole("button", { name: "关闭" })).toBeFocused();
  await expect(updateDialog.getByText("生成确定性草稿", { exact: true })).toBeVisible();
  await expect(updateDialog.getByRole("button", { name: "生成更新草稿" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(updateDialog).toBeHidden();
  await expect(openUpdate).toBeFocused();

  const openData = page.getByRole("button", { name: "数据工具", exact: true });
  await openData.click();
  const dataDialog = page.getByRole("dialog", { name: "备份、恢复与数据交换" });
  await expect(dataDialog).toBeVisible();
  await expect(dataDialog.getByRole("button", { name: "关闭" }).first()).toBeFocused();
  await expect(dataDialog.getByRole("button", { name: "立即备份" })).toBeVisible();
  await expect(dataDialog.getByRole("button", { name: "导出 .aytproj" })).toBeVisible();
  await expect(dataDialog.getByRole("button", { name: "导出 JSON" })).toBeVisible();
  await expect(dataDialog.getByRole("button", { name: "导出 CSV" })).toBeVisible();
  await expect(dataDialog.locator('input[type="file"][accept*=".md"]')).toBeVisible();
  await expect(dataDialog.getByRole("button", { name: "生成预览" })).toBeDisabled();
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-project-data-modal-dark.png"),
    fullPage: true,
  });
  await page.keyboard.press("Escape");
  await expect(dataDialog).toBeHidden();
  await expect(openData).toBeFocused();
});

// W6c：数据工具里导出 .aytproj，再从「导入项目包」把它导入为新项目（代码被占时预填空着的代码）。
test("数据工具导出项目包后，从导入项目包导入为新项目", async ({ page }) => {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  try {
    const existing = (await (await api.get(`${apiUrl}/projects`)).json()) as Array<{
      code: string;
    }>;
    if (!existing.some((project) => project.code === "PKGUI")) {
      const created = await api.post(`${apiUrl}/projects`, {
        data: { name: "项目包验收", sourcePath: null, code: "PKGUI", description: "e2e" },
      });
      expect(created.ok()).toBeTruthy();
    }
    await page.goto("/#project:PKGUI");
    await page.getByRole("button", { name: "数据工具", exact: true }).click();
    const dataDialog = page.getByRole("dialog", { name: "备份、恢复与数据交换" });
    await dataDialog.getByRole("button", { name: "导出 .aytproj" }).click();
    const exported = page.getByText(/导出完成：.*PKGUI-.*\.aytproj/u);
    await expect(exported).toBeVisible();
    const path = ((await exported.textContent()) ?? "").replace(/^.*导出完成：/u, "").trim();
    const name = path.split(/[\\/]/u).pop() ?? "";
    expect(name).toMatch(/^PKGUI-.*\.aytproj$/u);

    const row = dataDialog.locator(".atm-row", { hasText: name });
    await expect(row).toBeVisible();
    await row.getByRole("button", { name: "预览" }).click();
    const preview = dataDialog.getByTestId("package-preview");
    await expect(preview).toContainText("PKGUI · 项目包验收");
    await expect(preview).toContainText("已被占用");
    const code = dataDialog.getByLabel("导入后的项目代码");
    await expect(code).toHaveValue("PKGUI2");
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-project-package-import.png"),
      fullPage: true,
    });
    await code.fill("pkgcopy");
    await expect(code).toHaveValue("PKGCOPY");
    await preview.getByRole("button", { name: "导入为新项目" }).click();
    await expect(page.getByText("已导入为新项目 PKGCOPY")).toBeVisible();
    await expect(preview).toBeHidden();

    const projects = (await (await api.get(`${apiUrl}/projects`)).json()) as Array<{
      code: string;
      name: string;
    }>;
    expect(projects.find((project) => project.code === "PKGCOPY")?.name).toBe("项目包验收");
    expect(projects.some((project) => project.code === "PKGUI")).toBeTruthy();
  } finally {
    await api.dispose();
  }
});

// peer W5 r2：3.0 的备份是整库的，恢复必须指明范围。两个备份入口都要真的能备份、列出、按自己的范围恢复。
test("项目与知识库的备份入口：立即备份后列出，并按项目、按知识库恢复", async ({ page }) => {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  try {
    const existing = (await (await api.get(`${apiUrl}/projects`)).json()) as Array<{
      code: string;
    }>;
    if (!existing.some((project) => project.code === "BACKUPUI")) {
      const created = await api.post(`${apiUrl}/projects`, {
        data: { name: "备份验收项目", sourcePath: null, code: "BACKUPUI", description: "e2e" },
      });
      expect(created.ok()).toBeTruthy();
    }

    await page.goto("/#project:BACKUPUI");
    await page.getByRole("button", { name: "数据工具", exact: true }).click();
    const dataDialog = page.getByRole("dialog", { name: "备份、恢复与数据交换" });
    await dataDialog.getByRole("button", { name: "立即备份" }).click();
    await expect(page.getByText("项目备份已创建并校验")).toBeVisible();
    const projectRestore = dataDialog.getByRole("button", { name: "恢复", exact: true }).first();
    await expect(projectRestore).toBeVisible();
    await projectRestore.click();
    const confirmProject = page.getByRole("alertdialog", { name: "恢复项目" });
    await confirmProject.getByRole("button", { name: "恢复", exact: true }).click();
    await expect(page.getByText("项目已从备份恢复")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dataDialog).toBeHidden();

    // 备份里要有知识库：先存一条（kept），备份之后再存一条（dropped），恢复后只剩前一条。
    const suffix = Date.now().toString(36);
    const saveKnowledge = async (slug: string, title: string) => {
      const saved = await api.post(`${apiUrl}/knowledge`, {
        data: {
          opId: `backup-ui-${slug}`,
          expectedVersion: 0,
          slug,
          title,
          summary: "备份入口验收",
          bodyMarkdown: "# body",
        },
      });
      expect(saved.ok()).toBeTruthy();
    };
    const kept = `备份前的知识 ${suffix}`;
    const dropped = `备份后的知识 ${suffix}`;
    await saveKnowledge(`backup-kept-${suffix}`, kept);

    // 只改 hash 的 goto 不会重新载入，先离开再进设置页。
    await page.goto("about:blank");
    await page.goto("/#settings");
    const panel = page.getByTestId("knowledge-backup-panel");
    await expect(panel.getByText("备份包含本地共享知识库")).toBeVisible();
    await panel.getByRole("button", { name: "立即备份" }).click();
    await expect(page.getByText("备份已创建并校验", { exact: true })).toBeVisible();
    await saveKnowledge(`backup-dropped-${suffix}`, dropped);
    const knowledgeRestore = panel.getByRole("button", { name: "恢复", exact: true }).first();
    await expect(knowledgeRestore).toBeVisible();
    await knowledgeRestore.click();
    const confirmKnowledge = page.getByRole("alertdialog", { name: "恢复知识库" });
    await confirmKnowledge.getByRole("button", { name: "恢复", exact: true }).click();
    await expect(page.getByText("知识库已从备份恢复")).toBeVisible();

    await page.goto("about:blank");
    await page.goto("/#knowledge");
    const list = page.locator(".atm-knowledge-list-item");
    await expect(list.filter({ hasText: kept })).toHaveCount(1);
    await expect(list.filter({ hasText: dropped })).toHaveCount(0);
  } finally {
    await api.dispose();
  }
});

test("Agent 页按身份聚合重复 Session 并保留历史数量", async ({ page }) => {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  // Agent 专用的路由（begin、建任务、改任务、进度、end）走真实的 Agent HTTP（daemon.json）。
  const agent = await agentContext();
  const suffix = Date.now().toString(36);
  const agentId = `e2e-dedupe-${suffix}`;
  const displayName = `E2E Duplicate Agent ${suffix}`;
  const begin = async () => {
    const response = await agent.post(`${agentApi()}/sessions`, {
      data: {
        cwd: process.cwd(),
        projectCode: "E2E",
        mode: "project",
        agentId,
        displayName,
        clientKind: "playwright",
        role: "PRIMARY",
        resume: false,
        allowProjectCreate: false,
      },
    });
    expect(response.ok()).toBeTruthy();
    return String((await response.json()).session);
  };
  const close = async (sessionId: string) => {
    const response = await agent.post(`${agentApi()}/sessions/${sessionId}/close`, {
      data: {
        project: "E2E",
        opId: `e2e-close-${crypto.randomUUID()}`,
        outcome: "completed",
        summary: "Agent 聚合 E2E 清理",
        next: [],
        releaseClaims: true,
      },
    });
    expect(response.ok()).toBeTruthy();
  };

  const closedSession = await begin();
  await close(closedSession);
  const onlineSession = await begin();
  try {
    await page.goto("/#agents");
    const project = page.locator(".agent-project-group").filter({
      has: page.locator(".agent-project-title").getByText("E2E", { exact: true }),
    });
    const card = project.locator(".agent-session-card").filter({ hasText: displayName });
    await expect(project).toHaveCount(1);
    await expect(card).toHaveCount(1);
    await expect(card).toContainText("2 个 Session");
    await card.getByText(/详细上下文与历史/u).click();
    await expect(card.getByLabel("历史 Session")).toContainText(closedSession);
    await expect(card.getByLabel("历史 Session")).toContainText(onlineSession);
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= document.documentElement.clientWidth,
      ),
    ).toBe(true);
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-agent-deduplicated.png"),
      fullPage: true,
    });
  } finally {
    await close(onlineSession);
    await api.dispose();
  }
});

test("Agent Git context、冲突警告、刷新与项目执行 Session 可读", async ({ page }) => {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  // Agent 专用的路由（begin、建任务、改任务、进度、end）走真实的 Agent HTTP（daemon.json）。
  const agent = await agentContext();
  const suffix = Date.now().toString(36);
  const sessions: string[] = [];
  const begin = async (label: string) => {
    const response = await agent.post(`${agentApi()}/sessions`, {
      data: {
        cwd: process.cwd(),
        projectCode: "E2E",
        mode: "project",
        agentId: `e2e-git-context-${label}-${suffix}`,
        displayName: `E2E Git Context ${label} ${suffix}`,
        clientKind: "playwright",
        role: "SUBAGENT",
        resume: false,
        allowProjectCreate: false,
      },
    });
    expect(response.ok()).toBeTruthy();
    const sessionId = String((await response.json()).session);
    sessions.push(sessionId);
    return sessionId;
  };
  const close = async (sessionId: string) => {
    const response = await agent.post(`${agentApi()}/sessions/${sessionId}/close`, {
      data: {
        project: "E2E",
        opId: `e2e-git-context-close-${crypto.randomUUID()}`,
        outcome: "completed",
        summary: "Git Context E2E 清理",
        next: [],
        releaseClaims: true,
      },
    });
    expect(response.ok()).toBeTruthy();
  };

  const primarySession = await begin("primary");
  await begin("conflict");
  const listedTasks = await api.get(`${apiUrl}/projects/E2E/ui/work-items?limit=100`);
  expect(listedTasks.ok()).toBeTruthy();
  const taskList = ((await listedTasks.json()) as { items: Array<Record<string, any>> }).items;
  const task = taskList.find((item) => item.title === "验证键盘与焦点");
  expect(task).toBeTruthy();
  const claim = await agent.post(`${agentApi()}/projects/E2E/work-items/patch`, {
    data: {
      session: primarySession,
      opId: `e2e-git-context-claim-${suffix}`,
      items: [
        {
          taskKey: task.key,
          expectedVersion: task.version,
          operation: "claim",
        },
      ],
    },
  });
  expect(claim.ok()).toBeTruthy();

  try {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/#agents");
    const project = page.locator(".agent-project-group").filter({
      has: page.locator(".agent-project-title").getByText("E2E", { exact: true }),
    });
    const primary = project
      .locator(".agent-session-card")
      .filter({ hasText: `E2E Git Context primary ${suffix}` });
    await expect(primary).toHaveCount(1);
    await expect(primary).toContainText(task.key);
    await expect(primary).toContainText("子 Agent");
    await expect(primary).toContainText("在线");

    const agents = await api.get(`${apiUrl}/projects/E2E/agents`);
    expect(agents.ok()).toBeTruthy();
    const agentPage = (await agents.json()) as { items: Array<Record<string, any>> };
    const agentRows = agentPage.items;
    const primaryAgent = agentRows.find((agent) => agent.id === primarySession);
    expect(primaryAgent).toBeTruthy();
    const primaryGit = primaryAgent.git as Record<string, any>;
    expect(String(primaryGit.branch || "")).not.toBe("");
    expect(String(primaryGit.worktreeRoot || "")).not.toBe("");
    expect(String(primaryGit.head || "")).not.toBe("");
    await expect(primary).toContainText(String(primaryGit.branch));
    await expect(primary).toContainText(String(primaryGit.worktreeRoot).split("\\").pop()!);

    await primary.getByText(/详细上下文与历史/u).click();
    await expect(primary).toContainText("工作目录");
    await expect(primary).toContainText("HEAD");
    await expect(primary).toContainText("持续时间");
    await expect(primary).toContainText(/clean|dirty|未观察/u);

    const warning = page.locator('.agent-conflicts[role="status"]');
    await expect(warning).toContainText("同一 Worktree");
    await expect(warning).toContainText("同一 Git branch");

    const refreshResponse = page.waitForResponse(
      (response) =>
        response.url().includes(`/projects/E2E/sessions/${primarySession}/git-context/refresh`) &&
        response.request().method() === "POST" &&
        response.ok(),
    );
    await primary.getByRole("button", { name: "刷新 Git" }).click();
    await refreshResponse;
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-agent-git-context-dark.png"),
      fullPage: true,
    });

    await page.getByRole("button", { name: "E2E 验收项目", exact: true }).click();
    const projectAgents = page
      .locator(".atm-panel")
      .filter({ has: page.getByRole("heading", { name: "Agent 与领取" }) });
    await expect(projectAgents).toContainText(`E2E Git Context primary ${suffix}`);
    await expect(projectAgents).toContainText(task.key);

    await page
      .getByRole("button", { name: /验证键盘与焦点/u })
      .first()
      .click();
    const drawer = page.getByRole("dialog", { name: "任务详情" });
    await expect(drawer).toBeVisible();
    // 键盘走得到：从第一个往回一步就是最后一个，回车展开。它要等会话读到才出现。
    await expect(drawer.locator(".atm-drawer-more > summary")).toBeVisible();
    await drawer.getByRole("button", { name: "收起任务详情" }).press("Shift+Tab");
    await expect(drawer.locator(".atm-drawer-more > summary")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(drawer.getByRole("heading", { name: "执行 Session" })).toBeVisible();
    await expect(drawer).toContainText(`E2E Git Context primary ${suffix}`);
    await expect(drawer).toContainText(String(primaryGit.branch));
    await expect(drawer).toContainText("Worktree");
    await expect(drawer).toContainText("HEAD");
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-task-drawer-execution-session-dark.png"),
      fullPage: true,
    });
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= document.documentElement.clientWidth,
      ),
    ).toBe(true);
  } finally {
    for (const sessionId of sessions) await close(sessionId);
    await api.dispose();
  }
});

test("设置页展示 Agent 规则与 Skill 状态并可预览 managed block", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.addInitScript(
    ({ endpoint, token }) => {
      const installed = { state: "INSTALLED", version: 1 };
      (window as any).ayanamiDesktop = {
        notifyRendererReady: () => undefined,
        runtime: { endpoint, token },
        getAgentIntegrations: async () => [
          {
            client: "CODEX",
            mcpInstalled: true,
            sharesRuleAndSkillsWith: null,
            cliAvailable: true,
            rule: { ...installed, path: "C:\\Users\\tester\\.codex\\AGENTS.md" },
            skills: {
              state: "INSTALLED",
              skills: [
                { name: "atm-plan", ...installed },
                { name: "atm-task", ...installed },
                { name: "atm-knowledge", ...installed },
              ],
            },
          },
          {
            client: "CLAUDE",
            mcpInstalled: true,
            sharesRuleAndSkillsWith: null,
            cliAvailable: true,
            rule: { ...installed, path: "C:\\Users\\tester\\.claude\\CLAUDE.md" },
            skills: {
              state: "INSTALLED",
              skills: [
                { name: "atm-plan", ...installed },
                { name: "atm-task", ...installed },
                { name: "atm-knowledge", ...installed },
              ],
            },
          },
          {
            client: "CLAUDE_CODE",
            mcpInstalled: false,
            sharesRuleAndSkillsWith: "CLAUDE",
            cliAvailable: false,
            rule: { ...installed, path: "C:\\Users\\tester\\.claude\\CLAUDE.md" },
            skills: {
              state: "INSTALLED",
              skills: [
                { name: "atm-plan", ...installed },
                { name: "atm-task", ...installed },
                { name: "atm-knowledge", ...installed },
              ],
            },
          },
          {
            client: "KIMI_CODE",
            mcpInstalled: false,
            sharesRuleAndSkillsWith: null,
            cliAvailable: true,
            rule: {
              state: "NOT_INSTALLED",
              version: null,
              path: "C:\\Users\\tester\\.kimi-code\\AGENTS.md",
            },
            skills: {
              state: "NOT_INSTALLED",
              skills: [
                { name: "atm-plan", state: "NOT_INSTALLED", version: null },
                { name: "atm-task", state: "NOT_INSTALLED", version: null },
                { name: "atm-knowledge", state: "NOT_INSTALLED", version: null },
              ],
            },
          },
          {
            client: "GROK_BUILD",
            mcpInstalled: false,
            sharesRuleAndSkillsWith: null,
            cliAvailable: false,
            rule: {
              state: "NOT_INSTALLED",
              version: null,
              path: "C:\\Users\\tester\\.grok\\AGENTS.md",
            },
            skills: {
              state: "NOT_INSTALLED",
              skills: [
                { name: "atm-plan", state: "NOT_INSTALLED", version: null },
                { name: "atm-task", state: "NOT_INSTALLED", version: null },
                { name: "atm-knowledge", state: "NOT_INSTALLED", version: null },
              ],
            },
          },
        ],
        manageAgentIntegration: async (client: string) => ({
          report: null,
          preview: {
            current: "Personal rule.",
            proposed: `<!-- AYANAMI_TASK_MANAGER:BEGIN -->\n## ${client}\n<!-- AYANAMI_TASK_MANAGER:END -->`,
          },
        }),
        getMcpConfigs: async () => ({
          streamableHttp: "{}",
          stdio: "{}",
          generic: "{}",
          agentRule: "ATM",
        }),
        getAutoLaunch: async () => false,
        setAutoLaunch: async () => false,
        getUpdateStatus: async () => ({
          phase: "VERIFY",
          outcome: "ERROR",
          code: "VERIFY_FAILED",
          message: "package checksum mismatch",
          action: "更新包校验失败，请重新生成并投递完整安装包。",
          at: "2026-08-26T12:00:00.000Z",
          version: null,
        }),
        checkForUpdates: async () => ({
          phase: "READY",
          outcome: "SUCCESS",
          code: "UPDATE_READY",
          message: "9.0.1 已就绪，点击「立即更新」重启生效",
          action: "新版本已就绪，点击「立即更新」重启生效。",
          at: "2026-08-26T12:01:00.000Z",
          version: "9.0.1",
        }),
        applyUpdate: async () => ({
          phase: "INSTALL",
          outcome: "IN_PROGRESS",
          code: "INSTALLING",
          message: "正在安装 9.0.1，完成后会自动重新打开",
          action: "正在安装更新，完成后会自动重新打开。",
          at: "2026-08-26T12:02:00.000Z",
          version: "9.0.1",
        }),
        copyText: async () => true,
        minimizeWindow: async () => undefined,
        toggleMaximizeWindow: async () => false,
        isWindowMaximized: async () => false,
        closeWindow: async () => undefined,
        onWindowMaximizedChange: () => () => undefined,
        onNavigate: () => () => undefined,
      };
    },
    { endpoint: apiUrl, token: headers.authorization.replace("Bearer ", "") },
  );
  await page.goto("/#settings");

  const updateDiagnostics = page.getByTestId("update-diagnostics");
  await expect(updateDiagnostics).toContainText("自动更新");
  await expect(updateDiagnostics).toContainText("package checksum mismatch");
  await expect(updateDiagnostics).toContainText("更新包校验失败");
  await expect(updateDiagnostics.getByRole("button", { name: "立即更新" })).toHaveCount(0);
  await updateDiagnostics.getByRole("button", { name: "立即检查" }).click();
  await expect(updateDiagnostics).toContainText("9.0.1 已就绪");
  await expect(updateDiagnostics).toContainText("可更新");
  await updateDiagnostics.screenshot({
    path: resolve("output", "playwright", "e2e-update-diagnostics-dark.png"),
  });
  await updateDiagnostics.getByRole("button", { name: "立即更新" }).click();
  await expect(updateDiagnostics).toContainText("正在安装 9.0.1");
  await expect(updateDiagnostics).toContainText("安装中");
  await expect(updateDiagnostics.getByRole("button", { name: "立即更新" })).toHaveCount(0);
  await expect(updateDiagnostics.getByRole("button", { name: "立即检查" })).toBeDisabled();
  await updateDiagnostics.screenshot({
    path: resolve("output", "playwright", "e2e-update-installing-dark.png"),
  });

  const codex = page.locator(".atm-integration-card").filter({ hasText: "Codex" });
  await expect(codex).toContainText("MCP");
  await expect(codex).toContainText("全局 ATM 规则");
  await expect(codex).toContainText("atm-plan");
  await expect(codex).toContainText("atm-task");
  await expect(codex).toContainText("atm-knowledge");
  await codex.getByRole("button", { name: "预览修改" }).click();
  await expect(page.getByText("Codex 规则修改预览")).toBeVisible();
  await expect(page.locator(".atm-integration-preview pre")).toContainText(
    "AYANAMI_TASK_MANAGER:BEGIN",
  );
  const claudeCode = page.locator(".atm-integration-card").filter({ hasText: "Claude Code" });
  await expect(claudeCode).toContainText("与 Claude Desktop 共用");
  await expect(claudeCode).toContainText("未检测到");
  await expect(claudeCode.getByRole("button", { name: "安装" })).toBeDisabled();
  await claudeCode.scrollIntoViewIfNeeded();
  await claudeCode.screenshot({
    path: resolve("output", "playwright", "e2e-claude-code-integration-dark.png"),
  });
  // Kimi Code 和其他客户端一样出现在接入列表里，可一键安装。
  const kimi = page.locator(".atm-integration-card").filter({ hasText: "Kimi Code" });
  await expect(kimi).toContainText("全局 ATM 规则");
  await expect(kimi).toContainText("atm-knowledge");
  await expect(kimi.getByRole("button", { name: "安装" })).toBeEnabled();
  await expect(kimi.getByRole("button", { name: "预览修改" })).toBeEnabled();
  await kimi.scrollIntoViewIfNeeded();
  await kimi.screenshot({
    path: resolve("output", "playwright", "e2e-kimi-code-integration-dark.png"),
  });
  // 没装 Grok Build：说明要先装哪一个，安装按钮不可用。
  const grok = page.locator(".atm-integration-card").filter({ hasText: "Grok Build" });
  await expect(grok).toContainText("未检测到，请先安装 Grok Build");
  await expect(grok.getByRole("button", { name: "安装" })).toBeDisabled();
});

test("项目视图、全局搜索和保存视图走真实 API", async ({ page }, testInfo) => {
  const savedViewName = `E2E 可开始 ${testInfo.repeatEachIndex}-${Date.now().toString(36)}`;
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/#project:E2E");
  await page.getByRole("tab", { name: "看板" }).click();
  await expect(page.getByText("未开始", { exact: true })).toBeVisible();
  await page.getByRole("tab", { name: "时间线", exact: true }).click();
  await expect(page.getByText(/创建任务/u).first()).toBeVisible();
  await page.getByRole("tab", { name: "记录", exact: true }).click();
  await expect(page.getByText("还没有项目记录")).toBeVisible();
  await page.getByRole("tab", { name: "列表" }).click();

  const taskSort = page.getByRole("button", { name: "按任务排序" });
  const prioritySort = page.getByRole("button", { name: "按优先级排序" });
  const statusSort = page.getByRole("button", { name: "按状态排序" });
  const updatedSort = page.getByRole("button", { name: "按更新时间排序" });
  await expect(page.getByRole("columnheader", { name: /任务/u })).toHaveAttribute(
    "aria-sort",
    "descending",
  );
  const taskNumbers = async () =>
    (await page.locator(".atm-table tbody tr td:first-child .atm-key").allTextContents()).map(
      (key) => Number(/-T-(\d+)$/u.exec(key.trim())?.[1] ?? -1),
    );
  const descendingTaskNumbers = await taskNumbers();
  expect(descendingTaskNumbers).toEqual(
    [...descendingTaskNumbers].sort((left, right) => right - left),
  );
  await taskSort.click();
  await expect(page.getByRole("columnheader", { name: /任务/u })).toHaveAttribute(
    "aria-sort",
    "ascending",
  );
  const ascendingTaskNumbers = await taskNumbers();
  expect(ascendingTaskNumbers).toEqual(
    [...ascendingTaskNumbers].sort((left, right) => left - right),
  );
  await taskSort.click();
  // 对账与工程统计收在默认折叠的诊断区里，量间距前先展开。两块都在展开体内量，不受入场位移影响
  // （3.0 没有投影面板：原来量投影到对账，现在量对账到工程统计）。
  await page
    .getByRole("region", { name: "项目诊断" })
    .getByRole("button", { name: "展开项目诊断" })
    .click();
  await expect(page.locator(".atm-project-reconcile")).toBeVisible();
  const spacing = await page.evaluate(() => {
    const engineering = document
      .querySelector('.atm-diagnostics-body [aria-label="工程统计"]')
      ?.getBoundingClientRect();
    const reconcile = document.querySelector(".atm-project-reconcile")?.getBoundingClientRect();
    const metrics = document.querySelector(".atm-metrics")?.getBoundingClientRect();
    const taskPanel = document.querySelector("#project-task-panel")?.getBoundingClientRect();
    return {
      reconcileGap: engineering && reconcile ? engineering.top - reconcile.bottom : -1,
      // 加载状态条只在出错或续读时出现，改用指标卡与任务面板之间的间距。
      taskPanelGap: metrics && taskPanel ? taskPanel.top - metrics.bottom : -1,
    };
  });
  expect(spacing.reconcileGap).toBeGreaterThanOrEqual(16);
  expect(spacing.taskPanelGap).toBeGreaterThanOrEqual(10);
  await page.locator(".atm-content").screenshot({
    path: resolve("output", "playwright", "project-task-spacing-number-sort.png"),
  });
  await prioritySort.click();
  await expect(page.getByRole("columnheader", { name: /优先级/u })).toHaveAttribute(
    "aria-sort",
    "descending",
  );
  await expect(page.locator(".atm-table tbody tr").first()).toContainText("验证键盘与焦点");
  await prioritySort.click();
  await expect(page.getByRole("columnheader", { name: /优先级/u })).toHaveAttribute(
    "aria-sort",
    "ascending",
  );
  await expect(page.locator(".atm-table tbody tr").first()).toContainText("验证搜索与保存视图");
  await statusSort.click();
  await expect(page.getByRole("columnheader", { name: /状态/u })).toHaveAttribute(
    "aria-sort",
    "descending",
  );
  await expect(page.locator(".atm-table th[aria-sort]")).toHaveCount(1);
  await updatedSort.click();
  await expect(page.getByRole("columnheader", { name: /更新/u })).toHaveAttribute(
    "aria-sort",
    "descending",
  );
  await expect(page.locator(".atm-table th[aria-sort]")).toHaveCount(1);

  await expect(page.locator(".atm-filterbar select")).toHaveCount(0);
  const statusFilter = page.getByRole("combobox", { name: "状态筛选" });
  await statusFilter.click();
  const statusSelect = statusFilter.locator("..");
  await expect(statusSelect).toHaveAttribute("data-open-input", "pointer");
  expect(
    await statusSelect.locator(".atm-select-popover").evaluate((element) =>
      getComputedStyle(element)
        .transitionDuration.split(",")
        .some((duration) => duration.trim() !== "0s"),
    ),
  ).toBe(true);
  await page.getByRole("option", { name: "可开始" }).click();
  await expect(statusFilter).toContainText("可开始");

  const progressSourceFilter = page.getByRole("combobox", { name: "进度来源筛选" });
  await progressSourceFilter.focus();
  await page.keyboard.press("ArrowDown");
  const progressSourceSelect = progressSourceFilter.locator("..");
  await expect(progressSourceSelect).toHaveAttribute("data-open-input", "keyboard");
  await expect(page.getByRole("option", { name: "人工报告" })).toBeVisible();
  await expect(page.getByRole("option", { selected: true })).toBeFocused();
  expect(
    await progressSourceSelect
      .locator(".atm-select-popover")
      .evaluate((element) => getComputedStyle(element).transitionDuration),
  ).toBe("0s");
  expect(
    await progressSourceSelect
      .locator(".atm-select-trigger > svg")
      .evaluate((element) => getComputedStyle(element).transitionDuration),
  ).toBe("0s");
  await page.waitForTimeout(250);
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-custom-select-dark.png"),
    fullPage: true,
  });
  await page.keyboard.press("Escape");
  await expect(progressSourceFilter).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(progressSourceSelect).toHaveAttribute("data-open-input", "keyboard");
  await expect(page.getByRole("option", { selected: true })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(progressSourceFilter).toBeFocused();

  // 桌面端不支持 window.prompt，保存视图走应用内输入框；原生弹窗一旦回来，这里等不到输入框。
  await page.getByRole("button", { name: "保存当前" }).click();
  const saveViewDialog = page.getByRole("dialog", { name: "保存当前视图" });
  await saveViewDialog.getByLabel("视图名称").fill(savedViewName);
  await saveViewDialog.getByRole("button", { name: "保存", exact: true }).click();
  await expect(saveViewDialog).toHaveCount(0);
  await page.getByRole("combobox", { name: "保存视图" }).click();
  await expect(page.getByRole("option", { name: savedViewName })).toHaveCount(1);
  await page.keyboard.press("Escape");

  await page.keyboard.press("Control+k");
  await page.getByRole("combobox", { name: "全局搜索" }).fill("保存视图");
  await expect(page.getByRole("option", { name: /验证搜索与保存视图/u }).first()).toBeVisible();
});

test("暗黑主题可手动切换并在 reload 后持久化", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/#overview");

  const root = page.locator("html");
  await expect(root).toHaveAttribute("data-theme", "light");
  const darkToggle = page.getByRole("button", { name: "切换至暗黑模式" });
  await expect(darkToggle).toBeVisible();
  await darkToggle.click();

  await expect(root).toHaveAttribute("data-theme", "dark");
  await expect(page.getByRole("button", { name: "切换至亮色模式" })).toBeVisible();
  expect(await page.evaluate(() => window.localStorage.getItem("atm.theme"))).toBe("dark");

  await page.reload();
  await expect(root).toHaveAttribute("data-theme", "dark");
  await expect(page.getByRole("button", { name: "切换至亮色模式" })).toBeVisible();
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-theme-dark.png"),
    fullPage: true,
  });
});

test("系统通知可在全部、仅严重和不通知三档间持久化切换", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/#settings");

  const all = page.getByRole("radio", { name: /全部通知/u });
  const critical = page.getByRole("radio", { name: /仅严重事件/u });
  const off = page.getByRole("radio", { name: /不通知/u });
  await expect(all).toHaveAttribute("aria-checked", "true");
  await expect(all).toHaveAttribute("tabindex", "0");
  await all.focus();
  await page.keyboard.press("ArrowRight");
  await expect(critical).toBeFocused();
  await expect(critical).toHaveAttribute("aria-checked", "true");
  await expect(all).toHaveAttribute("aria-checked", "false");
  await expect(off).toHaveAttribute("aria-checked", "false");
  await page.keyboard.press("End");
  await expect(off).toBeFocused();
  await page.keyboard.press("Home");
  await expect(all).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(critical).toBeFocused();
  await expect(page.getByRole("radio", { checked: true })).toHaveCount(1);

  // 「Claude 自动开工」面板也有一个「保存设置」（派单可用时才出现），这里点的是维护区的那个。
  await page.locator(".atm-settings-maintenance").getByRole("button", { name: "保存设置" }).click();
  await expect(page.getByText("设置已保存", { exact: true })).toBeVisible();
  await page.reload();
  await expect(critical).toHaveAttribute("aria-checked", "true");
  await expect(page.getByRole("radio", { checked: true })).toHaveCount(1);
  await page.screenshot({
    path: resolve("output", "playwright", "e2e-notification-policy-dark.png"),
    fullPage: true,
  });
});

test("新品牌、抽屉空间层与 reduced motion 降级可用", async ({ page }) => {
  await page.goto("/#project:E2E");
  const logo = page.locator(".atm-brand img");
  await expect(logo).toBeVisible();
  expect(await logo.getAttribute("src")).toContain("logo");

  await page
    .getByRole("button", { name: /验证键盘与焦点/u })
    .first()
    .click();
  await expect(page.locator(".atm-drawer-backdrop")).toBeVisible();
  await expect(page.getByRole("dialog", { name: "任务详情" })).toBeVisible();
  await page.keyboard.press("Escape");

  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.keyboard.press("Control+n");
  const dialog = page.getByRole("dialog", { name: "新建任务" });
  await expect(dialog).toBeVisible();
  expect(await dialog.evaluate((element) => getComputedStyle(element).transform)).toBe("none");
  expect(await dialog.evaluate((element) => getComputedStyle(element).transitionProperty)).toBe(
    "opacity",
  );
  await page.keyboard.press("Escape");
});

// 3.0 是单库，没有数据投影（00 §6）：2.0 的投影健康面板、「立即重试」与 registry 触发器用例随之退役。
// 这里守的是它确实不在了：总览卡片、项目诊断、设置页都不再出现投影状态，诊断区也不因缺投影自动展开。
test("单库没有数据投影：总览、项目诊断和设置都不再显示投影状态", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/#overview");
  const overviewProject = page.locator(".atm-overview-project").filter({ hasText: "E2E 验收项目" });
  await expect(overviewProject).toBeVisible();
  await expect(page.locator(".atm-projection-summary")).toHaveCount(0);
  await expect(page.getByText(/数据投影/u)).toHaveCount(0);

  await page.locator(".atm-sidebar").getByRole("button", { name: "E2E 验收项目" }).click();
  const diagnostics = page.getByRole("region", { name: "项目诊断" });
  await expect(diagnostics).toBeVisible();
  await expect(diagnostics).not.toHaveAttribute("data-attention", "true");
  await expect(diagnostics.getByRole("button", { name: "展开项目诊断" })).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await expect(diagnostics.getByText("任务对账与工程统计")).toBeVisible();
  await expect(page.getByRole("region", { name: "数据投影" })).toHaveCount(0);

  await page.locator(".atm-sidebar").getByRole("button", { name: "设置" }).click();
  await expect(page.getByRole("region", { name: "全局投影状态" })).toHaveCount(0);
  await expect(page.getByText(/数据投影|投影状态/u)).toHaveCount(0);
});

test("总览「等你处理」首屏读取失败后点重试会真的重新读取", async ({ page }) => {
  let failing = true;
  let requests = 0;
  await page.route(/\/api\/v1\/projects\/E2E\/ui\/work-items\?(?=.*closed=0)/u, async (route) => {
    requests += 1;
    if (!failing) return route.continue();
    return route.fulfill({
      status: 503,
      contentType: "application/json",
      body: JSON.stringify({
        error: { code: "E2E_INJECTED", message: "注入的读取故障", retryable: true },
      }),
    });
  });
  await page.goto("/#overview");
  const panel = page.locator("section").filter({
    has: page.getByRole("heading", { name: "等你处理", exact: true }),
  });
  await expect(panel.getByRole("alert")).toContainText("部分任务读取失败");
  await expect(page.locator(".atm-page-head p")).toHaveText(
    "等你处理的事没能全部读出来，可在下方重试。",
  );
  await expect(panel).not.toContainText("没有等你处理的事");

  failing = false;
  const before = requests;
  await panel.getByRole("button", { name: "重试" }).click();
  await expect.poll(() => requests, { timeout: 5_000 }).toBeGreaterThan(before);
  await expect(panel.getByRole("alert")).toHaveCount(0);
  await expect(page.locator(".atm-page-head p")).not.toContainText("没能全部读出来");
});

/** 在页面里记录用户看得见的那一层：标题、骨架数、进度条位置。后台准备中的那一页不算。 */
async function recordVisibleTimeline(page: Page): Promise<void> {
  await page.evaluate(() => {
    const w = window as unknown as { __switchTimeline: Array<Record<string, unknown>> };
    w.__switchTimeline = [];
    const started = performance.now();
    const visible = (element: Element) => !element.closest(".atm-route-pending");
    const all = (selector: string) => [...document.querySelectorAll(selector)].filter(visible);
    const sample = () => {
      const strip = all(".atm-content .atm-progress-strip")[0];
      const entry = {
        t: Math.round(performance.now() - started),
        h1: all(".atm-content h1")[0]?.textContent ?? "",
        skeletons: all(".atm-content .atm-skeleton").length,
        stripTop: strip ? Math.round(strip.getBoundingClientRect().top) : null,
        emptyInProgress: all(".atm-content").some((e) =>
          (e.textContent ?? "").includes("没有进行中任务"),
        ),
      };
      const last = w.__switchTimeline.at(-1);
      if (!last || JSON.stringify({ ...last, t: 0 }) !== JSON.stringify({ ...entry, t: 0 }))
        w.__switchTimeline.push(entry);
    };
    new MutationObserver(sample).observe(document.body, {
      subtree: true,
      childList: true,
      characterData: true,
      attributes: true,
    });
    sample();
  });
}

async function ensureSwitchTargetProject(): Promise<void> {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  const projects = (await (await api.get(`${apiUrl}/projects`)).json()) as Array<{
    code: string;
  }>;
  if (!projects.some((project) => project.code === "E2ESW")) {
    const created = await api.post(`${apiUrl}/projects`, {
      data: { name: "E2E 切换目标", sourcePath: null, code: "E2ESW", description: "切换验收" },
    });
    expect(created.ok()).toBeTruthy();
  }
  await api.dispose();
}

test("侧栏切到没缓存的项目：先留着旧页，新页读完整页换上，中间不闪骨架", async ({ page }) => {
  await ensureSwitchTargetProject();
  await page.goto("/#project:E2E");
  await expect(page.locator(".atm-content h1")).toHaveText("E2E 验收项目");
  await expect(page.locator(".atm-table tbody tr").first()).toBeVisible();
  // 新项目的读取慢一点（仍在 450ms 等待上限之内），模拟真实数据量。
  await page.route(/\/api\/v1\/projects\/E2ESW\//u, async (route) => {
    await new Promise((done) => setTimeout(done, 250));
    await route.continue();
  });
  await recordVisibleTimeline(page);
  await page
    .locator(".atm-sidebar")
    .getByRole("button", { name: "E2E 切换目标", exact: true })
    .click();
  await expect(page.locator(".atm-content h1").first()).toHaveText("E2E 切换目标");
  await expect(page.getByTestId("route-pending")).toHaveCount(0);
  // 是首屏读齐换上的，不是等满时限。
  await expect(page.locator(".atm-route-layer")).toHaveAttribute("data-swap", "ready");
  const timeline = (await page.evaluate(
    () => (window as unknown as { __switchTimeline: unknown[] }).__switchTimeline,
  )) as Array<{ h1: string; skeletons: number; emptyInProgress: boolean }>;
  // 看得见的只有两种画面：旧项目，然后是读完的新项目。
  expect(timeline.filter((entry) => entry.skeletons > 0)).toEqual([]);
  expect([...new Set(timeline.map((entry) => entry.h1))]).toEqual(["E2E 验收项目", "E2E 切换目标"]);
});

test("新项目读得慢时先换上加载态：进度条占着位置不跳，卡片不先说「没有进行中任务」", async ({
  page,
}) => {
  await ensureSwitchTargetProject();
  await page.goto("/#project:E2E");
  await expect(page.locator(".atm-table tbody tr").first()).toBeVisible();
  let release: () => void = () => {};
  const held = new Promise<void>((done) => (release = done));
  await page.route(/\/api\/v1\/projects\/E2ESW\//u, async (route) => {
    await held;
    await route.continue();
  });
  await recordVisibleTimeline(page);
  await page
    .locator(".atm-sidebar")
    .getByRole("button", { name: "E2E 切换目标", exact: true })
    .click();
  // 超过等待上限，新页带着加载态换上来。
  await expect(page.locator(".atm-content h1").first()).toHaveText("E2E 切换目标");
  await expect(page.locator(".atm-progress-strip[aria-busy='true']")).toBeVisible();
  release();
  await expect(page.locator(".atm-progress-strip[aria-busy='true']")).toHaveCount(0);
  await expect(page.locator(".atm-content")).toContainText("没有进行中任务");
  const timeline = (await page.evaluate(
    () => (window as unknown as { __switchTimeline: unknown[] }).__switchTimeline,
  )) as Array<{ h1: string; skeletons: number; stripTop: number | null; emptyInProgress: boolean }>;
  const target = timeline.filter((entry) => entry.h1 === "E2E 切换目标");
  // 进度条从新页第一帧就在，位置到读完都没变。
  expect(new Set(target.map((entry) => entry.stripTop)).size).toBe(1);
  expect(target[0]!.stripTop).not.toBeNull();
  // 「没有进行中任务」只在骨架消失之后出现。
  const firstEmpty = target.findIndex((entry) => entry.emptyInProgress);
  expect(firstEmpty).toBeGreaterThan(0);
  expect(target.slice(firstEmpty).every((entry) => entry.skeletons === 0)).toBe(true);
});

for (const { tab, endpoint } of [
  { tab: "记录", endpoint: /\/api\/v1\/projects\/E2ESW\/records/u },
  { tab: "时间线", endpoint: /\/api\/v1\/projects\/E2ESW\/events/u },
]) {
  test(`停在「${tab}」视图切项目：只有这个视图的数据慢，也等它读完再换上`, async ({ page }) => {
    await ensureSwitchTargetProject();
    await page.goto("/#project:E2E");
    await expect(page.locator(".atm-table tbody tr").first()).toBeVisible();
    await page.getByRole("tab", { name: tab }).click();
    await expect(page.getByRole("tab", { name: tab })).toHaveAttribute("aria-selected", "true");
    await page.waitForTimeout(600);
    await page.route(endpoint, async (route) => {
      await new Promise((done) => setTimeout(done, 300));
      await route.continue();
    });
    await recordVisibleTimeline(page);
    await page
      .locator(".atm-sidebar")
      .getByRole("button", { name: "E2E 切换目标", exact: true })
      .click();
    await expect(page.locator(".atm-content h1").first()).toHaveText("E2E 切换目标");
    await expect(page.getByTestId("route-pending")).toHaveCount(0);
    await expect(page.locator(".atm-route-layer")).toHaveAttribute("data-swap", "ready");
    // 视图标签跟着带过去了。
    await expect(page.getByRole("tab", { name: tab })).toHaveAttribute("aria-selected", "true");
    const timeline = (await page.evaluate(
      () => (window as unknown as { __switchTimeline: unknown[] }).__switchTimeline,
    )) as Array<{ h1: string; skeletons: number }>;
    expect(timeline.filter((entry) => entry.skeletons > 0)).toEqual([]);
  });
}

for (const from of ["project:E2E", "overview"]) {
  test(`切项目的等待窗口里按 Ctrl+N（从 ${from}）：弹窗开在目标项目上，不随旧页消失`, async ({
    page,
  }) => {
    await ensureSwitchTargetProject();
    await page.goto(`/#${from}`);
    await expect(page.locator(".atm-sidebar")).toBeVisible();
    await page.waitForTimeout(600);
    let release: () => void = () => {};
    const held = new Promise<void>((done) => (release = done));
    await page.route(/\/api\/v1\/projects\/E2ESW\//u, async (route) => {
      await held;
      await route.continue();
    });
    await page
      .locator(".atm-sidebar")
      .getByRole("button", { name: "E2E 切换目标", exact: true })
      .click();
    await page.keyboard.press("Control+N");
    const dialog = page.getByRole("dialog", { name: "新建任务" });
    await expect(dialog).toBeVisible();
    // 命令一到，目标页立刻换上来：弹窗属于它，不属于旧页。
    await expect(page.locator(".atm-content h1").first()).toHaveText("E2E 切换目标");
    await expect(page.getByTestId("route-pending")).toHaveCount(0);
    release();
    await page.waitForTimeout(700);
    await expect(dialog).toBeVisible();
    await dialog.getByRole("button", { name: "关闭" }).click();
    await expect(dialog).toHaveCount(0);
  });
}

test("切项目的等待窗口里又点回原项目：留在原页，不残留后台层，之后也不会被超时切走", async ({
  page,
}) => {
  await ensureSwitchTargetProject();
  await page.goto("/#project:E2E");
  await expect(page.locator(".atm-table tbody tr").first()).toBeVisible();
  await page.route(/\/api\/v1\/projects\/E2ESW\//u, () => new Promise<void>(() => {}));
  const sidebar = page.locator(".atm-sidebar");
  await recordVisibleTimeline(page);
  await sidebar.getByRole("button", { name: "E2E 切换目标", exact: true }).click();
  await expect(page.getByTestId("route-pending")).toHaveCount(1);
  await sidebar.getByRole("button", { name: "E2E 验收项目", exact: true }).click();
  await expect(page.getByTestId("route-pending")).toHaveCount(0);
  await page.waitForTimeout(700);
  await expect(page.locator(".atm-content h1").first()).toHaveText("E2E 验收项目");
  await expect(page.locator(".atm-table tbody tr").first()).toBeVisible();
  // 作废的那次等待不能在超时后把页面切过去，哪怕只闪一下。
  const timeline = (await page.evaluate(
    () => (window as unknown as { __switchTimeline: unknown[] }).__switchTimeline,
  )) as Array<{ h1: string }>;
  expect([...new Set(timeline.map((entry) => entry.h1))]).toEqual(["E2E 验收项目"]);
});

for (const { tab, button, dialogName } of [
  { tab: "列表", button: "新建任务", dialogName: "新建任务" },
  { tab: "记录", button: "新建记录", dialogName: "新建项目记录" },
]) {
  test(`切项目的等待窗口里旧页只是预览：点它页头的「${button}」不会开出随后消失的弹窗`, async ({
    page,
  }) => {
    await ensureSwitchTargetProject();
    await page.goto("/#project:E2E");
    await expect(page.locator(".atm-table tbody tr").first()).toBeVisible();
    await page.getByRole("tab", { name: tab }).click();
    const oldButton = page.locator(".atm-page-head").getByRole("button", { name: button });
    await expect(oldButton).toBeEnabled();
    const box = (await oldButton.boundingBox())!;
    let release: () => void = () => {};
    const held = new Promise<void>((done) => (release = done));
    await page.route(/\/api\/v1\/projects\/E2ESW\//u, async (route) => {
      await held;
      await route.continue();
    });
    await page
      .locator(".atm-sidebar")
      .getByRole("button", { name: "E2E 切换目标", exact: true })
      .click();
    await expect(page.getByTestId("route-pending")).toHaveCount(1);
    await expect(page.locator(".atm-route-layer[data-leaving='true']")).toHaveAttribute(
      "inert",
      "",
    );
    // 用坐标点，模拟用户照着还看得见的旧按钮点下去。
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await page.waitForTimeout(100);
    // 当场数一次，不用会自动重试的 toHaveCount(0)：旧页的弹窗会在超时换页时自己消失，
    // 重试着等就等到了——那正是要抓的问题。
    expect(await page.getByRole("dialog").count()).toBe(0);
    // 同一时刻确认还在等待窗口里，否则这次点击测的不是「预览中的旧页」。
    expect(await page.getByTestId("route-pending").count()).toBe(1);
    await expect(page.locator(".atm-content h1").first()).toHaveText("E2E 切换目标");
    release();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    // 换上来的新页，自己的按钮照常能用。
    await page.locator(".atm-page-head").getByRole("button", { name: button }).click();
    const dialog = page.getByRole("dialog", { name: dialogName });
    await expect(dialog).toBeVisible();
    await expect(page.locator(".atm-content h1").first()).toHaveText("E2E 切换目标");
    await dialog.getByRole("button", { name: "关闭" }).click();
  });
}

type ColdEntry = {
  t: number;
  h1: string;
  head: string;
  skeletons: number;
  empty: string;
  text: string;
  swap: string;
};

/**
 * 冷启动（F5）时从第一帧开始记录看得见的那一层。和 recordVisibleTimeline 一样不算后台层，
 * 但要在页面脚本跑之前挂上，所以走 addInitScript。
 */
async function recordColdTimeline(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const w = window as unknown as { __coldTimeline: Array<Record<string, unknown>> };
    w.__coldTimeline = [];
    const started = performance.now();
    const start = () => {
      const visible = (element: Element) => !element.closest(".atm-route-pending");
      const all = (selector: string) => [...document.querySelectorAll(selector)].filter(visible);
      const sample = () => {
        const content = all(".atm-content .atm-route-layer");
        const entry = {
          h1: all(".atm-content h1")[0]?.textContent ?? "",
          head: all(".atm-content .atm-page-head p")[0]?.textContent ?? "",
          skeletons: all(".atm-content .atm-skeleton").length,
          empty: all(".atm-content .atm-empty")
            .map((element) => element.textContent ?? "")
            .join("/"),
          text: content.map((element) => element.textContent ?? "").join(""),
          swap: content.map((element) => (element as HTMLElement).dataset.swap ?? "").join(","),
        };
        const last = w.__coldTimeline.at(-1);
        if (!last || JSON.stringify({ ...last, t: 0 }) !== JSON.stringify({ ...entry, t: 0 }))
          w.__coldTimeline.push({ t: Math.round(performance.now() - started), ...entry });
      };
      new MutationObserver(sample).observe(document.body, {
        subtree: true,
        childList: true,
        characterData: true,
        attributes: true,
      });
      sample();
    };
    if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
    else start();
  });
}

async function coldTimeline(page: Page): Promise<ColdEntry[]> {
  return (await page.evaluate(
    () => (window as unknown as { __coldTimeline: unknown[] }).__coldTimeline,
  )) as ColdEntry[];
}

/** 项目列表和各项目的任务都晚一点回来：冷启动时它们回来的先后决定了会不会闪。 */
async function slowColdReads(page: Page): Promise<void> {
  await page.route(/\/api\/v1\/projects(\?.*)?$/u, async (route) => {
    await new Promise((done) => setTimeout(done, 200));
    await route.continue();
  });
  // 各项目错开回来：E2E 先到、其余晚到，「先出一个项目的几行」这种中间态才看得见。
  await page.route(/\/api\/v1\/projects\/[^/]+\/(ui\/work-items|agents)/u, async (route) => {
    const first = route.request().url().includes("/projects/E2E/");
    await new Promise((done) => setTimeout(done, first ? 80 : 260));
    await route.continue();
  });
}

test("冷启动直接打开项目页：先占位，读齐首屏再一次换上，不报找不到也不先说「没有」", async ({
  page,
}) => {
  await slowColdReads(page);
  await recordColdTimeline(page);
  await page.goto("/#project:E2E");
  await expect(page.locator(".atm-content h1")).toHaveText("E2E 验收项目");
  await expect(page.locator(".atm-table tbody tr").first()).toBeVisible();
  await expect(page.getByTestId("route-pending")).toHaveCount(0);
  // 项目列表回来后项目页在后台读齐首屏才换上，不是等满时限。
  await expect(page.locator(".atm-route-layer")).toHaveAttribute("data-swap", "ready");
  const timeline = await coldTimeline(page);
  expect(timeline.some((entry) => entry.text.includes("找不到这个项目"))).toBe(false);
  // 看得见的只有两种画面：占位骨架，然后是读完的项目页。
  const project = timeline.filter((entry) => entry.h1 === "E2E 验收项目");
  expect(project.length).toBeGreaterThan(0);
  // 换上来就是读完的样子：没有骨架，空态（这个项目确实没有进行中任务）从第一帧起就不再变。
  expect(project.filter((entry) => entry.skeletons > 0)).toEqual([]);
  expect(new Set(project.map((entry) => entry.empty)).size).toBe(1);
  expect([...new Set(timeline.map((entry) => entry.h1))]).toEqual(["", "E2E 验收项目"]);
});

// heads：页头文案一共出现几种。总览的结论要等数据读完才写得出，占位一句、结论一句；其余页面始终一句。
for (const { route, empty, done, heads } of [
  { route: "my", empty: "没有活动任务", done: "活动任务", heads: 1 },
  { route: "blockers", empty: "没有阻塞或等待", done: "阻塞与等待", heads: 1 },
  { route: "shelf", empty: "没有搁置的任务", done: "搁置", heads: 1 },
  { route: "agents", empty: "没有 Agent 会话", done: "Agent", heads: 1 },
  { route: "overview", empty: "没有等你处理的事", done: "总览", heads: 2 },
]) {
  test(`冷启动打开「${done}」：骨架之后一次换上结果，不先判成「没有」、不出半张表`, async ({
    page,
  }) => {
    await slowColdReads(page);
    await recordColdTimeline(page);
    await page.goto(`/#${route}`);
    await expect(page.locator(".atm-content h1")).toHaveText(done);
    await expect(page.locator(".atm-content .atm-skeleton")).toHaveCount(0);
    await page.waitForTimeout(300);
    const timeline = await coldTimeline(page);
    const lastSkeleton = timeline.findLastIndex((entry) => entry.skeletons > 0);
    expect(lastSkeleton).toBeGreaterThanOrEqual(0);
    // 骨架出现过就只消失一次：之后不再回到骨架，之前也没有先画过结果。
    const beforeResult = timeline.slice(0, lastSkeleton + 1);
    expect(beforeResult.filter((entry) => entry.empty.includes(empty))).toEqual([]);
    expect(beforeResult.filter((entry) => entry.text.includes("已找到"))).toEqual([]);
    // 读的过程中从不出现「正在加载后续」「正在汇总」这类中间结论；页头只换一次。
    expect(timeline.filter((entry) => /正在加载后续|正在汇总/u.test(entry.text))).toEqual([]);
    expect(new Set(timeline.map((entry) => entry.head).filter(Boolean)).size).toBe(heads);
  });
}

for (const { route, done } of [
  { route: "my", done: "活动任务" },
  { route: "blockers", done: "阻塞与等待" },
]) {
  test(`「${done}」里一个项目读失败后点重试：其他项目已显示的内容留着，不退回整页骨架`, async ({
    page,
  }) => {
    await ensureSwitchTargetProject();
    let mode: "fail" | "hold" | "pass" = "fail";
    let release: () => void = () => {};
    const held = new Promise<void>((done) => (release = done));
    await page.route(/\/api\/v1\/projects\/E2ESW\/ui\/work-items/u, async (request) => {
      if (mode === "pass") return request.continue();
      if (mode === "hold") {
        await held;
        return request.continue();
      }
      return request.fulfill({
        status: 503,
        contentType: "application/json",
        body: JSON.stringify({
          error: { code: "E2E_INJECTED", message: "注入的读取故障", retryable: true },
        }),
      });
    });
    await page.goto(`/#${route}`);
    await expect(page.locator(".atm-content h1")).toHaveText(done);
    const alert = page.locator(".atm-content").getByRole("alert");
    await expect(alert).toContainText("部分任务读取失败");
    const panels = page.locator(".atm-content .atm-panel");
    const before = await panels.count();
    expect(before).toBeGreaterThan(0);
    mode = "hold";
    await alert.getByRole("button", { name: "重试" }).click();
    await page.waitForTimeout(200);
    // 当场数一次：重读的那个项目还挂着，其他项目的内容不能被整页骨架盖掉。
    expect(await page.locator(".atm-content .atm-skeleton").count()).toBe(0);
    expect(await panels.count()).toBe(before);
    mode = "pass";
    release();
    await expect(alert).toHaveCount(0);
    await expect(page.locator(".atm-content .atm-skeleton")).toHaveCount(0);
  });
}

for (const { route, done } of [
  { route: "project:E2E", done: "E2E 验收项目" },
  { route: "my", done: "活动任务" },
  { route: "blockers", done: "阻塞与等待" },
  { route: "agents", done: "Agent" },
]) {
  test(`冷启动时项目列表读失败（#${route}）：报读取失败并可重试，不说「没有」也不说找不到`, async ({
    page,
  }) => {
    let failing = true;
    await page.route(/\/api\/v1\/projects(\?.*)?$/u, async (request) => {
      if (!failing || request.request().method() !== "GET") return request.continue();
      return request.fulfill({
        status: 503,
        contentType: "application/json",
        body: JSON.stringify({
          error: { code: "E2E_INJECTED", message: "注入的项目列表故障", retryable: true },
        }),
      });
    });
    await page.goto(`/#${route}`);
    const alert = page.locator(".atm-content").getByRole("alert");
    await expect(alert).toContainText("项目列表没能读出来", { timeout: 8_000 });
    const content = page.locator(".atm-content");
    for (const conclusion of [
      "找不到这个项目",
      "没有活动任务",
      "没有阻塞或等待",
      "没有 Agent 会话",
      "共 0 项",
    ])
      await expect(content).not.toContainText(conclusion);
    failing = false;
    await alert.getByRole("button", { name: "重试" }).click();
    await expect(page.locator(".atm-content h1").first()).toHaveText(done);
    await expect(content.getByRole("alert")).toHaveCount(0);
    await expect(page.locator(".atm-content .atm-skeleton")).toHaveCount(0);
  });
}

test("总览首屏有一块迟迟不回来时，等满上限先换上已就绪的部分", async ({ page }) => {
  await page.route(/\/api\/v1\/trash\/projects/u, async () => {
    // 一直不回：client 没有请求超时，首屏不能跟着一直是骨架。
    await new Promise(() => {});
  });
  await page.goto("/#overview");
  await expect(page.locator(".atm-stat-band")).toBeVisible({ timeout: 4_000 });
  await expect(page.getByRole("heading", { name: "项目状态", exact: true })).toBeVisible();
});

for (const { route, done, status, conclusion } of [
  { route: "my", done: "活动任务", status: "IN_PROGRESS", conclusion: "没有活动任务" },
  { route: "blockers", done: "阻塞与等待", status: "WAITING_USER", conclusion: "没有阻塞或等待" },
]) {
  test(`「${done}」首屏等满上限时还有项目没读完：不说「${conclusion}」，读完后补上`, async ({
    page,
  }) => {
    await ensureSwitchTargetProject();
    // 其他项目读到的一律改成 READY（过滤后为空，不受前面用例留下的任务影响）；
    // E2ESW 晚 3 秒回来，带一条匹配的任务。
    await page.route(/\/api\/v1\/projects\/[^/]+\/ui\/work-items/u, async (request) => {
      const response = await request.fetch();
      const body = (await response.json()) as { items: Array<Record<string, unknown>> };
      if (!request.request().url().includes("/projects/E2ESW/"))
        return request.fulfill({
          response,
          json: { ...body, items: body.items.map((item) => ({ ...item, status: "READY" })) },
        });
      await new Promise((done) => setTimeout(done, 3_000));
      await request.fulfill({
        response,
        json: {
          ...body,
          items: [
            ...body.items,
            {
              id: "e2e-slow-task",
              key: "E2ESW-T-9999",
              title: "慢项目里的任务",
              status,
              priority: "NORMAL",
              version: 1,
            },
          ],
        },
      });
    });
    await page.goto(`/#${route}`);
    await expect(page.locator(".atm-content h1")).toHaveText(done);
    // 等满首屏上限（1.5s）后先换上已读到的部分。
    const empty = page.locator(".atm-content .atm-empty strong");
    await expect(empty).toHaveText("还有项目没读完", { timeout: 2_500 });
    expect(await page.locator(".atm-content").getByText(conclusion, { exact: true }).count()).toBe(
      0,
    );
    await expect(page.getByText("E2ESW-T-9999")).toBeVisible({ timeout: 5_000 });
    await expect(empty).toHaveCount(0);
  });
}

test("Agent 首屏等满上限时还有项目没读完：已读到的卡片先出来，并说明还在读", async ({ page }) => {
  await ensureSwitchTargetProject();
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  // Agent 专用的路由（begin、建任务、改任务、进度、end）走真实的 Agent HTTP（daemon.json）。
  const agent = await agentContext();
  const agentId = `e2e-partial-${Date.now().toString(36)}`;
  const begun = await agent.post(`${agentApi()}/sessions`, {
    data: {
      cwd: process.cwd(),
      projectCode: "E2E",
      mode: "project",
      agentId,
      displayName: "E2E 局部读取 Agent",
      clientKind: "playwright",
      role: "PRIMARY",
      resume: false,
      allowProjectCreate: false,
    },
  });
  expect(begun.ok()).toBeTruthy();
  const session = String((await begun.json()).session);
  try {
    let release: () => void = () => {};
    const held = new Promise<void>((done) => (release = done));
    await page.route(/\/api\/v1\/projects\/E2ESW\/agents/u, async (request) => {
      await held;
      await request.continue();
    });
    await page.goto("/#agents");
    const card = page.locator(`[data-agent-id="${agentId}"]`);
    await expect(card).toBeVisible({ timeout: 2_500 });
    // 缺席的项目要说出来「还在读」，不能看起来像已经完整了。
    const status = page.locator(".atm-content .atm-cursor-load-status");
    await expect(status).toContainText("正在加载后续");
    release();
    await expect(status).toHaveCount(0);
    await expect(card).toBeVisible();
  } finally {
    await agent.post(`${agentApi()}/sessions/${session}/close`, {
      data: {
        project: "E2E",
        opId: `e2e-close-${crypto.randomUUID()}`,
        outcome: "completed",
        summary: "Agent 局部读取 E2E 清理",
        next: [],
        releaseClaims: true,
      },
    });
    await api.dispose();
  }
});

/** 注入一次 503：只影响给定的 GET 请求，其他照常。 */
function failWith(message: string) {
  return {
    status: 503,
    contentType: "application/json",
    body: JSON.stringify({ error: { code: "E2E_INJECTED", message, retryable: true } }),
  };
}

test("总览的临时任务读失败：报失败并可重试，不说「没有待处理临时任务」", async ({ page }) => {
  let failing = true;
  await page.route(/\/api\/v1\/quick-tasks(\?.*)?$/u, async (request) => {
    if (!failing || request.request().method() !== "GET") return request.continue();
    return request.fulfill(failWith("注入的临时任务故障"));
  });
  await page.goto("/#overview");
  const panel = page.locator("section").filter({
    has: page.getByRole("heading", { name: "临时任务", exact: true }),
  });
  await expect(panel.getByRole("alert")).toContainText("临时任务没能读出来", { timeout: 8_000 });
  await expect(panel).not.toContainText("没有待处理临时任务");
  failing = false;
  await panel.getByRole("alert").getByRole("button", { name: "重试" }).click();
  await expect(panel.getByRole("alert")).toHaveCount(0);
  await expect(panel.locator(".atm-skeleton")).toHaveCount(0);
});

test("项目页任务第一页只有 READY、下一页读失败：摘要不说「没有进行中任务」，续读后恢复", async ({
  page,
}) => {
  let failing = true;
  await page.route(/\/api\/v1\/projects\/E2E\/ui\/work-items\?(?=.*closed=0)/u, async (request) => {
    const url = request.request().url();
    if (url.includes("cursor=e2e-next")) {
      if (failing) return request.fulfill(failWith("注入的分页故障"));
      return request.fulfill({ json: { items: [], hasMore: false } });
    }
    const response = await request.fetch();
    const body = (await response.json()) as { items: Array<Record<string, unknown>> };
    // 第一页只放 READY，并声明还有下一页：「进行中」「阻塞」要等下一页才能下结论。
    return request.fulfill({
      response,
      json: {
        items: body.items.map((item) => ({ ...item, status: "READY" })),
        hasMore: true,
        nextCursor: "e2e-next",
      },
    });
  });
  await page.goto("/#project:E2E");
  const content = page.locator(".atm-content");
  await expect(content.getByRole("alert").first()).toContainText("后续分页加载失败", {
    timeout: 8_000,
  });
  const empties = content.locator(".atm-empty strong");
  await expect(empties.filter({ hasText: "结果还不完整" }).first()).toBeVisible();
  for (const conclusion of ["没有进行中任务", "没有阻塞"])
    expect(await empties.filter({ hasText: new RegExp(`^${conclusion}$`, "u") }).count()).toBe(0);
  await expect(content).toContainText("已读到的部分里没有进行中任务");

  failing = false;
  await content.getByRole("alert").first().getByRole("button", { name: "重试" }).click();
  await expect(content.getByRole("alert")).toHaveCount(0);
  // 读完了，确实没有进行中任务，才下结论。
  await expect(empties.filter({ hasText: /^没有进行中任务$/u })).toHaveCount(1);
  await expect(content).not.toContainText("结果还不完整");
});

test("项目页各分区读失败：说读取失败，不拿「尚未设置」「尚无」「没有项目事件」顶替", async ({
  page,
}) => {
  let failing = true;
  await page.route(
    /\/api\/v1\/projects\/E2E\/(brief|agents|project-updates|events)(\?.*)?$/u,
    async (request) => {
      if (!failing || request.request().method() !== "GET") return request.continue();
      return request.fulfill(failWith("注入的分区故障"));
    },
  );
  await page.goto("/#project:E2E");
  const content = page.locator(".atm-content");
  await expect(content.getByText("Agent 会话没能读出来", { exact: false })).toBeVisible({
    timeout: 8_000,
  });
  await expect(content.getByText("项目更新没能读出来", { exact: false })).toBeVisible();
  await expect(content.locator(".atm-metric").first()).toContainText("读取失败");
  for (const conclusion of ["尚无在线 Agent 会话", "尚未发布项目更新"])
    await expect(content).not.toContainText(conclusion);
  await expect(content.locator(".atm-metric").first()).not.toContainText("尚未设置");

  await page.getByRole("tab", { name: "时间线" }).click();
  const alert = content.getByRole("alert").filter({ hasText: "项目时间线没能读出来" });
  await expect(alert).toBeVisible();
  await expect(content).not.toContainText("没有项目事件");
  failing = false;
  await alert.getByRole("button", { name: "重试" }).click();
  await expect(alert).toHaveCount(0);
  await expect(content.locator(".atm-timeline")).toBeVisible();
  await page.getByRole("tab", { name: "列表" }).click();
});

test("已结束任务读失败时筛「已完成」：不说「没有匹配任务」，重试后恢复", async ({ page }) => {
  let failing = true;
  await page.route(/\/api\/v1\/projects\/E2E\/ui\/work-items\/closed/u, async (request) => {
    if (!failing) return request.continue();
    return request.fulfill(failWith("注入的已结束任务故障"));
  });
  await page.goto("/#project:E2E");
  await expect(page.locator(".atm-table tbody tr").first()).toBeVisible();
  const statusFilter = page.getByRole("combobox", { name: "状态筛选" });
  await statusFilter.click();
  await page.getByRole("option", { name: "已完成" }).click();
  await expect(statusFilter).toContainText("已完成");
  const content = page.locator(".atm-content");
  const empties = content.locator(".atm-empty strong");
  await expect(empties.filter({ hasText: "结果还不完整" }).first()).toBeVisible({
    timeout: 8_000,
  });
  expect(await empties.filter({ hasText: /^没有匹配任务$/u }).count()).toBe(0);
  failing = false;
  // 已结束任务那一路自己的重试入口。
  await content.getByRole("button", { name: "重试" }).last().click();
  await expect(empties.filter({ hasText: "结果还不完整" })).toHaveCount(0);
  await statusFilter.click();
  await page.getByRole("option", { name: "全部状态" }).click();
});

test("设置读失败：不把默认值当成当前配置显示，也不能保存；重试后恢复", async ({ page }) => {
  let failing = true;
  await page.route(/\/api\/v1\/settings(\?.*)?$/u, async (request) => {
    if (!failing || request.request().method() !== "GET") return request.continue();
    return request.fulfill(failWith("注入的设置故障"));
  });
  await page.goto("/#settings");
  const maintenance = page.locator(".atm-settings-maintenance");
  const alert = maintenance.getByRole("alert").filter({ hasText: "备份与通知设置没能读出来" });
  await expect(alert).toBeVisible({ timeout: 8_000 });
  await expect(maintenance.getByText("每日首次空闲时自动备份活动项目")).toHaveCount(0);
  await expect(maintenance.getByRole("button", { name: "保存设置" })).toBeDisabled();
  failing = false;
  await alert.getByRole("button", { name: "重试" }).click();
  await expect(maintenance.getByText("每日首次空闲时自动备份活动项目")).toBeVisible();
  await expect(maintenance.getByRole("button", { name: "保存设置" })).toBeEnabled();
});

test("垃圾箱读失败：计数写「—」并展开显示错误，不写「垃圾箱（0）」", async ({ page }) => {
  let failing = true;
  await page.route(/\/api\/v1\/trash\/projects/u, async (request) => {
    if (!failing) return request.continue();
    return request.fulfill(failWith("注入的垃圾箱故障"));
  });
  await page.goto("/#projects");
  const trash = page.getByRole("region", { name: "垃圾箱" });
  await expect(trash).toContainText("垃圾箱（—）", { timeout: 8_000 });
  await expect(trash).not.toContainText("垃圾箱（0）");
  const alert = trash.getByRole("alert").filter({ hasText: "垃圾箱没能读出来" });
  await expect(alert).toBeVisible();
  failing = false;
  await alert.getByRole("button", { name: "重试" }).click();
  await expect(alert).toHaveCount(0);
});
