import { describe, expect, expectTypeOf, it } from "vitest";
import {
  AtmError,
  ERROR_POLICIES,
  LEGACY_ERROR_POLICIES,
  VAULT_ERROR_POLICIES,
  isAtmErrorCode,
  type AtmErrorCode,
  type ErrorDetailsByCode,
} from "../src/index.js";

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
});
