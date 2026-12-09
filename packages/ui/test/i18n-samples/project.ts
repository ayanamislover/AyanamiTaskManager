import type { project as zh } from "../../src/i18n/zh-CN/project.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `project` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  page: {
    description: [["ATM"]],
    agentRuleWithCode: [["Call atm_begin first.", "ATM"]],
  },
  summary: {
    lastActivity: [["Dec 8, 14:05"]],
    lastUpdate: [["Dec 8, 14:05"]],
    agents: {
      online: [["2"], ["—"]],
      claimed: [["3"], ["3+"]],
    },
    next: {
      ready: [["1"], ["4"]],
    },
  },
  strip: {
    summary: [
      [
        [
          ["Done", 5],
          ["Ready", 2],
        ],
      ],
    ],
  },
  diagnostics: {
    toggle: [[true], [false]],
  },
  metrics: {
    toggle: [[true], [false]],
    loc: [["1,234"]],
    head: [["0123456789", "Dec 8, 14:05"]],
  },
};
