import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import { languageArg, withLanguage } from "../../../scripts/language-env.js";
import {
  carrierProblems,
  producerProblems,
  scanScript,
  type ScanConfig,
} from "./script-language-scan.js";

// ADR-018 第 6 节：驱动真实宿主、安装器或 CLI 的脚本按启动入口钉中文。每个拉起这三个程序的环境都要经过
// 公共的 withLanguage（值来自脚本参数，默认 zh-CN，不继承父进程的 ATM_LANG）。规则按启动点逐个检查，
// 见 script-language-scan.ts。

/** 公共的环境构造函数：`文件 → 函数名`。用例核实它们的函数体确实调用了 withLanguage。 */
const BUILDERS: Record<string, string> = {
  "scripts/smoke-host.ts": "smokeHostEnvironment",
  "scripts/distribution-common.ts": "hostEnvironment",
};
/** 启动封装：每个调用点按启动点检查（见 script-language-scan.ts）。 */
const WRAPPERS: ScanConfig["wrappers"] = [
  { module: "./smoke-host.js", name: "startSmokeHost", arg: 0, prop: "env" },
  { module: "./distribution-common.js", name: "run", arg: 2 },
];
/** 载体类型：`文件 → 类型名`。用例核实这些类型在所在文件里构造时 env 都钉过。 */
const CARRIERS: Record<string, string> = {
  "scripts/smoke-host.ts": "SmokeHost",
  "scripts/budget-measure.ts": "Host",
};
/** 跨文件、返回带 env 的对象的函数：`文件 → 函数名`。用例核实它们每个 return 的 env 都钉过。 */
const PRODUCERS: Array<[string, string]> = [
  ["scripts/smoke-host.ts", "prepareSandbox"],
  ["scripts/distribution-common.ts", "decoyEnvironment"],
];
const config: ScanConfig = {
  builders: new Set(Object.values(BUILDERS)),
  wrappers: WRAPPERS,
  carriers: new Set(Object.values(CARRIERS)),
  producers: new Set(PRODUCERS.map(([, name]) => name)),
};

const root = process.cwd();
const scripts = readdirSync(join(root, "scripts"))
  .filter((name) => name.endsWith(".ts"))
  .map((name) => `scripts/${name}`);

const read = (file: string) => readFileSync(join(root, file), "utf8");

function parse(file: string, text = read(file)): ts.SourceFile {
  return ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
}

const scan = (file: string, text = read(file)) =>
  scanScript(parse(file, text), config).map((f) => `${file}:${f.line} ${f.rule} ${f.text}`);

function functionBody(source: ts.SourceFile, name: string): ts.Node | null {
  let body: ts.Node | null = null;
  const visit = (node: ts.Node) => {
    if (ts.isFunctionDeclaration(node) && node.name?.text === name) body = node;
    ts.forEachChild(node, visit);
  };
  visit(source);
  return body;
}

describe("驱动真实入口的脚本钉中文", () => {
  it("withLanguage 去掉继承的 ATM_LANG（大小写不论），默认中文；--lang 只认两个值", () => {
    expect(withLanguage({ Atm_Lang: "en", PATH: "x" })).toEqual({ PATH: "x", ATM_LANG: "zh-CN" });
    expect(withLanguage({ ATM_LANG: "zh-CN" }, "en")).toEqual({ ATM_LANG: "en" });
    expect(withLanguage({ ATM_LANG: "en", PATH: "x" }, "user")).toEqual({ PATH: "x" });
    expect(languageArg([])).toBe("zh-CN");
    expect(languageArg(["--lang", "en"])).toBe("en");
    expect(() => languageArg(["--lang", "ja"])).toThrow();
  });

  it("公共环境构造函数确实调用了 withLanguage", () => {
    for (const [file, builder] of Object.entries(BUILDERS)) {
      const body = functionBody(parse(file), builder);
      expect(body, `${file} ${builder}`).not.toBeNull();
      expect(read(file).slice(body!.pos, body!.end), `${file} ${builder}`).toMatch(
        /\bwithLanguage\(/u,
      );
    }
  });

  it("载体类型在所在文件里构造时 env 都钉过", () => {
    for (const [file, type] of Object.entries(CARRIERS)) {
      expect(carrierProblems(parse(file), type, config), `${file} ${type}`).toEqual([]);
    }
    for (const [file, name] of PRODUCERS) {
      expect(producerProblems(parse(file), name, config), `${file} ${name}`).toEqual([]);
    }
    expect(
      producerProblems(
        parse("scripts/x.ts", "function make() {\n  return { env: process.env };\n}"),
        "make",
        config,
      ),
    ).toEqual([2]);
    const bad = parse(
      "scripts/x.ts",
      "type Host = { env: NodeJS.ProcessEnv };\nfunction start(): Host { return { env: process.env }; }",
    );
    expect(carrierProblems(bad, "Host", config)).toEqual([2]);
    expect(carrierProblems(parse("scripts/x.ts", "const a = 1;"), "Host", config)).toEqual([0]);
  });

  it("scripts/*.ts：每个 ATM 3 环境、每个产品启动点都钉了语言", () => {
    expect(scripts.length).toBeGreaterThan(40);
    expect(scripts.flatMap((file) => scan(file))).toEqual([]);
  });

  it("阳性对照（合成）：漏掉 withLanguage 的环境与启动点都报出来，钉过的不报", () => {
    const bare = [
      "function env() { return { ...process.env, ATM3_DATA_DIR: 'x' }; }",
      'spawn("C:/app/AyanamiTaskManager.exe", [], { env: env() });',
      'spawnSync("atm.exe", ["--help"]);',
      'spawnSync(join(dir, "atm-setup.exe"), [], { env: { ...process.env, X: "1" } });',
    ].join("\n");
    expect(scan("scripts/x.ts", bare).map((f) => f.split(" ").slice(0, 2).join(" "))).toEqual([
      "scripts/x.ts:1 environment",
      "scripts/x.ts:2 launch",
      "scripts/x.ts:3 launch",
      "scripts/x.ts:4 launch",
    ]);
    const pinned = [
      "function env() { return withLanguage({ ...process.env, ATM3_DATA_DIR: 'x' }); }",
      "const other = { ATM3_DATA_DIR: 'y' };",
      "const used = withLanguage(other);",
      'spawn(join(dir, "atm-setup.exe"), [], { env: env() });',
      'spawnSync("atm.exe", ["--help"], { env: smokeHostEnvironment(a, b) });',
      'spawnSync("git", ["status"], { env: process.env });',
      'spawnSync(process.execPath, ["x.js"]);',
      "const run = (command: string) => spawnSync(command, [], { env: process.env });",
      'run("cargo");',
    ].join("\n");
    expect(scan("scripts/x.ts", pinned)).toEqual([]);
    // 对象只在「同一个变量被 withLanguage 处理」时才算钉过：函数里别处调一次 withLanguage 不够。
    const elsewhere = [
      "function f() {",
      "  const a = { ATM3_DATA_DIR: 'x' };",
      "  const b = withLanguage(process.env);",
      "  return [a, b];",
      "}",
    ].join("\n");
    expect(scan("scripts/x.ts", elsewhere)).toHaveLength(1);
    // 形参目标：只要有一个调用点传进产品程序，这个启动点就要钉。
    const viaHelper = [
      "const run = (command: string) => spawnSync(command, [], { env: process.env });",
      'run("cargo");',
      'run(join(root, "atm-setup.exe"));',
    ].join("\n");
    expect(scan("scripts/x.ts", viaHelper)).toHaveLength(1);
  });

  it("评审 r2 R2-P2-01：返回值、属性、带默认值的形参都按实际来源判断", () => {
    const red = [
      // 函数里调过 withLanguage，但返回的是没钉的环境。
      'function env() {\n  withLanguage(process.env);\n  return process.env;\n}\nspawnSync("atm.exe", [], { env: env() });',
      // 属性访问拿到的是 process.env。
      'const holder = { env: process.env };\nspawnSync("atm.exe", [], { env: holder.env });',
      // 默认值钉过，调用方却传了 process.env。
      'function launch(env = withLanguage(process.env)) {\n  spawnSync("atm.exe", [], { env });\n}\nlaunch(process.env);',
      // 解析不出的形参属性。
      'function launch(box: { env: NodeJS.ProcessEnv }) {\n  spawnSync("atm.exe", [], { env: box.env });\n}',
      // 后写的 process.env 覆盖了钉过的环境。
      'spawnSync("atm.exe", [], { env: { ...withLanguage(process.env), ...process.env } });',
      // 启动封装的调用点传了没钉的环境。
      'import { startSmokeHost } from "./smoke-host.js";\nstartSmokeHost({ executable, v3Dir, env: process.env });',
      'import { run } from "./distribution-common.js";\nrun(setup, ["install"], { ...process.env });',
    ];
    for (const source of red) expect(scan("scripts/x.ts", source), source).toHaveLength(1);
    const green = [
      'function env() {\n  return withLanguage(process.env);\n}\nspawnSync("atm.exe", [], { env: env() });',
      'const holder = { env: withLanguage(process.env) };\nspawnSync("atm.exe", [], { env: holder.env });',
      'function launch(env = withLanguage(process.env)) {\n  spawnSync("atm.exe", [], { env });\n}\nlaunch();\nlaunch(withLanguage(process.env, "en"));',
      "function launch(host: SmokeHost) {\n  spawnSync(host.executable, [], { env: host.env });\n}",
      // R2-P3-01：options 变量、后写的钉过的展开。
      'const options = { env: withLanguage(process.env) };\nspawnSync("atm.exe", [], options);',
      'spawnSync("atm.exe", [], { env: { ...process.env, ...withLanguage(process.env) } });',
      'import { startSmokeHost } from "./smoke-host.js";\nconst box = { env: withLanguage(process.env) };\nstartSmokeHost({ executable, v3Dir, env: box.env });',
      'import { run } from "./distribution-common.js";\nrun(setup, ["install"]);',
    ];
    for (const source of green) expect(scan("scripts/x.ts", source), source).toEqual([]);
  });

  it("阳性对照（真实脚本）：在已有合法启动的文件里加一个裸启动点，或把一个启动点的 env 换掉，都报红", () => {
    // 评审 r1 P2-01 的原例：文件里别的启动点照样钉着。
    for (const file of ["scripts/packaged-smoke.ts", "scripts/install-drill.ts"]) {
      const text = `${read(file)}\nspawnSync("atm.exe", ["--help"], { env: process.env });\n`;
      expect(scan(file, text), file).toHaveLength(1);
    }
    const replacements: Array<[string, string, string]> = [
      ["scripts/smoke-host.ts", "env: input.env,", "env: process.env,"],
      ["scripts/install-drill.ts", "env: sandbox.env(", "env: (process.env as never) ?? ("],
      ["scripts/packaged-smoke.ts", "env: hostEnvironment,", "env: process.env,"],
      [
        "scripts/distribution-common.ts",
        '{ env, stdio: "ignore"',
        '{ env: process.env, stdio: "ignore"',
      ],
    ];
    for (const [file, from, to] of replacements) {
      const text = read(file);
      expect(text, `${file} ${from}`).toContain(from);
      const findings = scan(file, text.replace(from, to));
      expect(findings.length, `${file}: ${from} → ${to}`).toBeGreaterThan(0);
    }
  });
});
