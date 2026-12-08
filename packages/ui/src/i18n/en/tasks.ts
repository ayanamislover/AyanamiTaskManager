import type { Messages } from "../types.js";
import type { tasks as zh } from "../zh-CN/tasks.js";

export const tasks: Messages<typeof zh> = {
  operations: {
    claim: "Claim",
    start: "Start",
    release: "Release stale claim",
    ready: "Mark ready",
    block: "Block",
    wait_agent: "Wait on agent",
    wait_user: "Wait on user",
    verify: "Submit for review",
    complete: "Complete",
    cancel: "Cancel",
    reopen: "Reopen",
    edit: "Edit",
  },
  operationsByStatus: {
    reopen: { VERIFYING: "Send back" },
  },
};
