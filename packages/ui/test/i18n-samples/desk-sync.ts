import type { deskSync as zh } from "../../src/i18n/zh-CN/desk-sync.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `deskSync` 命名空间每个函数条目的样例参数。 */
export const samples: SamplesOf<typeof zh> = {
  host: { otherAddresses: [["192.168.1.20"]] },
  link: { lan: [["mac-mini.local"]] },
  delivery: {
    delivered: [["Mac mini"]],
    sending: [
      ["Mac mini", 1],
      ["Mac mini", 3],
    ],
    waiting: [
      ["Mac mini", 1],
      ["Mac mini", 3],
    ],
    away: [["Mac mini"]],
    uploading: [[1], [3]],
  },
  site: [[1], [2]],
  result: {
    ok: [
      [0, 0],
      [3, 12],
    ],
  },
  notWritten: [[3]],
  roundFailed: [["The relay didn't respond."]],
  cloudNearFull: [[80], [99]],
  projects: {
    vaultState: [[0], [12]],
  },
  pairing: {
    countdown: [["1:59"]],
  },
  copyFailed: [["Access denied"]],
};
