import { describe, expect, it } from "vitest";
import { phaseBadgeLabel, taskProgressPresentation } from "../src/task-progress.js";

describe("taskProgressPresentation", () => {
  it("同时解释派生进度、报告进度、分母和阻塞原因", () => {
    expect(
      taskProgressPresentation({
        status: "BLOCKED",
        phase: "VERIFYING",
        waitingOn: "AGENT",
        waitingFor: "等待 REVIEW-T-0002",
        blockedReason: "候选哈希未确认",
        progress: 40,
        reportedProgress: 90,
        progressSource: "CHECKLIST",
        checklist: [
          { title: "构建", status: "DONE", weight: 2 },
          { title: "复核", status: "DOING", weight: 3 },
        ],
      }),
    ).toEqual({
      phase: "VERIFYING",
      waitingOn: "AGENT",
      phaseLabel: "待验收 · 等待 Agent",
      computed: 40,
      reported: 90,
      source: "CHECKLIST",
      doneWeight: 2,
      totalWeight: 5,
      doneStages: 1,
      totalStages: 2,
      blocker: { text: "候选哈希未确认", kind: "BLOCKED" },
    });
  });

  it("为旧 WAITING 状态提供明确的兼容推断", () => {
    expect(
      taskProgressPresentation({
        status: "WAITING_USER",
        progress: 10,
        progressSource: "REPORTED",
        checklist: [],
      }),
    ).toMatchObject({
      phase: "IN_PROGRESS",
      waitingOn: "USER",
      phaseLabel: "进行中 · 等待用户",
      totalWeight: 0,
      totalStages: 0,
    });
  });

  it("阶段和状态一致时不重复放阶段徽标；阶段不同或在等人时才放", () => {
    const badge = (task: Record<string, unknown>) =>
      phaseBadgeLabel(taskProgressPresentation(task), String(task.status));
    expect(badge({ status: "IN_PROGRESS", phase: "IN_PROGRESS" })).toBeNull();
    expect(badge({ status: "IN_PROGRESS" })).toBeNull();
    expect(badge({ status: "IN_PROGRESS", phase: "VERIFYING" })).toBe("待验收");
    expect(badge({ status: "IN_PROGRESS", phase: "IN_PROGRESS", waitingOn: "USER" })).toBe(
      "进行中 · 等待用户",
    );
    // 状态本身就是「等待用户」：再放一个「进行中 · 等待用户」是重复。
    expect(badge({ status: "WAITING_USER" })).toBeNull();
    expect(badge({ status: "WAITING_USER", phase: "VERIFYING" })).toBe("待验收 · 等待用户");
  });
});
