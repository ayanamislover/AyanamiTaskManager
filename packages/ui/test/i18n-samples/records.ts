import type { records as zh } from "../../src/i18n/zh-CN/records.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `records` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  topic: [["release/1.0.16"]],
  subjectKey: [["candidate:release-v1"]],
  related: [[["ATM-R-0001"]], [["ATM-R-0001", "ATM-R-0002"]]],
};
