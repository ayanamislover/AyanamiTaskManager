import type { reconcile as zh } from "../../src/i18n/zh-CN/reconcile.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `reconcile` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  toggle: [[true], [false]],
  attention: [[1], [3]],
  age: {
    minutes: [[1], [5]],
    hours: [[1], [2]],
    days: [[1], [3]],
  },
  lasted: [["3 days"]],
  clues: {
    progress: [[90]],
  },
  session: [["Codex", "ONLINE"]],
  evidencePaths: [[["docs/a.md"]], [["docs/a.md", "docs/b.md"]]],
  actionsAria: [["ATM-T-0007"]],
  cancelPrompt: {
    title: [["ATM-T-0007"]],
  },
  gate: {
    title: [["ATM-T-0007"]],
    checklist: [[1], [2]],
    evidence: [[1], [3]],
    child: [["ATM-T-0002"]],
    blocker: [["ATM-T-0004"]],
    dependency: [
      ["ATM-T-0003", true],
      ["ATM-T-0003", false],
    ],
    omitted: {
      children: [[1], [50]],
      blockers: [[1], [2]],
      dependencies: [[1], [2]],
    },
  },
};
