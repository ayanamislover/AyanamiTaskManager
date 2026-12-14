import { createHash } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { describe, expect, it } from "vitest";
import {
  deskDrillLayout,
  redactDrillSecrets,
  resetDeskDrill,
} from "../../../scripts/desk-drill-support.js";

// 接力演练（scripts/desk-drill.ts）只用 output/desk-drill/；output/drill/ 是安装演练与发布组装的，一个字节都不碰
// （评审 sync-tail R1-1）。失败时的报错与截图不带配对码（R1-2）。

/** 目录下每个文件的相对路径与摘要。 */
function snapshot(dir: string): Record<string, string> {
  const out: Record<string, string> = {};
  const walk = (at: string) => {
    for (const name of readdirSync(at)) {
      const path = join(at, name);
      if (statSync(path).isDirectory()) walk(path);
      else out[relative(dir, path)] = createHash("sha256").update(readFileSync(path)).digest("hex");
    }
  };
  walk(dir);
  return out;
}

function withOutput(run: (output: string) => void): void {
  const output = mkdtempSync(join(tmpdir(), "atm-desk-drill-"));
  try {
    run(output);
  } finally {
    rmSync(output, { recursive: true, force: true });
  }
}

describe("接力演练的目录", () => {
  it("全部路径都在 output/desk-drill 下；A 的沙箱（prepareSandbox 的 -data、-home）也在本轮的 run/ 里", () => {
    const layout = deskDrillLayout(join("R:", "repo", "output"));
    const root = join("R:", "repo", "output", "desk-drill");
    expect(layout.root).toBe(root);
    for (const path of [
      layout.run,
      layout.b,
      layout.relay,
      layout.report,
      layout.shot("01-a-enabled.png"),
      join("R:", "repo", "output", `${layout.sandboxName}-data`),
      join("R:", "repo", "output", `${layout.sandboxName}-home`),
    ]) {
      expect(relative(root, path).startsWith(".."), path).toBe(false);
      expect(path.includes(join("output", "drill")), path).toBe(false);
    }
  });

  it("成功或中断都只动 desk-drill：output/drill 原样，手写的演练记录也留着", () => {
    withOutput((output) => {
      const drill = join(output, "drill");
      mkdirSync(join(drill, "packages", "app-2.0.0"), { recursive: true });
      writeFileSync(join(drill, "report.json"), '{"passed":12,"total":12,"failed":0}\n');
      writeFileSync(join(drill, "packages", "app-2.0.0", "AyanamiTaskManager.exe"), "binary");
      const before = snapshot(drill);
      const layout = deskDrillLayout(output);
      mkdirSync(layout.root, { recursive: true });
      writeFileSync(join(layout.root, "sync-drill.md"), "# 记录\n");
      writeFileSync(layout.shot("01-a-enabled.png"), "old");
      writeFileSync(layout.shot("fail-b.png"), "old");

      // 成功的一轮：清掉上一轮，写本轮的截图与报告。
      resetDeskDrill(layout);
      writeFileSync(join(layout.run, "b-core.log"), "x");
      writeFileSync(layout.shot("01-a-enabled.png"), "new");
      writeFileSync(layout.report, "{}");
      // 中断的一轮：再清一次，只留下失败截图与报告。
      resetDeskDrill(layout);
      writeFileSync(layout.shot("fail-a.png"), "fail");
      writeFileSync(layout.report, '{"checks":[]}');

      expect(snapshot(drill)).toEqual(before);
      expect(readdirSync(layout.root).sort()).toEqual(
        ["fail-a.png", "report.json", "run", "sync-drill.md"].sort(),
      );
      expect(readdirSync(layout.run).sort()).toEqual(["b", "relay"]);
    });
  });

  it("阳性对照：根不是 desk-drill（例如指到 output/drill）时拒绝动手，什么都不删", () => {
    withOutput((output) => {
      const wrong = { ...deskDrillLayout(output), root: join(output, "drill") };
      mkdirSync(wrong.root, { recursive: true });
      writeFileSync(join(wrong.root, "report.json"), "{}");
      expect(() => resetDeskDrill(wrong)).toThrow(/DESK_DRILL_ROOT/u);
      expect(readdirSync(wrong.root)).toEqual(["report.json"]);
    });
  });

  it("演练脚本自己不删、不写 desk-drill 以外的东西：删改都经 desk-drill-support，沙箱名取自布局", () => {
    const source = readFileSync(join(process.cwd(), "scripts", "desk-drill.ts"), "utf8");
    expect(source).not.toMatch(/\brmSync\(|\bmkdirSync\(|\brm\(/u);
    expect([...source.matchAll(/writeFileSync\(([^,]+),/gu)].map((m) => m[1])).toEqual([
      "layout.report",
    ]);
    expect(source).toMatch(/prepareSandbox\(layout\.sandboxName\)/u);
    expect(source).not.toMatch(/outputRoot,\s*"drill"/u);
  });
});

describe("中断时的输出不带秘密", () => {
  it("已知的 token 与配对码原样抹掉，没登记的 atm1:/atmd1: 码只留前缀", () => {
    const code = "atmd1:eyJ2IjoxLCJ1IjoiaHR0cHM6Ly9yZWxheSJ9";
    const message = `locator.fill("${code}") failed; Bearer tok_secret_1; also atm1:QUJD-_x and atmd1:partial`;
    const out = redactDrillSecrets(message, ["tok_secret_1", code]);
    expect(out).not.toContain("tok_secret_1");
    expect(out).not.toContain("eyJ2");
    expect(out).not.toMatch(/atmd?1:(?!<已遮>)/u);
    expect(out).toContain("locator.fill(");
  });

  it("脚本不用 fill 填配对码；失败截图先核对屏上没有码、再加遮罩", () => {
    const source = readFileSync(join(process.cwd(), "scripts", "desk-drill.ts"), "utf8");
    expect(source).not.toMatch(/\.fill\(code\)/u);
    expect(source).toMatch(/typeSecret\(/u);
    expect(source).toMatch(/redactDrillSecrets\(/u);
    expect(source).toMatch(/if \(!clean\) return;/u);
  });
});
