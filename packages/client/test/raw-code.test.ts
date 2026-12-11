import { describe, expect, it } from "vitest";
import { AyanamiClientError, requestJson } from "../src/http.js";

function respond(status: number, body: unknown): typeof fetch {
  return (async () =>
    new Response(JSON.stringify(body), {
      status,
      headers: { "content-type": "application/json" },
    })) as unknown as typeof fetch;
}

async function failure(status: number, error: Record<string, unknown>) {
  try {
    await requestJson({
      endpoint: "http://atm.test",
      token: "t",
      fetchImpl: respond(status, { error, request_id: "r-1" }),
      method: "GET",
      path: "/api/v1/x",
    });
  } catch (caught) {
    return caught as AyanamiClientError;
  }
  throw new Error("expected a failure");
}

// ADR-018 第 3 节第 1、2 条：领域错误的策略契约不动，显示用的码由 rawCode 承接。
describe("客户端保留服务端原样的错误码", () => {
  it("界面专有码不带 retryable 也能构造，code 落成 INVALID_RESPONSE、rawCode 保留原码", async () => {
    const error = await failure(503, { code: "SYNC_UNAVAILABLE", message: "手机同步没有启用" });
    expect(error).toBeInstanceOf(AyanamiClientError);
    expect(error.code).toBe("INVALID_RESPONSE");
    expect(error.rawCode).toBe("SYNC_UNAVAILABLE");
    expect(error.message).toBe("手机同步没有启用");
    expect(typeof error.retryable).toBe("boolean");
  });

  it("完全未知的码保留 rawCode", async () => {
    const error = await failure(409, { code: "SOMETHING_NEW", message: "x", retryable: false });
    expect([error.code, error.rawCode]).toEqual(["INVALID_RESPONSE", "SOMETHING_NEW"]);
  });

  it("3.x 新增的领域码同样保留 rawCode；认识的 2.x 码两者相同", async () => {
    const busy = await failure(503, { code: "STORE_BUSY", message: "库忙", retryable: true });
    expect([busy.code, busy.rawCode]).toEqual(["INVALID_RESPONSE", "STORE_BUSY"]);
    const conflict = await failure(409, {
      code: "VERSION_CONFLICT",
      message: "版本已变化",
      retryable: true,
    });
    expect([conflict.code, conflict.rawCode]).toEqual(["VERSION_CONFLICT", "VERSION_CONFLICT"]);
  });

  // ADR-020 §7.4（ADR-018 附注）：密钥库的领域码带策略进了 AtmErrorCode，客户端认得原码，不再落成 INVALID_RESPONSE。
  it("密钥库的领域码保留为 code，reason 与 details 照读", async () => {
    const unavailable = await failure(503, {
      code: "VAULT_UNAVAILABLE",
      message: "密钥库当前不可用",
      retryable: false,
      reason: "VAULT_DPAPI_UNAVAILABLE",
    });
    expect([unavailable.code, unavailable.rawCode, unavailable.reason]).toEqual([
      "VAULT_UNAVAILABLE",
      "VAULT_UNAVAILABLE",
      "VAULT_DPAPI_UNAVAILABLE",
    ]);
    expect(unavailable.retryable).toBe(false);
    const taken = await failure(409, {
      code: "VAULT_NAME_TAKEN",
      message: "已经有同名的条目",
      details: { item: "API_KEY" },
    });
    expect([taken.code, taken.retryable, taken.details]).toEqual([
      "VAULT_NAME_TAKEN",
      false,
      { item: "API_KEY" },
    ]);
    const limit = await failure(429, { code: "SECRET_RUN_LIMIT", message: "x" });
    expect([limit.code, limit.retryable]).toEqual(["SECRET_RUN_LIMIT", true]);
  });

  it("界面信封的 reason 读出来；没有时为 null", async () => {
    const withReason = await failure(422, {
      code: "VALIDATION_ERROR",
      message: "x",
      retryable: false,
      reason: "TITLE_REQUIRED",
    });
    expect(withReason.reason).toBe("TITLE_REQUIRED");
    const without = await failure(422, {
      code: "VALIDATION_ERROR",
      message: "x",
      retryable: false,
    });
    expect(without.reason).toBeNull();
  });
});

// ADR-018 第 3 节：连不上服务时给界面一个码，英文界面不再只剩「Something went wrong (UNKNOWN).」。
describe("连不上服务", () => {
  async function thrown(fetchImpl: typeof fetch) {
    try {
      await requestJson({
        endpoint: "http://atm.test",
        token: "t",
        fetchImpl,
        method: "GET",
        path: "/x",
      });
    } catch (caught) {
      return caught;
    }
    throw new Error("expected a failure");
  }

  it("fetch 本身失败：rawCode 是 NETWORK_ERROR，可以重试", async () => {
    const error = (await thrown((async () => {
      throw new TypeError("Failed to fetch");
    }) as unknown as typeof fetch)) as AyanamiClientError;
    expect(error).toBeInstanceOf(AyanamiClientError);
    expect([error.code, error.rawCode, error.status, error.retryable]).toEqual([
      "INVALID_RESPONSE",
      "NETWORK_ERROR",
      0,
      true,
    ]);
  });

  it("宿主桥拒绝时自带的码原样交出", async () => {
    const bridge = Object.assign(new Error("服务尚未就绪"), { code: "SERVICE_BUSY" });
    const error = await thrown((async () => {
      throw bridge;
    }) as unknown as typeof fetch);
    expect(error).toBe(bridge);
  });

  it("非 JSON 应答带子码", async () => {
    const error = (await thrown(
      (async () => new Response("<html>", { status: 502 })) as unknown as typeof fetch,
    )) as AyanamiClientError;
    expect([error.code, error.reason]).toEqual(["INVALID_RESPONSE", "NON_JSON_RESPONSE"]);
  });
});
