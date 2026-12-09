import type { shell as zh } from "../../src/i18n/zh-CN/shell.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `shell` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  service: { unreadable: [["connection refused"]] },
  copied: [["Backup path"]],
  recordSourceFailed: [["not found"]],
};
