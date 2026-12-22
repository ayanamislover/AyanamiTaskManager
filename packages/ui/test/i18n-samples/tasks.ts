import type { tasks as zh } from "../../src/i18n/zh-CN/tasks.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `tasks` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  drawer: {
    checklistFailed: [["Evidence is required"]],
    derived: [[0], [40]],
    stages: [
      [0, 1, 0, 1],
      [1, 3, 2, 5],
    ],
    reported: [[50]],
    blocker: {
      BLOCKED: [["Waiting for the upstream API"]],
      USER: [["Which region should this ship to?"]],
      OTHER: [["Waiting for the review"]],
    },
    metrics: {
      dependencies: [[[]], [["react"]], [["react", "vitest"]]],
    },
  },
  controls: {
    sortAria: [["Status"]],
    sortCurrent: [[true], [false]],
  },
  views: {
    timeline: {
      onlySystem: [[1], [3]],
    },
    discoveredFrom: [["ATM-T-0001"]],
    discoveredFromTitle: [["ATM-T-0001"]],
    discovered: [[1], [2]],
    discoveredTitle: [[1], [2]],
    closed: {
      shown: [[3, 40]],
      remaining: [[1], [37]],
    },
  },
};
