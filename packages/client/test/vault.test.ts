import { describe, expect, it, vi } from "vitest";
import { AyanamiClient } from "../src/index.js";

type Captured = { url: string; method: string; body: unknown };

function recordingClient() {
  const calls: Captured[] = [];
  const fetchImpl = (async (input: string | URL | Request, init?: RequestInit) => {
    calls.push({
      url: String(input),
      method: String(init?.method),
      body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined,
    });
    return new Response("{}", { status: 200, headers: { "content-type": "application/json" } });
  }) as typeof fetch;
  const client = new AyanamiClient({ endpoint: "http://127.0.0.1:4394", token: "t", fetchImpl });
  return { client, calls };
}

describe("密钥库 REST 客户端", () => {
  it("打到 docs/secrets-vault.md §8.3 规定的路径与方法，值只在请求体里", async () => {
    const { client, calls } = recordingClient();
    await client.getVaultStatus();
    await client.listVaultItems();
    await client.createVaultItem({ name: "API_KEY", kind: "env", value: "v" });
    await client.updateVaultItem("01B", { version: 2, value: "é\n\u0000" });
    await client.updateVaultItem("01 A", { version: 3, valueBase64: "AP8" });
    await client.deleteVaultItem("01A", 4);
    await client.listVaultItemHistory("01A");
    await client.listDeletedVaultItems();
    await client.restoreVaultHistory("01A", "01H", { absent: true });
    await client.listVaultAudit("01C");
    await client.listVaultAudit();
    await client.rotateVaultKey();
    const base = "http://127.0.0.1:4394/api/v1/vault";
    expect(calls.map((c) => [c.method, c.url])).toEqual([
      ["GET", `${base}/status`],
      ["GET", `${base}/items`],
      ["POST", `${base}/items`],
      ["PATCH", `${base}/items/01B`],
      ["PATCH", `${base}/items/01%20A`],
      ["DELETE", `${base}/items/01A?version=4`],
      ["GET", `${base}/items/01A/history`],
      ["GET", `${base}/history?deleted=1`],
      ["POST", `${base}/items/01A/history/01H/restore`],
      ["GET", `${base}/audit?cursor=01C`],
      ["GET", `${base}/audit`],
      ["POST", `${base}/lk/rotate`],
    ]);
    // 文本值在客户端按 UTF-8 编成 valueBase64（线上只有这一种写法）。
    expect(calls[2]?.body).toEqual({ name: "API_KEY", kind: "env", valueBase64: "dg" });
    expect(calls[3]?.body).toEqual({ version: 2, valueBase64: "w6kKAA" });
    expect(calls[4]?.body).toEqual({ version: 3, valueBase64: "AP8" });
    expect(calls[8]?.body).toEqual({ absent: true });
  });
  it("编码文本值用的字节缓冲在发出前清零（评审 r2 P1-02）", async () => {
    const { client, calls } = recordingClient();
    const encode = vi.spyOn(TextEncoder.prototype, "encode");
    const value = "SENTINEL-value-0123456789-abcdefghijk";
    try {
      await client.createVaultItem({ name: "K", kind: "env", value });
      await client.updateVaultItem("01B", { version: 2, value });
      const ours = encode.mock.results
        .map((r) => r.value as Uint8Array)
        .filter((b) => b.length === value.length);
      expect(ours).toHaveLength(2);
      for (const bytes of ours) expect(bytes.every((b) => b === 0)).toBe(true);
      // 清零发生在编码之后：线上的值是对的。
      expect(calls[0]?.body).toMatchObject({
        valueBase64: Buffer.from(value).toString("base64url"),
      });
      expect(calls[1]?.body).toMatchObject({
        valueBase64: Buffer.from(value).toString("base64url"),
      });
    } finally {
      encode.mockRestore();
    }
  });
});
