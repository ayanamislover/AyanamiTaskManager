import type { projects as zh } from "../../src/i18n/zh-CN/projects.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `projects` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  wizard: {
    installTo: [["Codex"]],
    installed: [["C:\\Users\\me\\.codex\\config.toml"]],
    installFailed: [["access denied"]],
    created: [["ATM"]],
  },
  trash: {
    heading: [[0], [3], [null]],
    pendingRequests: [[1], [2]],
    pendingBadge: [[2]],
    requestTitle: [["codex"]],
    requestCount: [[3]],
    approveAria: [["Alpha"]],
    rejectAria: [["Alpha"]],
    restoreAria: [["Alpha"]],
    purgeAria: [["Alpha"]],
    purgeTitle: [["Alpha"]],
    purgeLabel: [["ATM"]],
    restored: [["ATM"]],
    purged: [["ATM"]],
    approved: [["ATM", "codex"]],
    rejected: [["ATM", "codex"]],
  },
};
