import type { errors as zh } from "../../src/i18n/zh-CN/errors.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `errors` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
/** `errors.code`（按码的英文提示）中文目录里为空，不在这张表里；按码的样例见 `error-catalog-check.ts`。 */
export const samples: SamplesOf<Omit<typeof zh, "code">> = {
  generic: [["STORE_BUSY"]],
  invalidField: [["items[0].title"]],
};
