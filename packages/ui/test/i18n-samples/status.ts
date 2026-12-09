import type { status as zh } from "../../src/i18n/zh-CN/status.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `status` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  waitingOnOther: [["Codex"]],
  phaseWithWaiting: [["In progress", "Waiting on you"]],
};
