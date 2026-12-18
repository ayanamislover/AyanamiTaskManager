import type { reviewDispatch as zh } from "../../src/i18n/zh-CN/review-dispatch.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `reviewDispatch` 命名空间每个函数条目的样例参数。 */
export const samples: SamplesOf<typeof zh> = {
  notFoundDetail: [["Codex"]],
  minutes: [[60]],
  drawer: {
    round: [[2]],
    done: [[1], [3]],
  },
};
