import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import { ProjectReconcile } from "../src/features/project-reconcile.js";
import {
  completionGateLines,
  reconcileClues,
  reconcileDispositions,
  reconcilePatchItem,
  type ReconcileItem,
} from "../src/reconcile-actions.js";
import { i18nFor } from "../src/i18n/index.js";

const { t } = i18nFor("zh-CN");
const completionGateLinesZh = (error: unknown) => completionGateLines(error, t);

function item(overrides: Partial<ReconcileItem> = {}): ReconcileItem {
  return {
    taskKey: "ATM-T-0007",
    title: "做了一半的任务",
    status: "IN_PROGRESS",
    classification: "UNOWNED",
    reason: "in_flight_without_claim",
    ageSeconds: 3 * 86_400,
    session: null,
    suggestedAction: "看最后进度与证据再处置",
    evidencePaths: [],
    version: 5,
    hasEvidence: true,
    reportedProgress: 90,
    lastProgress: "测试全绿，差文档",
    ...overrides,
  };
}

const ops = (i: ReconcileItem) => reconcileDispositions(i, t).map((a) => a.operation);

describe("对账处置（ATM-T-1193）", () => {
  it("没人在做的任务：能转验证的给转验证，都能退回待办和取消", () => {
    expect(ops(item())).toEqual(["verify", "release", "cancel"]);
    expect(ops(item({ status: "WAITING_USER" }))).toEqual(["verify", "release", "cancel"]);
    // 已经在验证、受阻、刚领取的不能再转验证。
    expect(ops(item({ status: "VERIFYING" }))).toEqual(["release", "cancel"]);
    expect(ops(item({ status: "BLOCKED" }))).toEqual(["release", "cancel"]);
    expect(ops(item({ classification: "STALLED", status: "CLAIMED" }))).toEqual([
      "release",
      "cancel",
    ]);
  });

  it("可以收口的父任务给完成与取消；其他分类只能点开再定", () => {
    expect(ops(item({ classification: "CLOSABLE_PARENT" }))).toEqual(["complete", "cancel"]);
    for (const classification of ["ACTIVE", "LEASE_EXPIRED_ONLINE", "POSSIBLY_COMPLETE"] as const)
      expect(ops(item({ classification }))).toEqual([]);
  });

  it("没有版本号（2.x 响应）就不给按钮，处置不能猜 expected_version", () => {
    expect(ops(item({ version: undefined }))).toEqual([]);
  });

  it("patch 带版本；取消必须写原因，只有空白也不行", () => {
    expect(reconcilePatchItem(item(), "release")).toEqual({
      taskKey: "ATM-T-0007",
      expectedVersion: 5,
      operation: "release",
    });
    expect(reconcilePatchItem(item(), "cancel", "  需求已撤销 ")).toEqual({
      taskKey: "ATM-T-0007",
      expectedVersion: 5,
      operation: "cancel",
      cancelReason: "需求已撤销",
    });
    expect(() => reconcilePatchItem(item(), "cancel", "   ")).toThrow(
      "RECONCILE_CANCEL_REASON_REQUIRED",
    );
    expect(() => reconcilePatchItem(item(), "cancel")).toThrow("RECONCILE_CANCEL_REASON_REQUIRED");
  });

  it("线索只显示有的：进度、证据", () => {
    expect(reconcileClues(item(), t)).toEqual(["进度 90%", "有证据"]);
    expect(reconcileClues(item({ reportedProgress: null, hasEvidence: false }), t)).toEqual([]);
  });

  it("列表行：点开任务与处置按钮分开，不在按钮里嵌按钮；最后进度与线索可见", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["reconciliation", "ATM"], {
      attentionCount: 2,
      items: [
        item(),
        item({
          taskKey: "ATM-T-0009",
          title: "父任务",
          classification: "LEASE_EXPIRED_ONLINE",
          lastProgress: null,
        }),
      ],
    });
    const markup = renderToStaticMarkup(
      createElement(
        QueryClientProvider,
        { client: queryClient },
        createElement(ProjectReconcile, {
          client: { projects: { reconciliation: vi.fn() }, tasks: {} } as unknown as AyanamiClient,
          projectCode: "ATM",
          openTask: vi.fn(),
        }),
      ),
    );
    expect(markup).toContain("需对账 2 项");
    expect(markup).toContain("测试全绿，差文档");
    expect(markup).toContain("进度 90% · 有证据");
    expect(markup).toContain('aria-label="处置 ATM-T-0007"');
    expect(markup).not.toContain('aria-label="处置 ATM-T-0009"');
    expect(markup).toContain("退回待办");
    expect(markup).toContain(">没人在做<");
    // 行是 article，点开任务是独立按钮：按钮里不出现按钮。
    expect(markup).not.toMatch(/<button[^>]*>(?:(?!<\/button>).)*<button/s);
  });

  it("完成被完成闸门拒绝时，原因说成人话；别的错误不接管", () => {
    const gate = {
      code: "COMPLETION_GATE_FAILED",
      details: {
        reasons: [
          { code: "CHECKLIST_INCOMPLETE", checklist_id: "c1", status: "TODO" },
          { code: "CHECKLIST_INCOMPLETE", checklist_id: "c2", status: "DOING" },
          { code: "EVIDENCE_MISSING", checklist_id: "c3" },
          { code: "CHILD_INCOMPLETE", task_key: "ATM-T-0002", status: "IN_PROGRESS" },
          {
            code: "DEPENDENCY_INCOMPLETE",
            task_key: "ATM-T-0003",
            status: "CANCELLED",
            cancelled: true,
          },
          { code: "VERIFICATION_REQUIRED" },
        ],
      },
    };
    expect(completionGateLinesZh(gate)).toEqual([
      "还有 2 条检查项没完成",
      "1 条必证检查项缺证据",
      "子任务 ATM-T-0002 还没结束",
      "前置 ATM-T-0003 已取消",
      "这个任务要求先验证",
    ]);
    expect(completionGateLinesZh({ code: "COMPLETION_GATE_FAILED", details: null })).toEqual([
      "还有完成条件没满足",
    ]);
    // peer r2 R2-1：每类只列 50 条，超出的在 truncation 里；计数用总数，带 key 的说还有几个没列。
    const many = (code: string, n: number, extra: object = {}) =>
      Array.from({ length: n }, (_, i) => ({ code, task_key: `ATM-T-${i}`, ...extra }));
    expect(
      completionGateLinesZh({
        code: "COMPLETION_GATE_FAILED",
        details: {
          reasons: [
            ...many("CHECKLIST_INCOMPLETE", 50),
            ...many("EVIDENCE_MISSING", 50),
            ...many("CHILD_INCOMPLETE", 2),
          ],
          truncated: true,
          reason_limit_per_predicate: 50,
          truncation: [
            { predicate: "checklist", total: 51, included: 50, omitted: 1 },
            { predicate: "evidence", total: 53, included: 50, omitted: 3 },
            { predicate: "children", total: 52, included: 50, omitted: 50 },
          ],
        },
      }),
    ).toEqual([
      "还有 51 条检查项没完成",
      "53 条必证检查项缺证据",
      "子任务 ATM-T-0 还没结束",
      "子任务 ATM-T-1 还没结束",
      "另有 50 个子任务还没结束，没列出",
    ]);
    expect(completionGateLinesZh({ code: "VERSION_CONFLICT", details: {} })).toBeNull();
    expect(completionGateLinesZh(new Error("网络断了"))).toBeNull();
  });
});
