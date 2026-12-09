import type { mobileSync as zh } from "../../src/i18n/zh-CN/mobile-sync.js";
import type { SamplesOf } from "../../src/i18n/types.js";

/** `mobileSync` 命名空间每个函数条目的样例参数（带分支的给出覆盖每个分支的多组）。归该命名空间的批次维护。 */
export const samples: SamplesOf<typeof zh> = {
  syncError: [
    ["The relay rejected the token.", false],
    ["io: connection reset", true],
  ],
  relative: {
    minutes: [[1], [5]],
    hours: [[1], [3]],
  },
  relayTest: {
    failed: [["The relay didn't respond"]],
    latency: [["42 ms"]],
  },
  devices: {
    row: [["Android phone", "Just now"]],
  },
  pairing: {
    failed: [["Couldn't reach the ATM service."]],
    countdown: [["1:59"]],
  },
  copyFailed: [["Access denied"]],
};
