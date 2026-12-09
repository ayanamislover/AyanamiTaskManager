import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { AyanamiClient } from "@ayanami-task/client";
import { errorInfo, i18nFor } from "../src/i18n/index.js";
import { reasonTexts } from "../src/i18n/en/errors.js";

// ADR-018 第 3 节第 7 条：ui-bridge 两条 reply 路径的真实应答（Rust 用例写出的向量）→ 客户端 → 中英文渲染。
type Vector = { name: string; status: number; body: { error: Record<string, unknown> } };

const vectors = JSON.parse(
  readFileSync(
    join(process.cwd(), "apps/desktop/native/ui-bridge/tests/data/ui-error-vectors.json"),
    "utf8",
  ),
) as Vector[];

/** 与 renderer 同一条路：AyanamiClient 的 fetchImpl 收到桥的应答。 */
async function clientError(body: unknown, status: number): Promise<unknown> {
  const client = new AyanamiClient({
    endpoint: "http://atm.renderer.invalid",
    token: "ipc-capability",
    fetchImpl: (async () =>
      new Response(JSON.stringify(body), { status })) as unknown as typeof fetch,
  });
  try {
    await client.status();
  } catch (error) {
    return error;
  }
  throw new Error("expected a failure");
}

const zh = i18nFor("zh-CN");
const en = i18nFor("en");

function vector(name: string): Vector {
  const found = vectors.find((entry) => entry.name === name);
  if (!found) throw new Error(`no vector ${name}`);
  return found;
}

describe("界面错误信封 → 客户端 → 中英文", () => {
  it("向量覆盖两条 reply 路径与界面专有码", () => {
    expect(vectors.map((entry) => entry.name).sort()).toEqual([
      "domain-entity-not-found",
      "domain-field",
      "domain-lifecycle-reason",
      "domain-not-found",
      "domain-version-conflict",
      "tool-envelope-issues",
      "ui-only-code",
    ]);
  });

  it("中文照旧显示服务端 message；英文按逐项问题说出字段（工具信封的 details.issues）", async () => {
    const { body, status } = vector("tool-envelope-issues");
    const error = await clientError(body, status);
    expect(zh.errorText(error)).toBe(body.error.message);
    expect(en.errorText(error)).toBe("Invalid value: items[0].title (required)");
    expect(errorInfo(error).code).toBe("INVALID_ARGUMENT");
  });

  it("domain_reply 路径：子码优先，details.field 也认得", async () => {
    const { body, status } = vector("domain-field");
    expect(body.error.reason).toBe("SESSION_TIMEOUT_RANGE");
    const error = await clientError(body, status);
    expect(errorInfo(error).reason).toBe("SESSION_TIMEOUT_RANGE");
    expect(zh.errorText(error)).toBe(body.error.message);
    expect(en.errorText(error)).toBe(reasonTexts.SESSION_TIMEOUT_RANGE);
    const withoutReason = { ...body.error };
    delete withoutReason.reason;
    const plain = await clientError({ ...body, error: withoutReason }, status);
    expect(en.errorText(plain)).toBe("Invalid value: value");
  });

  it("每个向量：保留原码，中文是服务端原文，英文取目录、不落兜底、不含中文", async () => {
    const expected: Record<string, string> = {
      "domain-not-found": en.t.errors.code.PROJECT_NOT_FOUND!(
        errorInfo({ code: "x", message: "" }),
      ),
      "ui-only-code": "Dispatch isn't enabled in this ATM host.",
      "domain-entity-not-found": "That knowledge entry no longer exists.",
      "domain-lifecycle-reason": reasonTexts.PURGE_NOT_IN_TRASH as string,
      "domain-version-conflict": "This was changed somewhere else. Refresh and try again.",
    };
    for (const [name, text] of Object.entries(expected)) {
      const { body, status } = vector(name);
      const error = await clientError(body, status);
      const code = body.error.code as string;
      expect(errorInfo(error).code, name).toBe(code);
      expect(zh.errorText(error), name).toBe(body.error.message);
      expect(en.errorText(error), name).toBe(text);
      expect(en.errorText(error), name).not.toContain("Something went wrong");
      expect(en.errorText(error), name).not.toMatch(/\p{Script=Han}/u);
    }
  });

  it("子码与未知码经客户端保留下来", async () => {
    const { body, status } = vector("domain-field");
    const withReason = await clientError(
      { ...body, error: { ...body.error, reason: "TIMEOUT_RANGE" } },
      status,
    );
    expect(errorInfo(withReason).reason).toBe("TIMEOUT_RANGE");
    const unknown = await clientError(
      { ...body, error: { ...body.error, code: "SOMETHING_NEW" } },
      status,
    );
    expect(errorInfo(unknown).code).toBe("SOMETHING_NEW");
    expect(en.errorText(unknown)).toBe("Invalid value: value");
    expect(
      en.errorText(await clientError({ error: { code: "SOMETHING_NEW", message: "新的" } }, 409)),
    ).toBe("Something went wrong (SOMETHING_NEW).");
  });

  it("界面自己写过提示的码两种语言都取目录，码写在 message 里也认得", () => {
    const error = Object.assign(
      new Error("AGENT_INTEGRATION_FAILED: KIMI_CODE_CONFIG_INVALID_JSON"),
      {
        code: "AGENT_INTEGRATION_FAILED",
      },
    );
    expect(zh.errorText(error)).toBe(zh.t.errors.override.KIMI_CODE_CONFIG_INVALID_JSON);
    expect(en.errorText(error)).toBe(en.t.errors.override.KIMI_CODE_CONFIG_INVALID_JSON);
    expect(zh.errorText(new Error("其他原因"))).toBe("其他原因");
  });
});
