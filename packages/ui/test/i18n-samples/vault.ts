import type { vault as zh } from "../../src/i18n/zh-CN/vault.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `vault` 命名空间每个函数条目的样例参数。 */
export const samples: SamplesOf<typeof zh> = {
  items: {
    from: [["Laptop"], ["Office PC"]],
    show: [["OPENAI_API_KEY"]],
    hide: [["OPENAI_API_KEY"]],
    copy: [["OPENAI_API_KEY"]],
    remove: [["OPENAI_API_KEY"]],
  },
  access: {
    revoke: [["ATM"]],
  },
  notify: {
    copied: [[30]],
  },
  confirmRemove: {
    message: [["OPENAI_API_KEY"]],
  },
};
