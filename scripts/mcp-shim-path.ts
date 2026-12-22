import { existsSync } from "node:fs";
import { basename, dirname, join } from "node:path";

/** 原生 stdio shim，随版本目录的 resources 一起发布（apps/desktop/native/mcp-shim）。 */
export const MCP_SHIM_FILENAME = "atm-mcp.exe";

/** 数据根下这个目录链接始终指向当前版本的安装目录，名字永远不变。 */
export const MCP_RUNTIME_LINK = "current";

export type McpProfile = "core" | "memory" | "actions";

/**
 * Agent 配置该写的那个 shim（native/agents/src/env.rs 的同一条规则）：安装态走数据根下的 `current` 链接，
 * 路径不随版本换名；便携版没有链接，就是宿主旁边 resources 里那一份。
 * shim 不在就报错：3.x 的包必须带它，烟测里没有别的入口可以回落。
 */
export function mcpShimPath(input: { execPath: string; dataDir: string }): string {
  const linked = join(input.dataDir, MCP_RUNTIME_LINK, basename(input.execPath));
  const host = existsSync(linked) ? linked : input.execPath;
  const shim = join(dirname(host), "resources", MCP_SHIM_FILENAME);
  if (!existsSync(shim)) throw new Error(`MCP_SHIM_MISSING: ${shim}`);
  return shim;
}
