import type { agents as zh } from "../../src/i18n/zh-CN/agents.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `agents` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  conflict: [
    [2, true, "…\\work\\atm"],
    [3, false, "main"],
    [1, false, "main"],
  ],
  agentCount: [[1], [2]],
  sessionCount: [[1], [5]],
  recentActivity: [["Dec 8, 14:05"]],
  history: {
    stats: [[1], [339]],
  },
  integration: {
    sharedWith: [["Claude Desktop"]],
    clientMissing: [["Grok Build"]],
    repairFailed: [["Something went wrong (UNKNOWN)."]],
  },
  bridge: {
    loadFailed: [["Something went wrong (UNKNOWN)."]],
    connectionCount: [[1], [2]],
    clientProcessCount: [[1], [2]],
    ownerPid: [[101]],
    bridgePid: [[4101]],
    sampledAt: [["Aug 27, 2026, 03:02:03"]],
  },
};
