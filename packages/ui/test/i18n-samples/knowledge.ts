import type { knowledge as zh } from "../../src/i18n/zh-CN/knowledge.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `knowledge` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  revision: [[1], [12]],
  notify: {
    copyFailed: [["Clipboard denied"]],
    revisionFailed: [["Not found"]],
  },
  notice: {
    imported: {
      overLimit: [
        [31, 30],
        [40, 30],
      ],
      kept: [[1], [30]],
    },
    revisionLoaded: [[3]],
  },
  editor: {
    editHint: [[2]],
    sourcesCount: [
      [0, 30],
      [31, 30],
    ],
    removeSourceAria: [["file · guide.md"]],
    overLimit: [[30]],
    pendingOverLimit: [
      [31, 30, "guide.md"],
      [1, 30, "guide.md"],
    ],
    pendingKept: [["guide.md"]],
  },
  detail: {
    meta: [[2, "Dec 8, 14:05"]],
    toc: [[1], [4]],
  },
};
