import { resolve } from "node:path";
import { expect, request as createRequest, test } from "@playwright/test";
import { agentApi, agentContext } from "./agent.js";

const apiUrl = "http://127.0.0.1:4394/api/v1";
// 分离凭证（ATM-T-0503）：场景搭建与界面走用户 token；daemon.json 里的是 Agent token。
const headers = { authorization: "Bearer e2e-user-token" };

/**
 * ATM-T-1193（peer r1 R1-1、R1-2）：对账列表上真点处置按钮，写请求真的到服务端——
 * 退回待办把任务放回 READY；取消必须写原因；父任务被完成闸门拦下时列出还差什么、能直接打开任务。
 * 场景由一个 Agent 干了一半、以 paused 结束并释放领取造出来，全走真实的 Agent / 用户接口。
 */
test("对账列表就地处置没人在做的任务", async ({ page }) => {
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  const agent = await agentContext();
  const suffix = Date.now().toString(36);
  const title = (name: string) => `${name} ${suffix}`;
  // 自己的项目：可以单独跑，也不往别的用例的对账里塞东西。
  const projects = (await (await api.get(`${apiUrl}/projects`)).json()) as Array<{ code: string }>;
  if (!projects.some((project) => project.code === "RECON")) {
    const project = await api.post(`${apiUrl}/projects`, {
      data: { name: "对账处置验收", sourcePath: null, code: "RECON", description: "对账处置 E2E" },
    });
    expect(project.ok(), await project.text()).toBeTruthy();
  }
  let objectives = (await (await api.get(`${apiUrl}/projects/RECON/objectives`)).json()) as Array<{
    id: string;
  }>;
  if (!objectives.length) {
    const objective = await api.post(`${apiUrl}/projects/RECON/ui/objectives`, {
      data: {
        opId: `e2e-reconcile-objective-${suffix}`,
        title: "对账处置",
        description: "",
        definitionOfDone: [],
      },
    });
    expect(objective.ok(), await objective.text()).toBeTruthy();
    objectives = [(await objective.json()) as { id: string }];
  }
  const begin = await agent.post(`${agentApi()}/sessions`, {
    data: {
      cwd: process.cwd(),
      projectCode: "RECON",
      mode: "project",
      agentId: `e2e-reconcile-${suffix}`,
      displayName: `E2E Reconcile ${suffix}`,
      clientKind: "playwright",
      role: "PRIMARY",
      resume: false,
      allowProjectCreate: false,
    },
  });
  expect(begin.ok()).toBeTruthy();
  const session = String((await begin.json()).session);
  const base = {
    objectiveId: objectives[0]!.id,
    type: "TASK",
    priority: "NORMAL",
    status: "READY",
  };
  const created = await agent.post(`${agentApi()}/projects/RECON/work-items`, {
    data: {
      session,
      opId: `e2e-reconcile-create-${suffix}`,
      items: [
        { ...base, clientRef: "back", title: title("退回待办"), acceptance: [], checklist: [] },
        { ...base, clientRef: "drop", title: title("取消掉"), acceptance: [], checklist: [] },
        {
          ...base,
          clientRef: "parent",
          title: title("收口父任务"),
          acceptance: [],
          checklist: [{ title: "发布说明已更新" }],
        },
        {
          ...base,
          clientRef: "child",
          parentRef: "parent",
          title: title("子任务"),
          acceptance: [],
          checklist: [],
        },
      ],
    },
  });
  expect(created.ok(), await created.text()).toBeTruthy();
  const refs = (await created.json()).refs as Record<string, string>;
  const task = async (key: string) =>
    (await (await api.get(`${apiUrl}/projects/RECON/ui/work-items/${key}`)).json()) as {
      status: string;
      version: number;
      cancelReason?: string | null;
    };
  const patch = async (key: string, operation: string) => {
    const response = await agent.post(`${agentApi()}/projects/RECON/work-items/patch`, {
      data: {
        session,
        opId: `e2e-reconcile-${key}-${operation}-${suffix}`,
        items: [{ taskKey: key, expectedVersion: (await task(key)).version, operation }],
      },
    });
    expect(response.ok(), await response.text()).toBeTruthy();
  };
  for (const ref of ["back", "drop", "parent"]) await patch(refs[ref]!, "start");
  for (const op of ["start", "complete"]) await patch(refs.child!, op);
  // 干了一半就走：paused 结束、释放领取，三个任务都停在进行中，没人领。
  const close = await agent.post(`${agentApi()}/sessions/${session}/close`, {
    data: {
      project: "RECON",
      opId: `e2e-reconcile-close-${suffix}`,
      outcome: "paused",
      summary: "对账处置 E2E：先停",
      next: [],
      releaseClaims: true,
    },
  });
  expect(close.ok(), await close.text()).toBeTruthy();

  try {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/#project:RECON");
    await page
      .getByRole("region", { name: "项目诊断" })
      .getByRole("button", { name: "展开项目诊断" })
      .click();
    await page.getByRole("button", { name: "展开任务对账" }).click();
    const panel = page.locator(".atm-project-reconcile");
    const row = (name: string) => panel.locator(".atm-reconcile-row", { hasText: title(name) });
    await expect(row("退回待办")).toBeVisible();
    await expect(row("退回待办")).toContainText("没人在做");
    await expect(row("收口父任务")).toContainText("可以收口");

    // 退回待办：写请求真的发出去，任务回到 READY，这一行消失。
    await row("退回待办").getByRole("button", { name: "退回待办", exact: true }).click();
    await expect(row("退回待办")).toHaveCount(0);
    expect((await task(refs.back!)).status).toBe("READY");

    // 取消：原因为空时确认不了；放弃不写；写了原因才取消，原因落库。
    await row("取消掉").getByRole("button", { name: "取消", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: `取消任务 ${refs.drop}` });
    await expect(dialog).toBeVisible();
    const confirm = dialog.getByRole("button", { name: "取消任务" });
    await expect(confirm).toBeDisabled();
    await dialog.getByLabel("取消原因").fill("   ");
    await expect(confirm).toBeDisabled();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    expect((await task(refs.drop!)).status).toBe("IN_PROGRESS");
    await row("取消掉").getByRole("button", { name: "取消", exact: true }).click();
    await dialog.getByLabel("取消原因").fill("需求已撤销");
    await confirm.click();
    await expect(row("取消掉")).toHaveCount(0);
    const dropped = await task(refs.drop!);
    expect(dropped.status).toBe("CANCELLED");
    expect(dropped.cancelReason).toBe("需求已撤销");

    // 父任务的检查项还没勾：完成被闸门拦下，说清楚差什么，能直接打开任务去补。
    await row("收口父任务").getByRole("button", { name: "完成", exact: true }).click();
    const gate = panel.locator(".atm-reconcile-gate");
    await expect(gate).toContainText(`${refs.parent} 还不能完成`);
    await expect(gate).toContainText("还有 1 条检查项没完成");
    await page.screenshot({
      path: resolve("output", "playwright", "e2e-reconcile-gate-light.png"),
      fullPage: true,
    });
    await gate.getByRole("button", { name: "打开任务" }).click();
    await expect(page.getByRole("dialog", { name: "任务详情" })).toBeVisible();
    expect((await task(refs.parent!)).status).toBe("IN_PROGRESS");
  } finally {
    // 收拾：把还开着的两个任务取消掉，不留给后面的用例。
    for (const ref of ["back", "parent"]) {
      const current = await task(refs[ref]!);
      if (["DONE", "CANCELLED"].includes(current.status)) continue;
      await api.post(`${apiUrl}/projects/RECON/ui/work-items/patch`, {
        data: {
          opId: `e2e-reconcile-cleanup-${ref}-${suffix}`,
          items: [
            {
              taskKey: refs[ref],
              expectedVersion: current.version,
              operation: "cancel",
              cancelReason: "对账处置 E2E 清理",
            },
          ],
        },
      });
    }
    await api.dispose();
    await agent.dispose();
  }
});
