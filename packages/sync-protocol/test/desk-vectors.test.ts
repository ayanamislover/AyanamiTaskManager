import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

// 机器空间的向量由 Node 独立生成（不经过 Rust）；Rust 的 tests/desk_vectors.rs 核对实现与它们一致。
// 这里守着另一头：已提交的向量文件必须与生成器的输出逐字节相同，生成过程可复现。
const here = dirname(fileURLToPath(import.meta.url));
const generator = join(
  here,
  "../../../apps/desktop/native/sync-protocol/tests/vectors/desk/gen.mjs",
);

describe("desk sync vectors", () => {
  it("match a fresh run of the Node generator", () => {
    const run = spawnSync(process.execPath, [generator], { encoding: "utf8" });
    expect(run.stderr).toBe("");
    expect(run.status).toBe(0);
  }, 60_000);
});
