import type { settings as zh } from "../../src/i18n/zh-CN/settings.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `settings` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  service: {
    failedProjects: [[1], [3]],
    sqliteFeatures: [["true", "true", "false"]],
  },
  integrations: {
    memoryFailed: [["MEMORY_PROFILE_FAILED"]],
    memorySynced: [[1], [2]],
    previewReady: [["Codex"]],
    changed: [
      ["Codex", true],
      ["Codex", false],
    ],
    previewTitle: [["Claude Desktop"]],
  },
  update: {
    line: [
      ["Up to date", "Dec 8, 14:05", null],
      ["Failed", "Dec 8, 14:05", "Try again."],
    ],
    messages: {
      CHECK_FAILED: [[]],
      DOWNLOAD_FAILED: [[]],
      VERIFY_FAILED: [["3.3.0"], [null]],
      INSTALL_FAILED: [[]],
      UPDATE_SOURCE_MISSING: [[]],
      UPDATE_SOURCE_CONSUMED: [[]],
      UPDATE_RUNNER_MISSING: [[]],
      UPDATE_UNSUPPORTED: [[]],
      CHECKING: [[]],
      UPDATE_AVAILABLE: [["3.3.0"], [null]],
      UP_TO_DATE: [[]],
      UPDATE_READY: [["3.3.0"], [null]],
      INSTALLING: [["3.3.0"], [null]],
      UPDATE_INSTALLED: [["3.3.0"], [null]],
    },
    unknown: [["NEW_CODE"]],
  },
  mcp: {
    copied: [["stdio config"]],
  },
};
