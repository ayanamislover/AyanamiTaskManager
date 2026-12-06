import type { Page } from "@playwright/test";
import { afterEach, describe, expect, it } from "vitest";
import { rendererRequest } from "../../../scripts/renderer-user-request.js";

// 宿主的界面在途名额满了回 SERVICE_BUSY、不排队；验收脚本撞上要退避重试，别的错误照常抛
// （3.1.1、3.2.0 发版的 budget 阶段各被它中止一次）。
type Bridge = (request: unknown) => Promise<{ status: number; body: string }>;

function fakePage(bridge: Bridge): Page {
  (globalThis as any).window = { ayanamiDesktop: { runtimeRequest: bridge } };
  return {
    waitForFunction: async () => undefined,
    evaluate: async (fn: (arg: unknown) => unknown, arg: unknown) => fn(arg),
  } as unknown as Page;
}

function failure(code: string): Error {
  return Object.assign(new Error(code === "SERVICE_BUSY" ? "界面请求太多，稍后再试" : code), {
    code,
  });
}

afterEach(() => {
  delete (globalThis as any).window;
});

describe("rendererRequest", () => {
  it("retries while the host says SERVICE_BUSY, then returns the answer", async () => {
    let calls = 0;
    const page = fakePage(async () => {
      calls += 1;
      if (calls <= 2) throw failure("SERVICE_BUSY");
      return { status: 201, body: '{"id":"x"}' };
    });
    const response = await rendererRequest<{ id: string }>(page, "POST", "/api/v1/exports/PFM");
    expect(calls).toBe(3);
    expect(response.status).toBe(201);
    expect(response.body).toEqual({ id: "x" });
    // 只算成功那一次，不含退避（100 + 200 ms）。
    expect(response.ms).toBeLessThan(100);
  });

  it("throws other bridge errors at once", async () => {
    let calls = 0;
    const page = fakePage(async () => {
      calls += 1;
      throw failure("FORBIDDEN");
    });
    await expect(rendererRequest(page, "GET", "/api/v1/backups")).rejects.toThrow("FORBIDDEN");
    expect(calls).toBe(1);
  });
});
