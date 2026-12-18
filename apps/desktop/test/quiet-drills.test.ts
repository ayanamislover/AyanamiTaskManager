import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import { windowsCommandLine } from "../../../scripts/hidden-desktop.js";

// 发 3.3.0 时用户桌面上弹出了演练的对话框与窗口。atm-setup 不带 --quiet 时，结束、出错都用 MessageBoxW
// 告诉用户（setup/src/log.rs）：模态、抢前台，没人点就一直挂着。所以：
// - 脚本里每个拉起 atm-setup 的地方都带 --quiet，要么在 DIALOG_ALLOWED 里写明它本来就在测对话框；
// - 宿主、根启动器自己拉起 setup 时也带 --quiet，提示由它们自己给（无界面的入口只写 stderr）；
// - 掉电演练里会开窗的宿主（坏库上的正式版宿主、开窗给 CDP 驱动的 smoke 构建）开在隐藏桌面上。

const root = process.cwd();
const read = (file: string) => readFileSync(join(root, file), "utf8");
const scripts = readdirSync(join(root, "scripts"))
  .filter((name) => name.endsWith(".ts"))
  .map((name) => `scripts/${name}`);

/**
 * 本来就在测 setup 对话框、必须不带 --quiet 的启动点：`文件 → 调用的那一行里的一段文字 → 理由`。
 * 现在没有：要加，就写明为什么非得在用户桌面上弹出来。
 */
const DIALOG_ALLOWED: ReadonlyArray<{ file: string; snippet: string; reason: string }> = [];

/** 指向 atm-setup 的表达式：`pkg.a.setup`、`join(root, "atm-setup.exe")`、`releaseFile("setup")`、形参 `setup`。 */
export function isSetupTarget(node: ts.Expression): boolean {
  const text = node.getText();
  return /atm-setup\.exe|(?:^|\.)setup$|\(\s*"setup"\s*\)$/u.test(text);
}

/** 启动程序的调用：目标在第几个参数、参数表在第几个参数。 */
const LAUNCHES: Record<string, { target: number; args: number }> = {
  spawn: { target: 0, args: 1 },
  spawnSync: { target: 0, args: 1 },
  execFile: { target: 0, args: 1 },
  execFileSync: { target: 0, args: 1 },
  run: { target: 0, args: 1 },
  runSetup: { target: 1, args: 2 },
  runSetupOffDesktop: { target: 1, args: 2 },
  runOnHiddenDesktop: { target: 0, args: 1 },
  spawnOnHiddenDesktop: { target: 0, args: 1 },
};
/**
 * 只把参数表原样转给 setup 的封装：它们体内的启动不查，查的是它们的每个调用点（参数表在第几个参数）。
 * install-drill 的 `runSetup(sandbox, setup, args)`、`runSetupOffDesktop`（同样的参数，开在隐藏桌面上）；
 * `inJob(extra, args)` 经 job-runner 拉起 setup。
 */
const FORWARDERS: Record<string, number> = { runSetup: 2, runSetupOffDesktop: 2, inJob: 1 };

export type Finding = { line: number; text: string };

function calleeName(call: ts.CallExpression): string | null {
  const callee = call.expression;
  if (ts.isIdentifier(callee)) return callee.text;
  if (ts.isPropertyAccessExpression(callee)) return callee.name.text;
  return null;
}

/** 本节点所在的、名字在 FORWARDERS 里的函数（`function runSetup` 或 `const inJob = (...) =>`）。 */
function insideForwarder(node: ts.Node): boolean {
  for (let at = node.parent; at; at = at.parent) {
    if (ts.isFunctionDeclaration(at) && at.name && Object.hasOwn(FORWARDERS, at.name.text))
      return true;
    if (
      (ts.isArrowFunction(at) || ts.isFunctionExpression(at)) &&
      ts.isVariableDeclaration(at.parent) &&
      ts.isIdentifier(at.parent.name) &&
      Object.hasOwn(FORWARDERS, at.parent.name.text)
    )
      return true;
  }
  return false;
}

/** 参数表里有没有字面的 `--quiet`（展开、条件表达式里的也算）。 */
function hasQuiet(node: ts.Node): boolean {
  let found = false;
  const visit = (child: ts.Node) => {
    if (
      (ts.isStringLiteral(child) || ts.isNoSubstitutionTemplateLiteral(child)) &&
      child.text === "--quiet"
    )
      found = true;
    if (!found) ts.forEachChild(child, visit);
  };
  visit(node);
  return found;
}

/** 一个脚本里拉起 setup 却没带 --quiet 的地方。 */
export function setupLaunchesWithoutQuiet(file: string, text: string): Finding[] {
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  const findings: Finding[] = [];
  const report = (node: ts.Node) =>
    findings.push({
      line: source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1,
      text: node.getText(source).replace(/\s+/gu, " ").slice(0, 120),
    });
  const visit = (node: ts.Node) => {
    if (ts.isCallExpression(node)) {
      const name = calleeName(node) ?? "";
      // 只认表里自己的键：`toString` 之类原型上的名字不是启动。
      const launch = Object.hasOwn(LAUNCHES, name) ? LAUNCHES[name] : undefined;
      const target = launch && node.arguments[launch.target];
      const args = launch && node.arguments[launch.args];
      if (target && isSetupTarget(target)) {
        // 封装体内把形参原样转过去：查的是封装的调用点。
        const forwarded = args && ts.isIdentifier(args) && insideForwarder(node);
        if (!forwarded && !(args && hasQuiet(args))) report(node);
      }
      // `spawnSync(jobRunner, [...extra, "--", pkg.a.setup, ...args])`：setup 在参数表里，它后面的才是它的参数。
      if (launch && args && ts.isArrayLiteralExpression(args)) {
        const at = args.elements.findIndex((e) => !ts.isSpreadElement(e) && isSetupTarget(e));
        if (at >= 0) {
          const rest = args.elements.slice(at + 1);
          const forwarded =
            rest.length === 1 &&
            ts.isSpreadElement(rest[0]!) &&
            ts.isIdentifier(rest[0].expression) &&
            insideForwarder(node);
          if (!forwarded && !rest.some(hasQuiet)) report(node);
        }
      }
      const forwardedArgs = Object.hasOwn(FORWARDERS, name) ? FORWARDERS[name] : undefined;
      // 本身就在 LAUNCHES 里的封装上面已经按目标查过；这里只查目标藏在封装里的（inJob）。
      if (forwardedArgs !== undefined && !Object.hasOwn(LAUNCHES, name)) {
        const passed = node.arguments[forwardedArgs];
        if (!passed || !hasQuiet(passed)) report(node);
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return findings;
}

function allowed(file: string, finding: Finding): boolean {
  return DIALOG_ALLOWED.some(
    (entry) => entry.file === file && finding.text.includes(entry.snippet),
  );
}

/**
 * 宿主、根启动器的 Rust 源码里拉起 setup 的地方：`Command::new(<…setup…>)` 到 `.spawn()` / `.status()` /
 * `.output()` 为止的那段要有 `"--quiet"`；启动器的 `run_setup(root, &[...], wait)` 调用点同样。
 * 把形参 `args` 原样转过去的那一处（run_setup 自己的函数体）查的是它的调用点。
 */
export function nativeSetupLaunchesWithoutQuiet(text: string): number[] {
  const code = text.replace(/\/\/.*$/gmu, "");
  const lineAt = (index: number) => code.slice(0, index).split("\n").length;
  const lines: number[] = [];
  for (const match of code.matchAll(/Command::new\(\s*&?\s*(\w*setup\w*)\s*\)/gu)) {
    const start = match.index;
    const end = code.slice(start).search(/\.(?:spawn|status|output)\(\)/u);
    const chain = code.slice(start, end < 0 ? undefined : start + end);
    if (/\.args\(\s*args\s*\)/u.test(chain)) continue;
    if (!chain.includes('"--quiet"')) lines.push(lineAt(start));
  }
  for (const match of code.matchAll(/\brun_setup\(\s*[^,]+,\s*&\[([^\]]*)\]/gu)) {
    if (!match[1]!.includes('"--quiet"')) lines.push(lineAt(match.index));
  }
  return lines;
}

const NATIVE = [
  "apps/desktop/native/host/src/main.rs",
  "apps/desktop/native/host/src/update.rs",
  "apps/desktop/native/launcher/src/main.rs",
];

describe("演练与冒烟不往用户桌面上弹窗", () => {
  it("脚本里拉起 atm-setup 都带 --quiet（或在白名单里写明理由）", () => {
    const offenders = scripts.flatMap((file) =>
      setupLaunchesWithoutQuiet(file, read(file))
        .filter((finding) => !allowed(file, finding))
        .map((finding) => `${file}:${finding.line} ${finding.text}`),
    );
    expect(offenders).toEqual([]);
  });

  it("扫描确实看到了拉起 setup 的地方（规则没有空转）", () => {
    const drill = read("scripts/install-drill.ts");
    const setupCalls = (drill.match(/\brunSetup\(/gu) ?? []).length;
    expect(setupCalls).toBeGreaterThan(50);
    // 把每个 --quiet 拿掉，install-drill 里每一个启动点都应当被报出来。
    const stripped = setupLaunchesWithoutQuiet(
      "scripts/install-drill.ts",
      drill.replaceAll('"--quiet"', '"--no-quiet"'),
    );
    expect(stripped.length).toBeGreaterThan(setupCalls);
  });

  it("白名单的每一条都写了理由，且还对得上一个启动点", () => {
    for (const entry of DIALOG_ALLOWED) {
      expect(entry.reason.trim().length).toBeGreaterThan(10);
      const raw = setupLaunchesWithoutQuiet(entry.file, read(entry.file));
      expect(raw.some((finding) => finding.text.includes(entry.snippet))).toBe(true);
    }
  });

  it("宿主与根启动器自己拉起 setup 时带 --quiet：提示由它们自己给，无界面的入口不会等一个模态框", () => {
    const offenders = NATIVE.flatMap((file) =>
      nativeSetupLaunchesWithoutQuiet(read(file)).map((line) => `${file}:${line}`),
    );
    expect(offenders).toEqual([]);
    // 规则没有空转：三处源码里都确实有拉起 setup 的地方。
    const seen = NATIVE.map((file) =>
      nativeSetupLaunchesWithoutQuiet(read(file).replaceAll('"--quiet"', '"--loud"')),
    );
    expect(seen.every((lines) => lines.length > 0)).toBe(true);
  });

  it("setup 拉起的宿主（--txn-start、--health-probe）进不了门时不弹框：接手它的恢复会替换它", () => {
    const main = read("apps/desktop/native/host/src/main.rs");
    const admit = main.slice(main.indexOf("fn admit("), main.indexOf("fn autostart_target"));
    expect(admit.length).toBeGreaterThan(500);
    expect(admit).toMatch(/let unattended = headless \|\| intent != LaunchIntent::Normal;/u);
    // admit 里的提示都经 unattended 决定弹不弹框，没有一处还按 headless 判断。
    expect(admit).not.toMatch(/refuse\(\s*headless/u);
    expect(admit.match(/\btell\(/gu)?.length ?? 0).toBeGreaterThanOrEqual(3);
  });

  it("掉电演练里会开窗的宿主开在隐藏桌面上", () => {
    const source = ts.createSourceFile(
      "power-loss-drill.ts",
      read("scripts/power-loss-drill.ts"),
      ts.ScriptTarget.Latest,
      true,
    );
    const calls = (node: ts.Node, name: string): boolean => {
      let found = false;
      const visit = (child: ts.Node) => {
        if (ts.isCallExpression(child) && calleeName(child) === name) found = true;
        if (!found) ts.forEachChild(child, visit);
      };
      visit(node);
      return found;
    };
    let windowed: ts.Node | null = null;
    let broken: ts.Node | null = null;
    const visit = (node: ts.Node) => {
      if (ts.isFunctionDeclaration(node) && node.name?.text === "startWindowedSmoke")
        windowed = node;
      if (ts.isVariableDeclaration(node) && node.name.getText() === "broken") broken = node;
      ts.forEachChild(node, visit);
    };
    visit(source);
    expect(windowed && calls(windowed, "startOnHiddenDesktop")).toBe(true);
    expect(broken && calls(broken, "startOnHiddenDesktop")).toBe(true);
  });

  it("阳性对照：各条规则认得出违例", () => {
    const scan = (text: string) => setupLaunchesWithoutQuiet("x.ts", text).map((f) => f.line);
    expect(scan('runSetup(sandbox, pkg.a.setup, ["install", m]);')).toEqual([1]);
    expect(scan('runSetup(sandbox, pkg.a.setup, ["install", m, "--quiet"]);')).toEqual([]);
    expect(scan('spawnSync(join(root, "atm-setup.exe"), ["--repair"], {});')).toEqual([1]);
    expect(scan('run(releaseFile("setup"), ["install", m, ...(f ? ["--quiet"] : [])]);')).toEqual(
      [],
    );
    expect(scan('spawn(setup, ["--uninstall"]);')).toEqual([1]);
    expect(scan('spawnSync(jobRunner, ["--", pkg.a.setup, "install", m]);')).toEqual([1]);
    expect(scan('spawnSync(jobRunner, ["--", pkg.a.setup, "install", m, "--quiet"]);')).toEqual([]);
    // 封装体内原样转发不算；封装的调用点照查。
    expect(
      scan(
        "const inJob = (extra, args) => spawnSync(jobRunner, [...extra, '--', pkg.a.setup, ...args]);\n" +
          'inJob([], ["install", m]);',
      ),
    ).toEqual([2]);
    expect(scan("function runSetup(s, setup, args) { return spawnSync(setup, args); }")).toEqual(
      [],
    );
    expect(scan("function other(setup, args) { return spawnSync(setup, args); }")).toEqual([1]);
    // 别的程序的参数里提到 atm-setup 不算。
    expect(scan('run("cargo", ["build", "-p", "atm-setup"]);')).toEqual([]);

    expect(
      nativeSetupLaunchesWithoutQuiet('Command::new(setup)\n  .arg("--recover")\n  .status()'),
    ).toEqual([1]);
    expect(
      nativeSetupLaunchesWithoutQuiet(
        'Command::new(setup).args(["--recover", "--quiet"]).status()',
      ),
    ).toEqual([]);
    expect(nativeSetupLaunchesWithoutQuiet("// Command::new(setup).status()\nlet x = 1;")).toEqual(
      [],
    );
    expect(nativeSetupLaunchesWithoutQuiet('run_setup(root, &["--recover"], true);')).toEqual([1]);
    expect(
      nativeSetupLaunchesWithoutQuiet('run_setup(root, &["--recover", "--quiet"], true);'),
    ).toEqual([]);
  });

  it("隐藏桌面的命令行按 CommandLineToArgvW 的规则加引号", () => {
    expect(windowsCommandLine("C:/a b/x.exe", ["--background"])).toBe(
      '"C:/a b/x.exe" --background',
    );
    expect(windowsCommandLine("x.exe", [])).toBe("x.exe");
    expect(windowsCommandLine("x.exe", ["", 'say "hi"', "C:\\dir\\"])).toBe(
      'x.exe "" "say \\"hi\\"" C:\\dir\\',
    );
    expect(windowsCommandLine("x.exe", ["C:\\a b\\"])).toBe('x.exe "C:\\a b\\\\"');
  });
});
