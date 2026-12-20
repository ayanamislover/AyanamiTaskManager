import type { vault as zh } from "../../src/i18n/zh-CN/vault.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `vault` 命名空间每个函数条目的样例参数。 */
export const samples: SamplesOf<typeof zh> = {
  groups: {
    rename: [["Servers"]],
    dissolve: [["Servers"]],
    dissolveText: [[1], [12]],
  },
  items: {
    selected: [[1], [12]],
    from: [["Laptop"], ["Office PC"]],
    show: [["OPENAI_API_KEY"]],
    hide: [["OPENAI_API_KEY"]],
    copy: [["OPENAI_API_KEY"]],
    edit: [["OPENAI_API_KEY"]],
    remove: [["OPENAI_API_KEY"]],
  },
  access: {
    toggle: [["Website"]],
    change: [["Website"]],
    scope: [
      [{ scope: "ALL", itemIds: [], groups: [] }],
      [{ scope: "SELECTED", itemIds: ["a", "b"], groups: [] }],
      [{ scope: "SELECTED", itemIds: [], groups: ["g"] }],
      [{ scope: "SELECTED", itemIds: ["a"], groups: ["g", "h"] }],
    ],
  },
  scope: {
    title: [["Website"]],
    allText: [[1], [58]],
    wholeGroup: [["Servers"]],
  },
  notify: {
    moved: [["Servers"]],
    copied: [[30]],
  },
  confirmRemove: {
    message: [["OPENAI_API_KEY"]],
  },
};
