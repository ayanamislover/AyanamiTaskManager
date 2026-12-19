import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "@playwright/test";
import { agentApi, agentContext } from "./agent.js";

// 按项目授权 Agent 取用密钥（ATM-D-805）：界面上点「授权」「撤销」，Agent HTTP 那头立刻生效。
// 值是用例自己造的测试值，数据根在 output/e2e 下。
const apiUrl = "http://127.0.0.1:4394/api/v1";
const headers = { authorization: "Bearer e2e-user-token", "content-type": "application/json" };
const shots = resolve("output", "playwright", "vault-access");
const VALUE = "e2e-access-value-0123456789";

test("在设置里授权一次，Agent 就能取用；撤销后立刻不能", async ({ page, request }) => {
  mkdirSync(shots, { recursive: true });
  const code = "VACC";
  const created = await request.post(`${apiUrl}/projects`, {
    headers,
    data: { name: "Vault access E2E", sourcePath: null, code, description: "vault access e2e" },
  });
  expect(created.ok(), await created.text()).toBeTruthy();
  const name = `E2E_ACCESS_${Date.now()}`;
  const made = await request.post(`${apiUrl}/vault/items`, {
    headers,
    data: { name, kind: "env", valueBase64: Buffer.from(VALUE).toString("base64url") },
  });
  expect(made.status(), await made.text()).toBe(201);

  const agent = await agentContext();
  const use = () =>
    agent.post(`${agentApi()}/secrets/use`, { data: { project: code, names: [name] } });
  const refused = await use();
  expect(refused.status()).toBe(403);
  expect(await refused.text()).not.toContain(VALUE);

  await page.goto("/#settings");
  const panel = page.locator("section.atm-panel", { has: page.locator("[data-vault-access]") });
  await expect(panel.getByRole("button", { name: "授权", exact: true })).toBeDisabled();
  await panel.getByRole("combobox", { name: "选择项目" }).click();
  await page.getByRole("option", { name: /VACC/u }).click();
  await panel.getByRole("button", { name: "授权", exact: true }).click();
  const revoke = panel.getByRole("button", { name: `撤销 ${code}` });
  await expect(revoke).toBeVisible();
  for (const theme of ["light", "dark"]) {
    await page.evaluate((value) => window.localStorage.setItem("atm.theme", value), theme);
    await page.reload();
    await expect(revoke).toBeVisible();
    await panel.scrollIntoViewIfNeeded();
    await page.waitForTimeout(500);
    await panel.screenshot({ path: resolve(shots, `${theme}.png`), animations: "disabled" });
  }

  const given = await use();
  expect(given.status(), await given.text()).toBe(200);
  expect(await given.json()).toEqual({ project: code, values: { [name]: VALUE } });

  await revoke.click();
  await expect(revoke).toHaveCount(0);
  expect((await use()).status()).toBe(403);
  await agent.dispose();
  const { id, version } = (await made.json()) as { id: string; version: number };
  await request.delete(`${apiUrl}/vault/items/${encodeURIComponent(id)}?version=${version}`, {
    headers,
  });
});
