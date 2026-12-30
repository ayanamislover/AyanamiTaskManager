import { describe, expect, it } from "vitest";
import { ATM_QUERY_REFRESH_INTERVAL_MS, createAyanamiQueryClient } from "../src/query-policy.js";

describe("ATM 客户端刷新策略", () => {
  it("所有活跃查询默认每 30 秒刷新一次", () => {
    const client = createAyanamiQueryClient();

    expect(ATM_QUERY_REFRESH_INTERVAL_MS).toBe(30_000);
    expect(client.getDefaultOptions().queries?.refetchInterval).toBe(30_000);
  });

  it("服务在本机：电脑断了网，读写都不等", () => {
    const defaults = createAyanamiQueryClient().getDefaultOptions();
    expect(defaults.queries?.networkMode).toBe("always");
    expect(defaults.mutations?.networkMode).toBe("always");
  });

  it("失败再问一次；404 是宿主没有这一项，不再问", () => {
    const retry = createAyanamiQueryClient().getDefaultOptions().queries?.retry as (
      failures: number,
      error: unknown,
    ) => boolean;
    expect(retry(0, Object.assign(new Error("忙"), { status: 503 }))).toBe(true);
    expect(retry(0, new Error("断网"))).toBe(true);
    expect(retry(1, new Error("断网"))).toBe(false);
    expect(retry(0, Object.assign(new Error("没有"), { status: 404 }))).toBe(false);
  });
});
