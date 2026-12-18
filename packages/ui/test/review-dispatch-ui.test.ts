import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AyanamiClient, ReviewDispatchView } from "@ayanami-task/client";
import { describe, expect, it, vi } from "vitest";
import {
  REVIEW_DISPATCH_QUERY_KEY,
  ReviewDispatchPanel,
} from "../src/features/review-dispatch-panel.js";
import { TaskReviewSection } from "../src/features/task-review.js";

const client = { getReviewDispatch: vi.fn() } as unknown as AyanamiClient;

function view(overrides: Partial<ReviewDispatchView> = {}): ReviewDispatchView {
  return {
    enabled: false,
    engine: "codex",
    model: null,
    effort: null,
    timeoutMinutes: 60,
    enabledAt: null,
    available: true,
    ...overrides,
  };
}

function render(element: ReactElement, data: Array<[readonly unknown[], unknown]> = []) {
  const queryClient = new QueryClient();
  for (const [key, value] of data) queryClient.setQueryData(key, value);
  return renderToStaticMarkup(createElement(QueryClientProvider, { client: queryClient }, element));
}

const panel = (v: ReviewDispatchView) =>
  render(createElement(ReviewDispatchPanel, { client, notify: vi.fn() }), [
    [REVIEW_DISPATCH_QUERY_KEY, v],
  ]);

describe("自动评审面板", () => {
  it("开关、评审方是否找到、四个字段都是自绘下拉或输入框，默认值写在占位与选项里", () => {
    const markup = panel(view());
    expect(markup).toContain('class="atm-panel atm-settings-review-dispatch"');
    expect(markup).toContain(">自动评审</h2>");
    expect(markup).toMatch(/aria-pressed="false"[^>]*>已关闭</u);
    expect(markup).toContain(">已找到</span>");
    for (const label of ["评审方", "时限", "模型", "推理强度"]) {
      expect(markup).toContain(`>${label}</label>`);
    }
    expect(markup).not.toContain("<select");
    expect(markup).toContain('placeholder="gpt-6.3-astra（默认）"');
    expect(markup).toContain("xhigh（默认）");
    expect(markup).toContain("60 分钟");
  });

  it("开着、评审方找不到：按钮是「已开启」，徽标是警告色的「未找到」并说明怎么办", () => {
    const markup = panel(
      view({ enabled: true, available: false, enabledAt: "2026-12-15T00:00:00Z" }),
    );
    expect(markup).toMatch(/aria-pressed="true"[^>]*>已开启</u);
    expect(markup).toContain('class="atm-badge warning">未找到</span>');
    expect(markup).toContain("找不到 Codex 命令行；安装后重启 ATM");
  });

  it("claude 评审方：模型占位跟随 Claude Code，时限不在预设里时也列出来", () => {
    const markup = panel(view({ engine: "claude", timeoutMinutes: 45 }));
    expect(markup).toContain('placeholder="跟随 Claude Code 默认"');
    expect(markup).toContain("45 分钟");
  });
});

describe("任务抽屉「复核」", () => {
  const section = (task: Parameters<typeof TaskReviewSection>[0]["task"]) =>
    render(createElement(TaskReviewSection, { task }));

  it("没复核过：什么都不画", () => {
    expect(section({})).toBe("");
    expect(section({ review: { rounds: 0 } })).toBe("");
  });

  it("被审任务：已结束的轮数与排队中", () => {
    const markup = section({
      review: { rounds: 1, dispatch: { state: "QUEUED", engine: "codex" } },
    });
    expect(markup).toContain("已复核 1 轮");
    expect(markup).not.toContain("第 1 轮");
    expect(markup).toContain('data-state="QUEUED"');
    expect(markup).toContain(">排队中</span>");
    expect(markup).toContain("Codex");
  });

  it("派单失败：红色原因，下面是怎么办", () => {
    const markup = section({
      reviewRequest: {
        key: "ATM-RR-0001",
        dispatch: {
          state: "FAILED",
          reason: "NO_VERDICT",
          message: "报告第一行没有结论",
          fix: "可以新建 REVIEW 任务重新发起复核",
        },
      },
    });
    expect(markup).toContain('class="atm-badge danger" data-state="FAILED">派单失败</span>');
    expect(markup).toContain(
      'class="atm-inline-error" title="NO_VERDICT">报告第一行没有结论</div>',
    );
    expect(markup).toContain("可以新建 REVIEW 任务重新发起复核");
  });

  it("派单失败后人工接手提交了：以提交为准，不再显示失败", () => {
    const markup = section({
      reviewRequest: {
        round: 1,
        submission: { verdict: "APPROVED" },
        dispatch: { state: "FAILED", message: "报告第一行没有结论", fix: "可以新建 REVIEW 任务" },
      },
    });
    expect(markup).toContain('data-state="SUCCEEDED"');
    expect(markup).toContain("APPROVED");
    expect(markup).not.toContain("报告第一行没有结论");
    expect(markup).not.toContain("可以新建 REVIEW 任务");
  });

  it("派单器代交的带跟进通过：显示完整结论，不被提交列的 APPROVED 盖掉（真实数据形状）", () => {
    const markup = section({
      reviewRequest: {
        round: 1,
        submission: { verdict: "APPROVED" },
        dispatch: { state: "SUCCEEDED", engine: "codex", verdict: "APPROVED_WITH_FOLLOWUPS" },
      },
    });
    expect(markup).toContain("APPROVED_WITH_FOLLOWUPS");
    expect(markup).toContain("Codex");
  });

  it("人工接手提交带跟进的通过：显示完整结论（peer R3-3）", () => {
    const markup = section({
      reviewRequest: {
        submission: { verdict: "APPROVED", withFollowups: true },
        dispatch: { state: "FAILED", engine: "codex", message: "x" },
      },
    });
    expect(markup).toContain("APPROVED_WITH_FOLLOWUPS");
  });

  it("人工接手提交：不挂评审方的名字", () => {
    const markup = section({
      reviewRequest: {
        submission: { verdict: "APPROVED" },
        dispatch: { state: "FAILED", engine: "codex", message: "x" },
      },
    });
    expect(markup).not.toContain("Codex");
  });

  it("已提交：成功色与结论；成功时不显示怎么办", () => {
    const markup = section({
      reviewRequest: {
        round: 2,
        dispatch: { state: "SUCCEEDED", verdict: "APPROVED_WITH_FOLLOWUPS", fix: "不该出现" },
      },
    });
    expect(markup).toContain("第 2 轮");
    expect(markup).toContain('class="atm-badge success"');
    expect(markup).toContain("APPROVED_WITH_FOLLOWUPS");
    expect(markup).not.toContain("不该出现");
  });
});
