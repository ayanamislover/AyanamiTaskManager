import type { data as zh } from "../../src/i18n/zh-CN/data.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `data` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  backup: {
    rowTitle: [
      [true, "DAILY", "4.0"],
      [false, "MANUAL", "2.0"],
    ],
  },
  projectData: {
    export: {
      done: [["C:/Users/me/exports/ATM.aytproj"]],
    },
    packages: {
      packageSub: [["Dec 8, 14:05", "4.0"]],
      summary: [
        ["ATM", "Task manager", 1, 1],
        ["ATM", "Task manager", 12, 3],
        ["ATM", "Task manager", null, 0],
      ],
      codeTaken: [["ATM"]],
      imported: [["ATM2"]],
    },
    agentTask: {
      summary: [
        [1, 1, 1, 1],
        [2, 3, 12, 4],
      ],
      warning: [["The file has no headings."]],
    },
  },
  legacyData: {
    convert: [["9.9.9"]],
    stepInstall: [["9.9.9"]],
    stepOpen: [["9.9.9"]],
  },
  damaged: {
    listFailed: [["io: Access is denied."]],
  },
  deletedRecovery: {
    importedAs: [["ATM2"]],
    imported: [["ATM2"]],
    prompt: {
      title: [["Old project"]],
      label: [["ATM"]],
    },
    confirm: {
      message: [["Old project", "ATM2"]],
    },
  },
};
