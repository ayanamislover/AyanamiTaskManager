import type { data as zh } from "../../src/i18n/zh-CN/data.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `data` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  knowledgeBackup: {
    rowTitle: [
      [true, "DAILY", "4.0"],
      [false, "MANUAL", "2.0"],
    ],
    legacy: {
      rowTitle: [["KNOWLEDGE_DAILY", "2.0"]],
      confirmMessage: [
        [1, 1],
        [3, 2],
      ],
      merged: [[2, 1]],
    },
  },
};
