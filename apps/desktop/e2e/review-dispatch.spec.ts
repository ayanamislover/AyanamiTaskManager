import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { expect, request as createRequest, test, type APIRequestContext } from "@playwright/test";
import { agentContext, agentEndpoint } from "./agent.js";

// 评审派单（ATM-T-1286）：Agent 照真实做法经 Agent HTTP 的 /mcp/core 发起复核，ATM 的评审派单器接手。
// e2e 宿主的评审方一律「找不到」，所以这一轮一定失败：抽屉里要看到失败原因与怎么办，REVIEW 任务被阻塞。
const apiUrl = "http://127.0.0.1:4394/api/v1";
const headers = { authorization: "Bearer e2e-user-token" };
const project = "RDE2E";
const shots = resolve("output", "playwright");

let rpcId = 0;
async function tool(agent: APIRequestContext, name: string, args: Record<string, unknown>) {
  const response = await agent.post(`${agentEndpoint().endpoint}/mcp/core`, {
    data: { jsonrpc: "2.0", id: ++rpcId, method: "tools/call", params: { name, arguments: args } },
  });
  expect(response.status()).toBe(200);
  const body = (await response.json()) as {
    result?: { isError?: boolean; structuredContent?: Record<string, any> };
  };
  expect(body.result?.isError, `${name}: ${JSON.stringify(body)}`).toBeFalsy();
  return body.result!.structuredContent!;
}

test.beforeAll(async () => {
  mkdirSync(shots, { recursive: true });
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
      { timeout: 60_000 },
    )
    .toBe(200);
  const projects = (await (await api.get(`${apiUrl}/projects`)).json()) as Array<{ code: string }>;
  if (!projects.some((p) => p.code === project)) {
    const created = await api.post(`${apiUrl}/projects`, {
      data: { name: "Review E2E", sourcePath: null, code: project, description: "评审派单 e2e" },
    });
    expect(created.ok()).toBeTruthy();
  }
  await api.dispose();
});

test("Agent 发起的复核派给评审方；评审方找不到时抽屉写明原因与怎么办", async ({ page }) => {
  test.setTimeout(120_000);
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  const agent = await agentContext();
  try {
    const on = await api.put(`${apiUrl}/review-dispatch/config`, { data: { enabled: true } });
    expect(on.ok(), await on.text()).toBeTruthy();

    const begin = await tool(agent, "atm_begin", {
      project,
      agent_id: "claude-code",
      resume: false,
      brief: "none",
    });
    const session = String(begin.session);
    const created = await tool(agent, "atm_task_create", {
      session,
      items: [{ title: "被审的改动", checklist: [{ title: "独立评审" }] }],
    });
    const parent = String(created.refs["1"]);
    const checklist = String(created.checklist[parent][0]);
    const reviewTask = await tool(agent, "atm_task_create", {
      session,
      items: [{ title: "评审被审的改动", type: "REVIEW", parent, assignee_agent_id: "codex" }],
    });
    const review = String(reviewTask.refs["1"]);
    const asked = await tool(agent, "atm_task_patch", {
      session,
      task_key: review,
      operation: "review_request",
      expected_version: 1,
      parent_checklist_id: checklist,
      expected_parent_checklist_version: 0,
      candidate_hashes: { "git.head": "abcdef1" },
      scenario: "本机单用户",
      risk: "NORMAL",
    });
    expect(JSON.stringify(asked)).toContain('"QUEUED"');

    // 派单器每 10 秒看一次；失败后 REVIEW 任务被阻塞。
    await expect
      .poll(
        async () => {
          const r = await api.get(`${apiUrl}/projects/${project}/work-items/${review}?view=full`);
          return ((await r.json()) as { status?: string }).status;
        },
        { timeout: 60_000, intervals: [1_000] },
      )
      .toBe("BLOCKED");

    for (const [key, name] of [
      [review, "review"],
      [parent, "parent"],
    ] as const) {
      await page.goto(`/#project:${project}`);
      await page.getByRole("row", { name: new RegExp(`打开任务 ${key}：`, "u") }).click();
      const drawer = page.getByRole("dialog", { name: "任务详情" });
      const section = drawer.getByTestId("task-review");
      await expect(section).toBeVisible();
      await expect(section.locator('[data-state="FAILED"]')).toHaveText("派单失败");
      await expect(section.locator(".atm-inline-error")).not.toBeEmpty();
      await expect(section.locator(".atm-task-review-fix")).not.toBeEmpty();
      await section.scrollIntoViewIfNeeded();
      await page.waitForTimeout(400);
      await section.screenshot({
        path: resolve(shots, `rd-drawer-${name}.png`),
        animations: "disabled",
      });
      await page.keyboard.press("Escape");
      await expect(drawer).toBeHidden();
    }
  } finally {
    await api.put(`${apiUrl}/review-dispatch/config`, { data: { enabled: false } });
    await api.dispose();
    await agent.dispose();
  }
});
