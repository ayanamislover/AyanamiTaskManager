import type { errors as zh } from "../../src/i18n/zh-CN/errors.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `errors` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
/** `errors.code`（按码的英文提示）由 T-1236 填写并补样例；中文目录里它为空，这里先不计。 */
export const samples: SamplesOf<Omit<typeof zh, "code">> = {
  generic: [["STORE_BUSY"]],
  invalidField: [["items[0].title"]],
};
