import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, expectTypeOf, it } from "vitest";
import {
  AtmError,
  ERROR_POLICIES,
  LEGACY_ERROR_POLICIES,
  VAULT_ERROR_POLICIES,
  isAtmErrorCode,
  noteSuppressed,
  type AtmErrorCode,
  type ErrorDetailsByCode,
} from "../src/index.js";

function sourceFiles(root: string): string[] {
  return readdirSync(root, { withFileTypes: true }).flatMap((entry) => {
    const path = join(root, entry.name);
    return entry.isDirectory() ? sourceFiles(path) : entry.name.endsWith(".ts") ? [path] : [];
  });
}

function atmErrorCodes(source: string): string[] {
  return Array.from(
    source.matchAll(/new\s+AtmError\s*\(\s*["']([A-Z][A-Z0-9_]*)["']/gu),
    (match) => match[1]!,
  );
}

function unregisteredAtmErrorCodes(source: string): string[] {
  return atmErrorCodes(source).filter((code) => !isAtmErrorCode(code));
}

describe("AtmError registry", () => {
  it("rejects unknown runtime codes instead of silently mapping them to 500", () => {
    expect(isAtmErrorCode("VERSION_CONFLICT")).toBe(true);
    expect(isAtmErrorCode("VERSION_CONFLCIT")).toBe(false);
    expect(() => new AtmError("VERSION_CONFLCIT" as AtmErrorCode)).toThrow(
      "Unknown ATM error code",
    );
  });

  it("keeps the registry and public union bound together", () => {
    expect(ERROR_POLICIES.INTERNAL_ERROR).toEqual({ httpStatus: 500, retryable: true });
    expect(ERROR_POLICIES.CANDIDATE_HASH_MISMATCH).toEqual({
      httpStatus: 422,
      retryable: false,
    });
    expect(ERROR_POLICIES.COMPLETION_GATE_FAILED).toEqual({
      httpStatus: 409,
      retryable: false,
    });
    expectTypeOf<keyof typeof ERROR_POLICIES>().toEqualTypeOf<AtmErrorCode>();
    expectTypeOf<ConstructorParameters<typeof AtmError>[0]>().toEqualTypeOf<AtmErrorCode>();
    expectTypeOf<ErrorDetailsByCode["INVALID_TRANSITION"]>().toMatchTypeOf<{
      current_status: string;
      requested_status: string;
    }>();
  });

  it("keeps the 2.x table frozen and adds the vault codes with their policies (ADR-018 note)", () => {
    expect(Object.keys(LEGACY_ERROR_POLICIES)).toHaveLength(108);
    expect(Object.keys(ERROR_POLICIES).sort()).toEqual(
      [...Object.keys(LEGACY_ERROR_POLICIES), ...Object.keys(VAULT_ERROR_POLICIES)].sort(),
    );
    for (const code of Object.keys(VAULT_ERROR_POLICIES)) {
      expect(Object.hasOwn(LEGACY_ERROR_POLICIES, code)).toBe(false);
      expect(isAtmErrorCode(code)).toBe(true);
    }
    // 识别与策略一起加：构造器查得到默认值，不会二次抛错（ADR-018 第 1 条担心的情形）。
    const e = new AtmError("VAULT_UNAVAILABLE");
    expect([e.httpStatus, e.retryable]).toEqual([503, false]);
    expect(new AtmError("SECRET_RUN_LIMIT").retryable).toBe(true);
  });

  it("detects an unregistered production code in its positive control", () => {
    expect(unregisteredAtmErrorCodes('throw new AtmError("VERSION_CONFLCIT")')).toEqual([
      "VERSION_CONFLCIT",
    ]);
  });

  it("keeps every production AtmError literal in the runtime registry", () => {
    // 依赖本包的只有 client 与 protocol（architecture-policy.ts 的包表守着）；本包自己也会造错误。
    const sources = ["packages/client/src", "packages/errors/src", "packages/protocol/src"]
      .flatMap((root) => sourceFiles(resolve(process.cwd(), root)))
      .map((file) => [file, readFileSync(file, "utf8")] as const);
    const findings = sources.flatMap(([file, source]) =>
      unregisteredAtmErrorCodes(source).map((code) => `${file}: ${code}`),
    );

    expect(findings).toEqual([]);
    // 扫得到真实的字面量，否则上一条只是在对空集成立。
    expect(sources.flatMap(([, source]) => atmErrorCodes(source))).toEqual(
      expect.arrayContaining(["EXTERNAL_NAME_MISSING", "INTERNAL_ERROR", "INVALID_TRANSITION"]),
    );
  });
});

// 清理失败挂在原始错误上，而不是顶替它（ATM-T-0504）。
describe("noteSuppressed", () => {
  it("keeps the primary error and accumulates secondary failures in order", () => {
    const primary = new Error("rename-blocked");
    const first = new Error("cleanup-blocked");
    const second = new Error("close-failed");
    noteSuppressed(primary, first);
    noteSuppressed(primary, second);
    expect(primary.message).toBe("rename-blocked");
    expect(Reflect.get(primary, "suppressed")).toEqual([first, second]);
    expect(primary.cause).toBeUndefined();
  });

  it("leaves non-object primaries untouched", () => {
    expect(() => noteSuppressed("text", new Error("x"))).not.toThrow();
    expect(() => noteSuppressed(null, new Error("x"))).not.toThrow();
  });
});
