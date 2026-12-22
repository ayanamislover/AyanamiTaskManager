import { readdirSync, readFileSync } from "node:fs";
import { join, posix, relative } from "node:path";
import { describe, expect, it } from "vitest";

// 2.x 的 TS 实现（daemon、MCP、SQLite 仓储、CLI……）不进包，只跑它自己的用例；脚本与 e2e 起的、读的
// 都得是 3.x。发版关口 packaged-smoke 曾经 import 2.x 的源码，旧包一删它在 import 阶段就断；
// 起旧 daemon 的脚本更糟，照样能跑，测的却是一个不发布的程序。

const root = process.cwd();

const legacyPackages =
  "agent-config|agent-dispatch|application|cli|domain|engineering-metrics|mcp|storage-sqlite|sync";

const patterns: Array<[string, RegExp]> = [
  ["2.x daemon", /apps\/daemon\b/gu],
  ["2.x 的包", new RegExp(`packages/(?:${legacyPackages})(?![\\w-])`, "gu")],
  ["2.x 的包名", new RegExp(`@ayanami-task/(?:daemon|${legacyPackages})(?![\\w-])`, "gu")],
  [
    "桌面侧的 2.x core",
    /apps\/desktop\/src\/(?!agent-documentation-manifest\b|agent-guide-stamp\b)[\w-]+/gu,
  ],
  ["2.x core 的打包产物", /\bdist\/core\b/gu],
  ["better-sqlite3（用 node:sqlite）", /\bbetter-sqlite3\b/gu],
];

/** 只是把 2.x 的路径列成清单、并不依赖它的两个文件；2.x 删掉时跟着清掉。 */
const listsLegacyPaths = ["scripts/release-fingerprint.ts", "scripts/version-sites.ts"];

export function legacyReferences(files: Record<string, string>): string[] {
  const hits: string[] = [];
  for (const [file, source] of Object.entries(files)) {
    // 反斜杠与 join("apps", "daemon", …) 都归一成 a/b；相对 import 换成仓库路径再比。
    const text = source
      .replaceAll("\\\\", "/")
      .replaceAll("\\", "/")
      .replace(/["']\s*,\s*["']/gu, "/")
      .replace(
        /(["'])(\.{1,2}\/[^"'\s]+)\1/gu,
        (_match, quote: string, path: string) =>
          `${quote}${posix.join(posix.dirname(file), path)}${quote}`,
      );
    for (const [label, pattern] of patterns)
      for (const match of text.matchAll(pattern)) hits.push(`${file} ${label}: ${match[0]}`);
  }
  return hits;
}

function sources(): Record<string, string> {
  const files: Record<string, string> = {
    "playwright.config.ts": readFileSync(join(root, "playwright.config.ts"), "utf8"),
  };
  const walk = (directory: string) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = join(directory, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (/\.(?:ts|mjs|cjs|js|ps1)$/u.test(entry.name))
        files[relative(root, path).replaceAll("\\", "/")] = readFileSync(path, "utf8");
    }
  };
  walk(join(root, "scripts"));
  walk(join(root, "apps", "desktop", "e2e"));
  return files;
}

describe("脚本与 e2e 不依赖 2.x", () => {
  it("匹配器认得出每一种把 2.x 带回来的写法（阳性对照）", () => {
    const back = "\\";
    const violations: Record<string, string> = {
      "scripts/a.ts": 'import { mcpLaunch } from "../apps/desktop/src/mcp-launch.js";',
      "scripts/b.ts": 'import { AyanamiTaskService } from "../packages/application/src/index.js";',
      "scripts/c.ts": 'launch(["node_modules/tsx/dist/cli.mjs", "apps/daemon/src/main.ts"]);',
      "scripts/d.ts": 'const cli = join(root, "packages", "cli", "src", "bin.ts");',
      "scripts/e.ts": 'import { buildAyanamiServer } from "@ayanami-task/daemon";',
      "scripts/f.ts": 'const core = resolve(root, "apps/desktop/dist/core");',
      "scripts/g.ps1": `Start-Process node -ArgumentList "apps${back}daemon${back}src${back}main.ts"`,
      "apps/desktop/e2e/h.spec.ts": 'import Database from "better-sqlite3";',
      "apps/desktop/e2e/i.spec.ts": 'import { startCore } from "../src/core-main.js";',
      "apps/desktop/e2e/j.spec.ts": 'import { sync } from "../../../packages/sync/src/index.js";',
    };
    for (const [file, source] of Object.entries(violations))
      expect(legacyReferences({ [file]: source }), file).toHaveLength(1);
    // 现役的几个包与桌面侧留下的两个文件不算。
    expect(
      legacyReferences({
        "scripts/k.ts": [
          'import { buildAgentDocumentationManifest } from "../apps/desktop/src/agent-documentation-manifest.js";',
          'import { stampAgentGuide } from "../apps/desktop/src/agent-guide-stamp.js";',
          'import { decode } from "../packages/sync-protocol/src/index.js";',
          'import { AyanamiClient } from "../packages/client/src/index.js";',
          'import { DatabaseSync } from "node:sqlite";',
          'const renderer = join(root, "apps", "desktop", "dist", "renderer");',
        ].join("\n"),
        "apps/desktop/e2e/l.spec.ts":
          'import { startRelay } from "../../relay/src/server.js"; import { DatabaseSync } from "node:sqlite";',
      }),
    ).toEqual([]);
  });

  it("scripts/ 与 e2e 里没有任何 2.x 引用", () => {
    const files = sources();
    // 扫描面不能是空的，否则永远是绿的。
    expect(Object.keys(files).length).toBeGreaterThan(70);
    for (const expected of [
      "scripts/packaged-smoke.ts",
      "scripts/render-readme-screenshot.ts",
      "apps/desktop/e2e/desk-settings.spec.ts",
    ])
      expect(Object.keys(files)).toContain(expected);
    const offenders = Object.fromEntries(
      Object.entries(files).filter(([file]) => !listsLegacyPaths.includes(file)),
    );
    expect(legacyReferences(offenders)).toEqual([]);
    // 例外不许留过期的：那两个文件不再点名 2.x 时，这里要跟着删。
    for (const file of listsLegacyPaths)
      expect(legacyReferences({ [file]: files[file] ?? "" }), file).not.toEqual([]);
  });
});
