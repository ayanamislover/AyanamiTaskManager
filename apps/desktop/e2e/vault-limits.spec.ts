import { expect, test } from "@playwright/test";

// 密钥库写入的大小上限经 e2e 适配器（评审 r2 P2-01）：适配器的传输读取上限与正式宿主一致，合法的最大文件值
// （FILE_MAX 字节的 base64url）能新建、能修改；多一个字节是 VAULT_ITEM_TOO_LARGE；其余路由仍是 2 MiB。
// 值是用例自己造的测试字节，数据根在 output/e2e 下（start-e2e.ts 每次清空）。
const apiUrl = "http://127.0.0.1:4394/api/v1";
const headers = { authorization: "Bearer e2e-user-token", "content-type": "application/json" };
const FILE_MAX = 2 * 1024 * 1024;
const MIB2 = 2 * 1024 * 1024;

function fileBytes(length: number, seed: number): Buffer {
  const bytes = Buffer.alloc(length);
  for (let i = 0; i < length; i += 1) bytes[i] = (i * 131 + seed) % 251;
  return bytes;
}

test("FILE_MAX 大小的文件值经适配器能新建、能修改，超一个字节被拒", async ({ request }) => {
  const status = await request.get(`${apiUrl}/vault/status`, { headers });
  expect(status.status()).toBe(200);
  expect(((await status.json()) as { states: string[] }).states).toContain("VAULT_OK");

  const name = `e2e-limit-${Date.now()}.bin`;
  const create = JSON.stringify({
    name,
    kind: "file",
    valueBase64: fileBytes(FILE_MAX, 1).toString("base64url"),
    note: "\u0001".repeat(2048),
  });
  expect(create.length).toBeGreaterThan(MIB2);
  const made = await request.post(`${apiUrl}/vault/items`, { headers, data: create });
  expect(made.status(), await made.text()).toBe(201);
  const { id, version } = (await made.json()) as { id: string; version: number };

  const patch = JSON.stringify({
    version,
    valueBase64: fileBytes(FILE_MAX, 7).toString("base64url"),
  });
  const changed = await request.patch(`${apiUrl}/vault/items/${encodeURIComponent(id)}`, {
    headers,
    data: patch,
  });
  expect(changed.status(), await changed.text()).toBe(200);

  const listed = (await (await request.get(`${apiUrl}/vault/items`, { headers })).json()) as {
    id: string;
    size: number;
  }[];
  expect(listed.find((item) => item.id === id)?.size).toBe(FILE_MAX);

  const over = await request.post(`${apiUrl}/vault/items`, {
    headers,
    data: JSON.stringify({
      name: `${name}.over`,
      kind: "file",
      valueBase64: fileBytes(FILE_MAX + 1, 3).toString("base64url"),
    }),
  });
  expect(over.status()).toBe(422);
  expect(((await over.json()) as { error: { code: string } }).error.code).toBe(
    "VAULT_ITEM_TOO_LARGE",
  );

  // 其他路由不因此放宽：超过 2 MiB 的正文仍是 413。
  const other = await request.post(`${apiUrl}/projects`, {
    headers,
    data: JSON.stringify({ name: "x".repeat(MIB2) }),
  });
  expect(other.status()).toBe(413);

  const removed = await request.delete(
    `${apiUrl}/vault/items/${encodeURIComponent(id)}?version=${(await changed.json()).version}`,
    { headers },
  );
  expect(removed.status()).toBe(200);
});
