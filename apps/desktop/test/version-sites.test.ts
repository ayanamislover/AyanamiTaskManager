import { mkdtempSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  assertReleaseChecklistIsDynamic as assertDynamicChecklistContent,
  releaseChecklistViolations,
} from "../../../scripts/release-checklist-contract.js";
import {
  assertReleaseChecklistIsDynamic,
  bumpVersion,
  findVersionLeftovers,
  isVersionSiteLine,
  VERSIONED_FILES,
} from "../../../scripts/version-sites.js";

const root = process.cwd();
const currentVersion = JSON.parse(readFileSync(join(root, "package.json"), "utf8"))
  .version as string;

describe("版本号站点清单", () => {
  it("清单里每个文件都确实含有当前版本号", () => {
    // 版本只有 package.json 一个来源（外加用户指南里写给人看的那一处）。
    expect([...VERSIONED_FILES]).toEqual(["package.json", "docs/user-guide.md"]);
    expect(currentVersion).toMatch(/^\d+\.\d+\.\d+$/u);
    const missing = VERSIONED_FILES.filter(
      (file) => !readFileSync(join(root, file), "utf8").includes(currentVersion),
    );
    expect(missing).toEqual([]);
  });

  // 升版把用户指南里的当前版本号整篇替换：写死的别的版本号写进来会被改错。
  it("用户指南里只有「当前版本」那一处版本号", () => {
    const guide = readFileSync(join(root, "docs/user-guide.md"), "utf8");
    expect(guide.split(currentVersion)).toHaveLength(2);
    expect(guide).toContain(`（当前版本 ${currentVersion}）`);
  });

  // 原生 exe 的版本从 package.json 来：build-support（宿主、启动器、setup、CLI）与 shim 的 build.rs 都读它。
  it("原生版本来源是 package.json", () => {
    for (const file of [
      "apps/desktop/native/build-support/src/lib.rs",
      "apps/desktop/native/mcp-shim/build.rs",
    ]) {
      const source = readFileSync(join(root, file), "utf8");
      expect(source, file).toContain('.join("../../../../package.json")');
      expect(source, file).toMatch(/manifest\["version"\]/u);
    }
    const host = readFileSync(join(root, "apps/desktop/native/host/src/main.rs"), "utf8");
    expect(host).toContain("atm_install_state::product_version(&layout.app_dir)");
  });

  it("升版只改清单里的站点，别处的由残留检查点名", () => {
    const outside = "packages/client/src/index.ts";
    const scratch = mkdtempSync(join(root, "output", "version-bump-test-"));
    try {
      // 后两个依赖版本一个含有同一串数字、一个整个相同：升版不许碰它们，否则和锁文件对不上，CI 装不了依赖。
      const sites = (version: string): Record<string, string> => ({
        "package.json": `{\n  "version": "${version}",\n  "a": "28.8.8",\n  "b": "8.8.8"\n}\n`,
        "docs/user-guide.md": `（当前版本 ${version}）\n`,
      });
      for (const [file, text] of Object.entries({
        ...sites("8.8.8"),
        [outside]: 'version: "8.8.8"\n',
      })) {
        mkdirSync(join(scratch, file, ".."), { recursive: true });
        writeFileSync(join(scratch, file), text, "utf8");
      }
      expect(bumpVersion(scratch, "8.8.8", "9.9.9").sort()).toEqual([...VERSIONED_FILES].sort());
      for (const file of VERSIONED_FILES)
        expect(readFileSync(join(scratch, file), "utf8"), file).toBe(sites("9.9.9")[file]);
      expect(readFileSync(join(scratch, outside), "utf8")).toContain('"8.8.8"');
      const line = `${outside}:1:version: "8.8.8"`;
      expect(findVersionLeftovers("8.8.8", () => ({ status: 0, stdout: `${line}\n` }))).toEqual([
        line,
      ]);
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
  });

  it("源码里凡是硬编码了版本号的文件，都必须在清单里", () => {
    const roots = ["apps/desktop/src", "apps/mobile/src", "apps/relay/src", "packages"];
    const files: string[] = [];
    const walk = (dir: string) => {
      for (const entry of readdirSync(join(root, dir), { withFileTypes: true })) {
        const next = `${dir}/${entry.name}`;
        if (entry.isDirectory()) {
          if (entry.name === "node_modules" || entry.name === "dist" || entry.name === "test")
            continue;
          walk(next);
        } else if (entry.name.endsWith(".ts") || entry.name.endsWith(".tsx")) files.push(next);
      }
    };
    for (const dir of roots) walk(dir);
    // 扫不到文件同样会让断言空转成绿，先把扫描面本身钉住。
    expect(files.length).toBeGreaterThan(200);
    const sources = Object.fromEntries(
      files.map((file) => [file, readFileSync(join(root, file), "utf8")]),
    );
    const outside = (from: Record<string, string>) =>
      Object.keys(from).filter(
        (file) =>
          from[file]?.includes(`"${currentVersion}"`) && !VERSIONED_FILES.includes(file as never),
      );
    expect(outside(sources)).toEqual([]);
    // 阳性对照：同一个扫描面里任何一处写死当前版本号都会被点名，否则上面的断言只是在对空集成立。
    for (const file of [
      "apps/desktop/src/renderer.tsx",
      "packages/client/src/index.ts",
      "packages/ui/src/app.tsx",
    ]) {
      expect(files).toContain(file);
      const planted = `${sources[file]}\nexport const version = "${currentVersion}";\n`;
      expect(outside({ ...sources, [file]: planted })).toEqual([file]);
    }
  });
});

describe("升版后的残留检查", () => {
  it("测试夹具不得硬编码当前真实版本号", () => {
    const outsideVersionSites = findVersionLeftovers(currentVersion).filter(
      (line) => !VERSIONED_FILES.some((file) => line.startsWith(`${file}:`)),
    );
    expect(outsideVersionSites).toEqual([]);
  });

  // git grep 拿退出码当结果：0 有匹配，1 没有匹配。把非零一律当失败，这条检查
  // 就会在旧版本号被清得最干净时恰好挂掉——发布链因此在升版第一步就中止。
  it("没有匹配是通过，不是失败", () => {
    expect(findVersionLeftovers("9.9.9", () => ({ status: 1, stdout: "" }))).toEqual([]);
  });

  it("有残留时如实报出，真出错时不吞", () => {
    const stdout = ['package.json:3:  "version": "9.9.9",', "a.ts:9:  version: '9.9.9',", ""].join(
      "\n",
    );
    expect(findVersionLeftovers("9.9.9", () => ({ status: 0, stdout }))).toEqual([
      'package.json:3:  "version": "9.9.9",',
      "a.ts:9:  version: '9.9.9',",
    ]);
    expect(() => findVersionLeftovers("9.9.9", () => ({ status: 128, stdout: "" }))).toThrow(
      /GIT_GREP_FAILED/u,
    );
  });

  // 解释性注释里提到旧版本（「9.9.9 那次就是」）不是版本站点，但同样含有那串
  // 数字。纯子串匹配会把它们全报成漏改，历史注释越写越多误报越多，最后逼人去
  // 删注释讨好检查。真正的站点在 .ts/.json 里一律是带引号的字符串字面量。
  it("注释里的历史叙述不算版本站点", () => {
    const stdout = [
      "scripts/x.ts:7:// 9.9.9 那次 Squirrel 静默卸载留下开始菜单快捷方式",
      "apps/y.ts:13: * 两边就都不做——9.9.9 装完开始菜单里什么都没有",
      "docs/z.ts:2:// 见 9.9.9 的发布清单",
      "",
    ].join("\n");
    expect(findVersionLeftovers("9.9.9", () => ({ status: 0, stdout }))).toEqual([]);
    // 阳性对照：同一批行里只要有一行是真站点，就必须被报出来。
    const mixed = [
      "scripts/x.ts:7:// 9.9.9 那次就是",
      'apps/daemon/src/index.ts:112:      version: "9.9.9",',
      "",
    ].join("\n");
    expect(findVersionLeftovers("9.9.9", () => ({ status: 0, stdout: mixed }))).toEqual([
      'apps/daemon/src/index.ts:112:      version: "9.9.9",',
    ]);
  });

  it("版本号里的点不能当正则通配", () => {
    expect(isVersionSiteLine('x.ts:1: version: "9X9X9",', "9.9.9")).toBe(false);
    expect(isVersionSiteLine('x.ts:1: version: "9.9.9",', "9.9.9")).toBe(true);
  });
});

describe("动态发布清单", () => {
  it("升版只验证动态清单，不写回版本化待填结果", () => {
    const fixture = mkdtempSync(join(tmpdir(), "atm-release-checklist-"));
    try {
      mkdirSync(join(fixture, "docs"));
      const checklist = [
        "# 发布清单",
        "",
        "候选状态与数字由 assembler 动态生成。",
        "",
        "## 证据入口",
        "",
        "- `release/test-report/summary.json`",
        "",
      ].join("\n");
      const path = join(fixture, "docs", "release-checklist.md");
      writeFileSync(path, checklist, "utf8");

      assertReleaseChecklistIsDynamic(fixture);
      expect(readFileSync(path, "utf8")).toBe(checklist);

      for (const legacy of ["- [x] pnpm test", "## 1.2.3 验收结果", "本轮尚未完成，结果待填。"]) {
        writeFileSync(path, `${checklist}${legacy}\n`, "utf8");
        expect(() => assertReleaseChecklistIsDynamic(fixture)).toThrow(
          "RELEASE_CHECKLIST_STATIC_EVIDENCE_NOT_ALLOWED",
        );
      }
    } finally {
      rmSync(fixture, { recursive: true, force: true });
    }
  });

  it("逐条拒绝历史静态验收句式", () => {
    const cases = [
      ["- [x] pnpm test", "MANUAL_CHECKMARK"],
      ["单元/集成：999 项通过", "MANUAL_TEST_COUNT"],
      ["smoke：33 项通过", "MANUAL_TEST_COUNT"],
      ["E2E：33 项通过", "MANUAL_TEST_COUNT"],
      ["packaged smoke：33 项通过", "MANUAL_TEST_COUNT"],
      ["portable smoke：33 项通过", "MANUAL_TEST_COUNT"],
      ["installed smoke：33 项通过", "MANUAL_TEST_COUNT"],
      ["服务 RSS <= 150 MB", "MANUAL_PERFORMANCE_NUMBER"],
      [`Git HEAD: ${"A".repeat(40)}`, "MANUAL_CANDIDATE_HASH"],
      ["## 1.2.3 验收结果", "VERSIONED_ACCEPTANCE_HEADING"],
      ["本轮尚未完成，结果待填。", "PENDING_ACCEPTANCE_RESULT"],
    ] as const;

    for (const [text, code] of cases) {
      expect(releaseChecklistViolations(text), text).toEqual([code]);
      expect(() => assertDynamicChecklistContent(text), text).toThrow(
        new RegExp(`RELEASE_CHECKLIST_STATIC_EVIDENCE_NOT_ALLOWED: ${code}`, "u"),
      );
    }
  });

  it("动态规则与证据入口不被误报", () => {
    const legal = [
      "# 发布清单",
      "",
      "候选 fingerprint、测试数量、性能实测与 SHA-256 均由 release assembler 动态生成。",
      "不得手填到这里，也不得沿用上一候选结果。",
      "",
      "## 证据层",
      "",
      "SOURCE_DONE → CI_VERIFIED → PACKAGED_VERIFIED → INSTALLED_VERIFIED。",
      "",
      "## 证据入口",
      "",
      "- `release/test-report/summary.json`",
      "- `release/SHA256SUMS.txt`",
    ].join("\n");
    expect(releaseChecklistViolations(legal)).toEqual([]);
    expect(() => assertDynamicChecklistContent(legal)).not.toThrow();
  });
});
