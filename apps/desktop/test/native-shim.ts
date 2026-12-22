import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { releaseRustEnv } from "../../../scripts/rust-build-env.js";

export const SHIM_CRATE = join(process.cwd(), "apps", "desktop", "native", "mcp-shim");
const RELEASE = join(SHIM_CRATE, "target", "release");
export const SHIM_EXE = join(RELEASE, "atm-mcp.exe");

let built = false;

/**
 * Builds the shim from the working tree.
 *
 * Deliberately a hard failure, never a skip: a check that quietly skips when cargo is
 * missing would stay green without having looked at a binary.
 * Cargo is incremental, so this is about a second once the tree is built.
 */
export function ensureNativeShim(): string {
  if (built) return SHIM_EXE;
  const result = spawnSync("cargo", ["build", "--release", "--locked", "--bins"], {
    cwd: SHIM_CRATE,
    // 和打包同一份 flag：否则测试和打包轮流把 target\release 整棵重编。
    env: releaseRustEnv(process.cwd()),
    encoding: "utf8",
    windowsHide: true,
  });
  if (result.error || result.status !== 0)
    throw new Error(
      `NATIVE_SHIM_BUILD_FAILED: cargo build in ${SHIM_CRATE} exited ${result.status}\n` +
        `${result.error?.message ?? ""}${result.stderr ?? ""}`,
    );
  if (!existsSync(SHIM_EXE)) throw new Error(`NATIVE_SHIM_ARTIFACT_MISSING: ${SHIM_EXE}`);
  built = true;
  return SHIM_EXE;
}
