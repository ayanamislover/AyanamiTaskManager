import { describe, expect, it } from "vitest";
import { AyanamiClient } from "../src/index.js";

/** 注入 fetch：记下每次请求的方法、地址与请求体，按顺序回放给定的响应体。 */
function recordingClient(responses: unknown[]) {
  const calls: Array<{ request: string; body: unknown }> = [];
  const fetchImpl = (async (input: string | URL | Request, init?: RequestInit) => {
    calls.push({
      request: `${String(init?.method)} ${String(input)}`,
      body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined,
    });
    return new Response(JSON.stringify(responses.shift() ?? {}), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  }) as typeof fetch;
  const client = new AyanamiClient({ endpoint: "http://atm.test", token: "t", fetchImpl });
  return { client, calls };
}

describe("typed client", () => {
  // ATM-T-0494：URL 写错时授权会悄悄变成拒绝。
  it("垃圾箱列表带恢复请求，授权与拒绝打到各自的路由", async () => {
    const pending = { id: "r/1", status: "PENDING" };
    const { client, calls } = recordingClient([
      [{ code: "CTRSH", restoreRequest: pending }],
      { request: { ...pending, status: "REJECTED" }, project: { lifecycle: "TRASHED" } },
      { request: { ...pending, status: "APPROVED" }, project: { lifecycle: "ACTIVE" } },
    ]);
    await expect(client.projects.trashed()).resolves.toMatchObject([
      { code: "CTRSH", restoreRequest: { id: "r/1", status: "PENDING" } },
    ]);
    await expect(client.projects.rejectRestoreRequest("r/1")).resolves.toMatchObject({
      request: { status: "REJECTED" },
      project: { lifecycle: "TRASHED" },
    });
    await expect(client.projects.approveRestoreRequest("r/1")).resolves.toMatchObject({
      request: { status: "APPROVED" },
      project: { lifecycle: "ACTIVE" },
    });
    expect(calls.map((call) => call.request)).toEqual([
      "GET http://atm.test/api/v1/trash/projects",
      "POST http://atm.test/api/v1/trash/restore-requests/r%2F1/reject",
      "POST http://atm.test/api/v1/trash/restore-requests/r%2F1/approve",
    ]);
  });

  // 路径与方法由 ui-bridge/tests/routes.rs 对着路由表核对，它不看查询参数；参数在这里钉。
  it("搜索与对账的查询参数照发，没给的不带", async () => {
    const { client, calls } = recordingClient([]);
    await client.search("分页 关键字");
    await client.search("分页", "CLI", 1, "s1.next.digest");
    await client.projects.reconciliation("CLI");
    await client.projects.reconciliation("CLI", true);
    expect(calls.map((call) => decodeURIComponent(call.request).replaceAll("+", " "))).toEqual([
      "GET http://atm.test/api/v1/search?query=分页 关键字&limit=20",
      "GET http://atm.test/api/v1/projects/CLI/search?query=分页&limit=1&cursor=s1.next.digest",
      "GET http://atm.test/api/v1/projects/CLI/reconciliation",
      "GET http://atm.test/api/v1/projects/CLI/reconciliation?include_active=1",
    ]);
    expect(calls.every((call) => call.body === undefined)).toBe(true);
  });
});
