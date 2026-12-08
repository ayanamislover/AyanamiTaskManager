import { describe, expect, it } from "vitest";
import { statusLabel } from "../src/ui/labels.js";

// ADR-018 第 1 节：任务状态的中文以协议层为准统一成一套，「认领」改「领取」。手机端直接读协议的映射。
describe("手机端的任务状态叫法", () => {
  it("十个状态与桌面统一后的叫法一致", () => {
    expect(
      [
        "BACKLOG",
        "READY",
        "CLAIMED",
        "IN_PROGRESS",
        "BLOCKED",
        "WAITING_USER",
        "WAITING_AGENT",
        "VERIFYING",
        "DONE",
        "CANCELLED",
      ].map(statusLabel),
    ).toEqual([
      "待整理",
      "可开始",
      "已领取",
      "进行中",
      "受阻",
      "等待用户",
      "等待其他 Agent",
      "待验收",
      "已完成",
      "已取消",
    ]);
  });

  it("认不得的值原样显示", () => {
    expect(statusLabel("SOMETHING_NEW")).toBe("SOMETHING_NEW");
  });
});
