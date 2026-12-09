import type { dispatch as zh } from "../../src/i18n/zh-CN/dispatch.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `dispatch` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  claude: {
    found: [["2.1.93"], [null]],
    loggedIn: [["C:/Users/me/claude.exe", "claude.ai"]],
  },
  modeNote: [["Plan only", "Reads code without changing files."]],
  concurrency: [
    [1, true],
    [2, false],
  ],
  runs: {
    from: [["phone", "Started Dec 8, 14:05"]],
    started: [["Dec 8, 14:05"]],
    submitted: [["Dec 8, 14:05"]],
    ended: [["Started Dec 8, 14:05", "Dec 8, 14:35"]],
    copySessionAria: [["ATM-T-1"]],
    sessionCopied: [["claude -r 0f5e7c1a"]],
    confirmCancel: {
      message: [["ATM-T-1"]],
    },
  },
  ledger: {
    lost: [
      ["Dec 8, 14:05", "Dec 17, 14:05"],
      ["Dec 8, 14:05", null],
    ],
  },
  task: {
    badge: [["Running"]],
    handedOff: [["ATM-T-1"]],
  },
};
