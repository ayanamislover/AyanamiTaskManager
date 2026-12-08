import type { WorkItemOperation } from "@ayanami-task/protocol";

/** 任务（ADR-018 第 7 节第 2 批）。操作按钮的叫法按操作标识取，不读 `protocol` 里的 `ui.label`。 */
const operations: Record<WorkItemOperation, string> = {
  claim: "领取",
  start: "开始",
  release: "释放过期领取",
  ready: "设为就绪",
  block: "阻塞",
  wait_agent: "等待 Agent",
  wait_user: "等待用户",
  verify: "提交验收",
  complete: "完成",
  cancel: "取消",
  reopen: "重新打开",
  edit: "编辑",
};

export const tasks = {
  operations,
  /** 按当前状态换叫法的操作（待验收时「重新打开」叫「退回」）。 */
  operationsByStatus: {
    reopen: { VERIFYING: "退回" },
  },
};
