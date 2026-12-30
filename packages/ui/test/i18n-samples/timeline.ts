import type { timeline as zh } from "../../src/i18n/zh-CN/timeline.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `timeline` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  global: {
    onlySystem: [[1], [3]],
  },
  sentence: {
    label: [
      ["ATM-T-1", "Split the list"],
      ["ATM-T-1", null],
      [null, "Split the list"],
    ],
    undone: [["Created task ATM-T-1"]],
    work: {
      created: [
        ["ATM-T-1", "Ready"],
        ["ATM-T-1", null],
      ],
      progressed: [
        ["ATM-T-1", 40, 50, "half done"],
        ["ATM-T-1", null, 50, null],
        ["ATM-T-1", null, null, "notes"],
      ],
      completed: [["ATM-T-1"]],
      started: [["ATM-T-1"]],
      claimed: [["ATM-T-1"]],
      released: [["ATM-T-1"]],
      verificationRequested: [["ATM-T-1"]],
      replied: [
        ["ATM-T-1", "use option two"],
        ["ATM-T-1", null],
      ],
      assigned: [["ATM-T-1", "mac-mini"]],
      unassigned: [["ATM-T-1"]],
      shelved: [
        ["ATM-T-1", null],
        ["ATM-T-1", "2027-01-02"],
      ],
      due: [["ATM-T-1"]],
      dueMany: [[2], [12]],
      autoShelved: [[1], [12]],
      unshelved: [["ATM-T-1"]],
      waiting: [
        ["ATM-T-1", "waiting on API"],
        ["ATM-T-1", null],
      ],
      cancelled: [["ATM-T-1"]],
      reopened: [["ATM-T-1"]],
      moved: [["ATM-T-1"]],
      readied: [["ATM-T-1"]],
      relations: [
        ["ATM-T-1", ["depends on ATM-T-2", "source cleared"]],
        ["ATM-T-1", []],
      ],
      dependsOn: [[["ATM-T-2", "ATM-T-3"]], [[]]],
      discoveredFrom: [["ATM-T-9"], [null]],
      other: [
        ["ATM-T-1", "edit", "In progress", "renamed"],
        ["ATM-T-1", null, null, null],
      ],
    },
    record: [
      [true, "ATM-D-1", "Use SQLite", "simpler"],
      [false, "ATM-F-2", null, null],
      [false, null, "Port 9999", null],
    ],
    projectUpdate: [["On schedule"], [null]],
    checklist: [
      ["ATM-T-1", "done"],
      [null, null],
    ],
    checklistBatch: [
      ["ATM-T-1", 1],
      ["ATM-T-1", 3],
      [null, null],
    ],
    agentJoined: [
      ["codex", "Reviewer"],
      ["codex", null],
    ],
    agentLeft: [
      ["codex", "review done"],
      ["codex", null],
    ],
    gitContext: [
      ["claude", "main", "01234567", true],
      ["claude", null, null, false],
      ["claude", null, null, null],
    ],
    backup: [
      ["PROJECT", "scheduled", "IO_ERROR"],
      [null, null, null],
    ],
    objective: [["Ship 3.3"], [null]],
    milestone: [["Beta"], [null]],
    other: [
      ["Project created", "ATM"],
      ["Project changed", null],
    ],
  },
};
