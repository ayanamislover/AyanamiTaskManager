import { describe, expect, it } from "vitest";
import { WorkItemOperations } from "@ayanami-task/protocol";
import { catalogs, i18nFor, type Lang } from "../src/i18n/index.js";
import { workItemUiActions } from "../src/task-actions.js";

const operations = (
  status: Parameters<typeof workItemUiActions>[0]["status"],
  stale = false,
  lang: Lang = "zh-CN",
) =>
  workItemUiActions(
    { status, actor: "USER", claimOwner: "agent", claimStale: stale },
    i18nFor(lang),
  ).map(({ operation, label }) => [operation, label]);

describe("canonical WorkItem UI actions", () => {
  // 按钮文字来自目录 `tasks.operations` / `tasks.operationsByStatus`（ADR-018 第 1 节），
  // 不读 protocol 的 `ui.label`；中文结果与迁移前逐条相同。
  it("projects status-specific labels and availability from the registry", () => {
    expect(operations("BACKLOG")).toEqual([
      ["start", "开始"],
      ["cancel", "取消"],
    ]);
    expect(operations("IN_PROGRESS")).toEqual([
      ["block", "阻塞"],
      ["wait_agent", "等待 Agent"],
      ["wait_user", "等待用户"],
      ["verify", "提交验收"],
      ["cancel", "取消"],
    ]);
    expect(operations("VERIFYING")).toEqual([
      ["complete", "完成"],
      ["reopen", "退回"],
    ]);
  });

  it("only exposes release for a stale claim and keeps terminal reopen available", () => {
    expect(operations("CLAIMED")).toEqual([["cancel", "取消"]]);
    expect(operations("CLAIMED", true)).toEqual([
      ["release", "释放过期领取"],
      ["cancel", "取消"],
    ]);
    expect(operations("DONE")).toEqual([["reopen", "重新打开"]]);
  });

  it("takes the same buttons from the English catalog", () => {
    expect(operations("BACKLOG", false, "en")).toEqual([
      ["start", "Start"],
      ["cancel", "Cancel"],
    ]);
    expect(operations("IN_PROGRESS", false, "en")).toEqual([
      ["block", "Block"],
      ["wait_agent", "Wait on agent"],
      ["wait_user", "Wait on user"],
      ["verify", "Submit for review"],
      ["cancel", "Cancel"],
    ]);
    expect(operations("VERIFYING", false, "en")).toEqual([
      ["complete", "Complete"],
      ["reopen", "Send back"],
    ]);
    expect(operations("CLAIMED", true, "en")).toEqual([
      ["release", "Release stale claim"],
      ["cancel", "Cancel"],
    ]);
    expect(operations("DONE", false, "en")).toEqual([["reopen", "Reopen"]]);
  });

  it("labels every registry operation from the catalog in both languages", () => {
    for (const lang of ["zh-CN", "en"] as const) {
      const labels = catalogs[lang].tasks.operations as Record<string, string>;
      for (const operation of Object.keys(WorkItemOperations)) {
        expect(labels[operation], `${lang} ${operation}`).toBeTruthy();
      }
    }
  });

  it("uses explicit actor/claim-owner context for claim-owner operations", () => {
    const foreign = workItemUiActions({
      status: "CLAIMED",
      actor: "agent-b",
      claimOwner: "agent-a",
      claimStale: false,
    });
    expect(foreign.some(({ operation }) => operation === "release")).toBe(false);
  });
});
