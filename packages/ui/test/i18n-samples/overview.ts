import type { overview as zh } from "../../src/i18n/zh-CN/overview.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `overview` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  stats: { sequence: [[42]] },
  attention: {
    overdue: [
      ["ATM", 1],
      ["ATM", 3],
    ],
    staleClaims: [
      ["ATM", 1],
      ["ATM", 2],
    ],
    unowned: [
      ["ATM", 1],
      ["ATM", 2],
    ],
    migrationFailed: [["ATM"]],
    restoreRequest: [["codex", "ATM"]],
  },
  quick: { completeAria: [["Write notes"]] },
  projects: {
    active: [[3]],
    blocked: [[0]],
    waiting: [[2]],
    agents: [[1]],
    lastActivity: [["Dec 8, 14:05"]],
  },
  inbox: {
    headline: [
      [0, 0],
      [0, 1],
      [1, 2],
      [3, 0],
    ],
  },
  shelf: {
    back: [["Jan 2"]],
    pickTask: [["ATM-T-1", "Ship it"]],
    selectAll: [[1], [12]],
    selected: [[1], [12]],
    completeConfirm: { title: [[1], [12]] },
    cancelPrompt: { title: [[1], [12]] },
    done: [[1], [12]],
    failed: [[1], [12]],
  },
  quickPage: {
    updated: [["Dec 8, 14:05"]],
    promoted: [["ATM"]],
  },
};
