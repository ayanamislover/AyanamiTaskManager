import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { agentApi, agentContext } from "./agent.js";

// 密钥库页与按项目授权（ATM-D-805、ATM-D-810）：分组、限定范围、开关都在真界面上点，Agent HTTP 那头立刻生效。
// 值是用例自己造的测试值，数据根在 output/e2e 下。
const apiUrl = "http://127.0.0.1:4394/api/v1";
const headers = { authorization: "Bearer e2e-user-token", "content-type": "application/json" };
const shots = resolve("output", "playwright", "vault-access");
const VALUE = "e2e-access-value-0123456789";
const NAMES = [
  "E2E_CLOUD_TOKEN",
  "E2E_DEPLOY_HOST_KEY",
  "E2E_MAIL_PASSWORD",
  "E2E_SSH_LONDON",
  "E2E_SSH_TOKYO",
];

async function shoot(page: Page, name: string): Promise<void> {
  for (const theme of ["light", "dark"]) {
    await page.evaluate((value) => {
      document.documentElement.dataset.theme = value;
    }, theme);
    await page.waitForTimeout(350);
    await page.screenshot({ path: resolve(shots, `${name}-${theme}.png`) });
  }
  await page.evaluate(() => {
    document.documentElement.dataset.theme = "light";
  });
}

test("分组、按项目限定范围、关掉再打开，Agent 那头立刻生效", async ({ page, request }) => {
  mkdirSync(shots, { recursive: true });
  const code = "VACC";
  const created = await request.post(`${apiUrl}/projects`, {
    headers,
    data: { name: "Vault access E2E", sourcePath: null, code, description: "vault access e2e" },
  });
  expect(created.ok(), await created.text()).toBeTruthy();
  for (const name of NAMES) {
    const made = await request.post(`${apiUrl}/vault/items`, {
      headers,
      data: { name, kind: "env", valueBase64: Buffer.from(VALUE).toString("base64url") },
    });
    expect(made.status(), await made.text()).toBe(201);
  }
  const agent = await agentContext();
  const use = async (name: string) =>
    (
      await agent.post(`${agentApi()}/secrets/use`, { data: { project: code, names: [name] } })
    ).status();
  const names = async () => {
    const answer = await agent.get(`${agentApi()}/secrets?project=${code}`);
    return answer.ok() ? ((await answer.json()) as { names: string[] }).names : answer.status();
  };
  expect(await names()).toBe(403);

  // 侧栏：工作区 → 知识库下面。
  await page.goto("/#knowledge");
  const nav = page.getByRole("navigation", { name: "工作区" }).getByRole("button");
  await expect(nav.nth(0)).toHaveText("知识库");
  await expect(nav.nth(1)).toHaveText("密钥库");
  await nav.nth(1).click();
  await expect(page.getByRole("heading", { level: 1, name: "密钥库" })).toBeVisible();

  // 在界面上新建一个多行的，放进新分组；换行保得住。
  await page.getByRole("button", { name: "新建密钥" }).click();
  const editor = page.getByRole("dialog", { name: "新建密钥" });
  await expect(editor.getByRole("button", { name: "保存" })).toBeDisabled();
  await editor.getByLabel("名称", { exact: true }).fill("E2E_PEM");
  await editor.getByLabel("值", { exact: true }).fill("-----BEGIN\nline-2\n");
  await editor.getByRole("combobox", { name: "分组" }).click();
  await page.getByRole("option", { name: "新分组…" }).click();
  await editor.getByLabel("分组名称").fill("服务器");
  await page.waitForTimeout(300);
  await shoot(page, "editor");
  await editor.getByRole("button", { name: "保存" }).click();
  await expect(editor).toHaveCount(0);
  const row = (name: string) => page.locator(`[data-vault-item="${name}"]`);
  await expect(row("E2E_PEM")).toContainText("服务器");
  await page.getByRole("button", { name: "显示 E2E_PEM" }).click();
  await expect(row("E2E_PEM").locator(".atm-vault-value")).toHaveText("-----BEGIN\nline-2\n", {
    useInnerText: false,
  });

  // Shift 连选两行，移到已有分组。
  await row("E2E_SSH_LONDON").getByRole("checkbox").click();
  await row("E2E_SSH_TOKYO")
    .getByRole("checkbox")
    .click({ modifiers: ["Shift"] });
  await expect(page.getByText("已选 2 项")).toBeVisible();
  await shoot(page, "selection");
  await page.getByRole("combobox", { name: "移到分组" }).click();
  await page.getByRole("option", { name: "服务器" }).click();
  const groups = page.getByRole("navigation", { name: "分组" });
  await groups.getByRole("button", { name: /^服务器/u }).click();
  await expect(page.locator("[data-vault-item]")).toHaveCount(3);

  // 改组名。
  await page.getByRole("button", { name: "重命名「服务器」" }).click();
  const prompt = page.getByRole("dialog", { name: "重命名「服务器」" });
  await expect(prompt.getByLabel("分组名称")).toHaveValue("服务器");
  await prompt.getByLabel("分组名称").fill("SSH");
  await prompt.getByRole("button", { name: "重命名" }).click();
  await expect(groups.getByRole("button", { name: /^SSH/u })).toHaveAttribute(
    "aria-current",
    "true",
  );
  await shoot(page, "group");

  // 项目页：第一次打开先选范围；整组勾上，再加一个。
  await page.getByRole("button", { name: "Vault access E2E", exact: true }).click();
  const toggle = page.getByRole("switch", { name: "允许 Vault access E2E 取用密钥" });
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await toggle.click();
  const scope = page.getByRole("dialog", { name: "Vault access E2E 能取用的密钥" });
  await expect(scope).toBeVisible();
  expect(await names()).toBe(403);
  await page.waitForTimeout(300);
  await shoot(page, "scope-all");
  await scope.getByRole("radio", { name: "仅选中的" }).click();
  await expect(scope.getByRole("button", { name: "授权", exact: true })).toBeDisabled();
  await scope.getByRole("checkbox", { name: "整组：SSH" }).click();
  await scope.getByRole("checkbox", { name: "E2E_CLOUD_TOKEN" }).click();
  await expect(scope.getByText("已选 4 项")).toBeVisible();
  await expect(scope.getByText("包括以后进组的")).toHaveCount(1);
  await shoot(page, "scope-selected");
  await scope.getByRole("button", { name: "授权", exact: true }).click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await expect(page.locator(".atm-vault-pill-scope")).toHaveText("1 组 + 1 项");
  await page.mouse.move(700, 500);
  await shoot(page, "project-on");
  const allowed = ["E2E_CLOUD_TOKEN", "E2E_PEM", "E2E_SSH_LONDON", "E2E_SSH_TOKYO"];
  expect(await names()).toEqual(allowed);
  expect(await use("E2E_SSH_TOKYO")).toBe(200);
  expect(await use("E2E_MAIL_PASSWORD")).toBe(400);

  // 关掉立即生效；再打开不用重选。
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  expect(await names()).toBe(403);
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  expect(await names()).toEqual(allowed);

  // 弹窗开着时 Agent 新存了一个：照样算进范围，保存旧的勾选不会把它挤掉（评审 r1 R1-5）。
  await page.locator(".atm-vault-pill").getByRole("button", { name: "密钥库" }).click();
  await expect(scope.getByText("已选 4 项")).toBeVisible();
  const stored = await agent.post(`${agentApi()}/secrets`, {
    data: { project: code, name: "E2E_AGENT_SAVED", value: VALUE },
  });
  expect(stored.ok(), await stored.text()).toBeTruthy();
  await scope.getByRole("checkbox", { name: "E2E_CLOUD_TOKEN" }).click();
  await scope.getByRole("button", { name: "保存" }).click();
  await expect(scope).toHaveCount(0);
  expect(await names()).toEqual(["E2E_AGENT_SAVED", "E2E_PEM", "E2E_SSH_LONDON", "E2E_SSH_TOKYO"]);

  // 之后进组的自动开放，不用再来勾；改组名、解散分组都不影响原来能用的（ATM-D-811）。
  await nav.nth(1).click();
  await row("E2E_DEPLOY_HOST_KEY").getByRole("checkbox").click();
  await page.getByRole("combobox", { name: "移到分组" }).click();
  await page.getByRole("option", { name: "SSH" }).click();
  await expect(row("E2E_DEPLOY_HOST_KEY")).toContainText("SSH");
  const joined = [
    "E2E_AGENT_SAVED",
    "E2E_DEPLOY_HOST_KEY",
    "E2E_PEM",
    "E2E_SSH_LONDON",
    "E2E_SSH_TOKYO",
  ];
  expect(await names()).toEqual(joined);
  await groups.getByRole("button", { name: /^SSH/u }).click();
  await page.getByRole("button", { name: "重命名「SSH」" }).click();
  const again = page.getByRole("dialog", { name: "重命名「SSH」" });
  await again.getByLabel("分组名称").fill("主机");
  await again.getByRole("button", { name: "重命名" }).click();
  await expect(groups.getByRole("button", { name: /^主机/u })).toHaveAttribute(
    "aria-current",
    "true",
  );
  expect(await names()).toEqual(joined);

  // 单独勾过的进了已授权的分组：改别的再保存，移出去仍能用（评审 r1 R1-1）。
  const all = (await (await request.get(`${apiUrl}/vault/items`, { headers })).json()) as Array<{
    id: string;
    name: string;
  }>;
  const saved = all.find((item) => item.name === "E2E_AGENT_SAVED")?.id;
  const moveSaved = async (group: string) => {
    const data = { itemIds: [saved], group };
    const moved = await request.put(`${apiUrl}/vault/groups`, { headers, data });
    expect(await moved.json()).toEqual({ moved: 1 });
  };
  await moveSaved("主机");
  await page.getByRole("tab", { name: "项目授权" }).click();
  const project = page.locator(`[data-vault-project="${code}"]`);
  await project.getByRole("button", { name: "1 组 + 1 项" }).click();
  await scope.getByRole("checkbox", { name: "E2E_MAIL_PASSWORD" }).click();
  await scope.getByRole("button", { name: "保存" }).click();
  await expect(scope).toHaveCount(0);
  await moveSaved("");
  expect(await names()).toEqual([...joined, "E2E_MAIL_PASSWORD"].sort());

  // 从整组里取消一个：改成单独勾着其余的。
  await project.getByRole("button", { name: "1 组 + 2 项" }).click();
  await scope.getByRole("checkbox", { name: "E2E_MAIL_PASSWORD" }).click();
  const whole = scope.getByRole("checkbox", { name: "整组：主机" });
  await expect(whole).toBeChecked();
  await scope.getByRole("checkbox", { name: "E2E_PEM" }).click();
  await expect(whole).not.toBeChecked();
  await expect(scope.getByText("包括以后进组的")).toHaveCount(0);
  await expect(scope.getByText("已选 4 项")).toBeVisible();
  await page.waitForTimeout(300);
  await shoot(page, "scope-partial");
  await scope.getByRole("button", { name: "保存" }).click();
  await expect(scope).toHaveCount(0);
  expect(await names()).toEqual(joined.filter((name) => name !== "E2E_PEM"));

  // 密钥库页里改成全部。
  await shoot(page, "access");
  await project.getByRole("button", { name: "4 项" }).click();
  await scope.getByRole("radio", { name: "全部" }).click();
  await scope.getByRole("button", { name: "保存" }).click();
  await expect(project.getByRole("button", { name: "全部" })).toBeVisible();
  expect(await use("E2E_MAIL_PASSWORD")).toBe(200);

  await agent.dispose();
  const items = (await (await request.get(`${apiUrl}/vault/items`, { headers })).json()) as Array<{
    id: string;
    name: string;
    version: number;
  }>;
  for (const { id, name, version } of items)
    if ([...NAMES, "E2E_PEM", "E2E_AGENT_SAVED"].includes(name))
      await request.delete(`${apiUrl}/vault/items/${encodeURIComponent(id)}?version=${version}`, {
        headers,
      });
});
