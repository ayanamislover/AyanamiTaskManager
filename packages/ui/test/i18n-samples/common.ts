import type { common as zh } from "../../src/i18n/zh-CN/common.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `common` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  openTaskAria: [["ATM-T-1", "Write notes"]],
  copyFailed: [["The clipboard is busy"]],
  incomplete: {
    title: [
      [true, "projects"],
      [false, "projects"],
    ],
    text: [
      ["2 items", true, false],
      ["2 items", false, true],
      ["2 items", false, false],
    ],
  },
  cursor: {
    loadedFailed: [[1], [2]],
    loadedLoading: [[1], [2]],
    loadedMore: [[1], [2]],
    loadedAll: [[1], [2]],
    matchedFailed: [[1], [2]],
    matchedLoading: [[1], [2]],
    matchedMore: [[1], [2]],
    matchedAll: [[1], [2]],
  },
  sidebarHint: [
    ["Alpha", false],
    ["A very long ASCII project name", true],
  ],
};
