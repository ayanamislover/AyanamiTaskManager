import type { vault as zh } from "../../src/i18n/zh-CN/vault.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `vault` 命名空间每个函数条目的样例参数。 */
export const samples: SamplesOf<typeof zh> = {
  items: {
    from: [["Laptop"], ["Office PC"]],
    remove: [["OPENAI_API_KEY"]],
  },
  confirmRemove: {
    message: [["OPENAI_API_KEY"]],
  },
};
