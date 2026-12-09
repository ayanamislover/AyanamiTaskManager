import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import { languageArg, withLanguage } from "../../../scripts/language-env.js";

// ADR-018 第 6 节：驱动真实宿主、安装器或 CLI 的脚本按启动入口钉中文。每个拉起这三个程序的环境都要经过
// 公共的 withLanguage（值来自脚本参数，默认 zh-CN，不继承父进程的 ATM_LANG）。
//
// 两条扫描规则（AST）：
// 1. 构造 ATM 3 环境的对象字面量（带 ATM3_DATA_DIR 属性）必须在 withLanguage(...) 的参数里，或所在函数
//    本身调用了 withLanguage（先拼好再 `return withLanguage(env)` 的写法）。
// 2. 提到三个程序名、又调用 spawn / spawnSync / execFile / execFileSync 的脚本，必须自己调用 withLanguage，
//    或调用下面列出的、已核实会调用 withLanguage 的公共环境构造函数。

const PROGRAMS = /(?:^|[\\/"'`])(?:AyanamiTaskManager|atm-setup|atm)\.exe\b/u;
const SPAWNS = new Set(["spawn", "spawnSync", "execFile", "execFileSync"]);
/** 公共的环境构造函数：`文件 → 函数名`。用例核实它们的函数体确实调用了 withLanguage。 */
const BUILDERS: Record<string, string> = {
  "scripts/smoke-host.ts": "smokeHostEnvironment",
  "scripts/distribution-common.ts": "hostEnvironment",
};

/** 只构建、打包、检查文件，不运行这三个程序的脚本（提到程序名只是文件名）。 */
const BUILD_ONLY: Record<string, string> = {
  "scripts/package-native.ts": "构建与打包，只读 exe 的字节检查测试构建标记",
  "scripts/build-drill-package-20.ts": "从 2.0 提交构建演练包，只运行 git / pnpm / cargo",
};

const root = process.cwd();
const scripts = readdirSync(join(root, "scripts"))
  .filter((name) => name.endsWith(".ts"))
  .map((name) => `scripts/${name}`);

function parse(file: string, text = readFileSync(join(root, file), "utf8")): ts.SourceFile {
  return ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
}

function calls(source: ts.Node, name: string): ts.CallExpression[] {
  const found: ts.CallExpression[] = [];
  const visit = (node: ts.Node) => {
    if (ts.isCallExpression(node)) {
      const callee = node.expression;
      const called = ts.isIdentifier(callee)
        ? callee.text
        : ts.isPropertyAccessExpression(callee)
          ? callee.name.text
          : null;
      if (called === name) found.push(node);
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return found;
}

function enclosingFunction(node: ts.Node): ts.Node | null {
  for (let at = node.parent; at; at = at.parent) {
    if (ts.isFunctionLike(at)) return at;
  }
  return null;
}

function insideWithLanguage(node: ts.Node): boolean {
  for (let at = node.parent; at && !ts.isFunctionLike(at); at = at.parent) {
    if (ts.isCallExpression(at) && ts.isIdentifier(at.expression)) {
      if (at.expression.text === "withLanguage") return true;
    }
  }
  return false;
}

/** 规则 1：带 ATM3_DATA_DIR 的对象字面量没经过 withLanguage 的位置。 */
function unpinnedEnvironments(source: ts.SourceFile): number[] {
  const lines: number[] = [];
  const visit = (node: ts.Node) => {
    if (
      ts.isObjectLiteralExpression(node) &&
      node.properties.some(
        (property) =>
          ts.isPropertyAssignment(property) &&
          ts.isIdentifier(property.name) &&
          property.name.text === "ATM3_DATA_DIR",
      )
    ) {
      const owner = enclosingFunction(node);
      const ok =
        insideWithLanguage(node) || (owner !== null && calls(owner, "withLanguage").length > 0);
      if (!ok) lines.push(source.getLineAndCharacterOfPosition(node.getStart()).line + 1);
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return lines;
}

/** 规则 2：拉起三个程序之一的脚本是否经过 withLanguage（自己调或调公共构造函数）。 */
function launchesUnpinned(file: string, source: ts.SourceFile): boolean {
  const text = source.getFullText();
  if (!PROGRAMS.test(text) || file in BUILD_ONLY) return false;
  if (![...SPAWNS].some((name) => calls(source, name).length > 0)) return false;
  if (calls(source, "withLanguage").length > 0) return false;
  return !Object.entries(BUILDERS).some(
    ([owner, builder]) => owner !== file && calls(source, builder).length > 0,
  );
}

describe("驱动真实入口的脚本钉中文", () => {
  it("withLanguage 去掉继承的 ATM_LANG（大小写不论），默认中文；--lang 只认两个值", () => {
    expect(withLanguage({ Atm_Lang: "en", PATH: "x" })).toEqual({ PATH: "x", ATM_LANG: "zh-CN" });
    expect(withLanguage({ ATM_LANG: "zh-CN" }, "en")).toEqual({ ATM_LANG: "en" });
    expect(languageArg([])).toBe("zh-CN");
    expect(languageArg(["--lang", "en"])).toBe("en");
    expect(() => languageArg(["--lang", "ja"])).toThrow();
  });

  it("公共环境构造函数确实调用了 withLanguage", () => {
    for (const [file, builder] of Object.entries(BUILDERS)) {
      const source = parse(file);
      let body: ts.Node | null = null;
      const visit = (node: ts.Node) => {
        if (ts.isFunctionDeclaration(node) && node.name?.text === builder) body = node;
        ts.forEachChild(node, visit);
      };
      visit(source);
      expect(body, `${file} ${builder}`).not.toBeNull();
      expect(calls(body!, "withLanguage").length, `${file} ${builder}`).toBeGreaterThan(0);
    }
  });

  it("scripts/*.ts：ATM 3 环境都经过 withLanguage，拉起三个程序的脚本都钉了语言", () => {
    expect(scripts.length).toBeGreaterThan(40);
    const problems: string[] = [];
    for (const file of scripts) {
      const source = parse(file);
      for (const line of unpinnedEnvironments(source)) problems.push(`${file}:${line}`);
      if (launchesUnpinned(file, source)) problems.push(`${file}: launches without withLanguage`);
    }
    expect(problems).toEqual([]);
  });

  it("阳性对照：漏掉 withLanguage 的环境与启动都报出来", () => {
    const bare = parse(
      "scripts/x.ts",
      [
        'import { spawn } from "node:child_process";',
        "function env() { return { ...process.env, ATM3_DATA_DIR: 'x' }; }",
        'spawn("C:/app/AyanamiTaskManager.exe", [], { env: env() });',
      ].join("\n"),
    );
    expect(unpinnedEnvironments(bare)).toEqual([2]);
    expect(launchesUnpinned("scripts/x.ts", bare)).toBe(true);
    const pinned = parse(
      "scripts/x.ts",
      [
        'import { spawn } from "node:child_process";',
        "function env() { return withLanguage({ ...process.env, ATM3_DATA_DIR: 'x' }); }",
        'spawn(join(dir, "atm-setup.exe"), [], { env: env() });',
      ].join("\n"),
    );
    expect(unpinnedEnvironments(pinned)).toEqual([]);
    expect(launchesUnpinned("scripts/x.ts", pinned)).toBe(false);
    const viaBuilder = parse(
      "scripts/y.ts",
      'spawnSync("atm.exe", ["--help"], { env: smokeHostEnvironment(a, b) });',
    );
    expect(launchesUnpinned("scripts/y.ts", viaBuilder)).toBe(false);
  });
});
