import type { Messages } from "./types.js";
import { zhCN } from "./zh-CN/index.js";

/** 目录的类型：从中文目录推出来。 */
export type Catalog = Messages<typeof zhCN>;

export { zhCN };
