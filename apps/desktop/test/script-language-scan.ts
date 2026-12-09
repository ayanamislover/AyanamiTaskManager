import ts from "typescript";

/**
 * ADR-018 第 6 节：驱动真实宿主、安装器或 CLI 的脚本按**启动点**钉语言（评审 r1 P2-01：不能按文件放行）。
 *
 * 规则 1（环境对象）：带 `ATM3_DATA_DIR` 的对象字面量必须是 `withLanguage(...)` 的参数，或者先赋给变量 X、
 * 同一作用域里 `withLanguage(X, ...)` 处理的正是这个 X。
 *
 * 规则 2（启动点）：每个 `spawn` / `spawnSync` / `execFile` / `execFileSync` 调用先看目标：
 * - 明确是别的程序（字面量 `"git"`、`"powershell.exe"`、`process.execPath`、`resolveSystemTool(...)`、
 *   `process.env.ComSpec`）就跳过；
 * - 目标是形参时，看本文件里这个函数的每个调用点传进来的实参；都是别的程序就跳过；
 * - 其余（字面量里点名三个程序，或解析不出的 `executable`、`host.executable`、`launch.command`）
 *   一律当作产品启动，它的 `env` 必须「钉过」：
 *   - `withLanguage(...)` 或已核实的公共构造函数（`BUILDERS`）的调用结果；
 *   - 本文件里函数体调用了 withLanguage 的函数 / 方法的调用结果（例如 install-drill 的 `sandbox.env()`）；
 *   - 局部变量：按它的初始值判断；形参：按默认值判断，没有默认值视为由调用方负责（调用方的环境另有规则 1）；
 *   - 属性访问（`host.env`、`input.env`）视为由构造它的地方负责。
 *   没给 `env`（继承 `process.env`）、`process.env`、`{ ...process.env, ... }` 都算没钉。
 */

export const PROGRAMS = /(?:^|[\\/"'`])(?:AyanamiTaskManager|atm-setup|atm)\.exe\b/u;
const SPAWNS = new Set(["spawn", "spawnSync", "execFile", "execFileSync"]);

export type Finding = { line: number; rule: "environment" | "launch"; text: string };

function calleeName(call: ts.CallExpression): string | null {
  const callee = call.expression;
  if (ts.isIdentifier(callee)) return callee.text;
  if (ts.isPropertyAccessExpression(callee)) return callee.name.text;
  return null;
}

function callsTo(node: ts.Node, name: string): ts.CallExpression[] {
  const found: ts.CallExpression[] = [];
  const visit = (child: ts.Node) => {
    if (ts.isCallExpression(child) && calleeName(child) === name) found.push(child);
    ts.forEachChild(child, visit);
  };
  visit(node);
  return found;
}

function scopeOf(node: ts.Node): ts.Node {
  for (let at = node.parent; at; at = at.parent) {
    if (ts.isFunctionLike(at) || ts.isSourceFile(at)) return at;
  }
  return node.getSourceFile();
}

function lineOf(node: ts.Node): number {
  const source = node.getSourceFile();
  return source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1;
}

function unwrap(node: ts.Expression): ts.Expression {
  let at = node;
  while (
    ts.isParenthesizedExpression(at) ||
    ts.isAsExpression(at) ||
    ts.isNonNullExpression(at) ||
    ts.isSatisfiesExpression(at)
  ) {
    at = at.expression;
  }
  return at;
}

/** 名字在本文件里的声明：变量（含初始值）、形参（含默认值）、函数 / 方法。 */
type Declaration =
  | { kind: "variable"; init: ts.Expression | undefined }
  | { kind: "parameter"; param: ts.ParameterDeclaration; fn: ts.SignatureDeclaration }
  | { kind: "function"; body: ts.Node };

function declarationOf(name: string, from: ts.Node): Declaration | null {
  for (let scope: ts.Node | undefined = from; scope; scope = scope.parent) {
    if (ts.isFunctionLike(scope)) {
      const param = scope.parameters.find((p) => ts.isIdentifier(p.name) && p.name.text === name);
      if (param) return { kind: "parameter", param, fn: scope };
    }
    let found: Declaration | null = null;
    const visit = (child: ts.Node) => {
      if (found) return;
      if (child !== scope && (ts.isFunctionLike(child) || ts.isClassLike(child))) {
        // 只看这一层作用域直接声明的名字，函数体之外的声明再往外找。
        if (ts.isFunctionDeclaration(child) && child.name?.text === name && child.body) {
          found = { kind: "function", body: child.body };
        }
        if (ts.isClassDeclaration(child)) {
          for (const member of child.members) {
            if (
              ts.isMethodDeclaration(member) &&
              ts.isIdentifier(member.name) &&
              member.name.text === name &&
              member.body
            ) {
              found = { kind: "function", body: member.body };
            }
          }
        }
        return;
      }
      if (
        ts.isVariableDeclaration(child) &&
        ts.isObjectBindingPattern(child.name) &&
        child.initializer &&
        child.name.elements.some((e) => ts.isIdentifier(e.name) && e.name.text === name)
      ) {
        // `const { env, decoy } = decoyEnvironment(...)`：按产出它的那个调用判断。
        found = { kind: "variable", init: child.initializer };
        return;
      }
      if (
        ts.isVariableDeclaration(child) &&
        ts.isIdentifier(child.name) &&
        child.name.text === name
      ) {
        const init = child.initializer && unwrap(child.initializer);
        found =
          init && (ts.isArrowFunction(init) || ts.isFunctionExpression(init))
            ? { kind: "function", body: init.body }
            : { kind: "variable", init };
        return;
      }
      ts.forEachChild(child, visit);
    };
    ts.forEachChild(scope, visit);
    if (found) return found;
  }
  return null;
}

// —— 目标 ——

type Target = "other" | "product";

function isOtherProgram(expr: ts.Expression): boolean | null {
  const node = unwrap(expr);
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
    return !PROGRAMS.test(`"${node.text}"`);
  }
  const text = node.getText();
  if (PROGRAMS.test(text)) return false;
  if (ts.isConditionalExpression(node)) {
    return targetOf(node.whenTrue) === "other" && targetOf(node.whenFalse) === "other"
      ? true
      : null;
  }
  // `join(target, "debug", "atm-core-e2e.exe")`：路径里点名的是别的程序。
  if (ts.isCallExpression(node) && literalsIn(node).some((value) => /\.exe$/iu.test(value))) {
    return true;
  }
  if (text === "process.execPath") return true;
  if (ts.isCallExpression(node) && calleeName(node) === "resolveSystemTool") return true;
  if (
    ts.isBinaryExpression(node) &&
    node.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken &&
    node.left.getText() === "process.env.ComSpec"
  ) {
    return true;
  }
  return null;
}

function literalsIn(node: ts.Node): string[] {
  const found: string[] = [];
  const visit = (child: ts.Node) => {
    if (ts.isStringLiteral(child) || ts.isNoSubstitutionTemplateLiteral(child))
      found.push(child.text);
    ts.forEachChild(child, visit);
  };
  visit(node);
  return found;
}

function targetOf(expr: ts.Expression, depth = 0): Target {
  const known = isOtherProgram(expr);
  if (known === true) return "other";
  if (known === false || depth > 2) return "product";
  const node = unwrap(expr);
  if (!ts.isIdentifier(node)) return "product";
  const declaration = declarationOf(node.text, node);
  if (declaration?.kind === "variable" && declaration.init) {
    return targetOf(declaration.init, depth + 1);
  }
  if (declaration?.kind === "parameter") {
    const index = declaration.fn.parameters.indexOf(declaration.param);
    const name = functionName(declaration.fn);
    if (!name) return "product";
    const sites = callsTo(node.getSourceFile(), name).filter((site) => site !== node.parent);
    if (sites.length === 0) return "product";
    return sites.every((site) => {
      const argument = site.arguments[index];
      return argument !== undefined && targetOf(argument, depth + 1) === "other";
    })
      ? "other"
      : "product";
  }
  return "product";
}

function functionName(fn: ts.SignatureDeclaration): string | null {
  if ((ts.isFunctionDeclaration(fn) || ts.isMethodDeclaration(fn)) && fn.name) {
    return ts.isIdentifier(fn.name) ? fn.name.text : null;
  }
  const parent = fn.parent;
  if (parent && ts.isVariableDeclaration(parent) && ts.isIdentifier(parent.name)) {
    return parent.name.text;
  }
  return null;
}

// —— 环境 ——

type EnvState = "pinned" | "delegated" | "raw";

function envState(
  expr: ts.Expression | undefined,
  builders: ReadonlySet<string>,
  depth = 0,
): EnvState {
  if (!expr) return "raw";
  const node = unwrap(expr);
  if (depth > 4) return "raw";
  if (ts.isCallExpression(node)) {
    const name = calleeName(node);
    if (name === "withLanguage" || (name && builders.has(name))) return "pinned";
    if (name) {
      const declaration = declarationOf(name, node);
      if (
        declaration?.kind === "function" &&
        ["withLanguage", ...builders].some((pin) => callsTo(declaration.body, pin).length > 0)
      ) {
        return "pinned";
      }
    }
    return "raw";
  }
  if (ts.isIdentifier(node)) {
    const declaration = declarationOf(node.text, node);
    if (!declaration) return "raw";
    if (declaration.kind === "variable") return envState(declaration.init, builders, depth + 1);
    if (declaration.kind === "parameter") {
      return declaration.param.initializer
        ? envState(declaration.param.initializer, builders, depth + 1)
        : "delegated";
    }
    return "raw";
  }
  if (ts.isPropertyAccessExpression(node)) {
    return node.getText() === "process.env" ? "raw" : "delegated";
  }
  if (ts.isObjectLiteralExpression(node)) {
    // `{ ...pinned, ...launch.env, X: "1" }`：靠展开的来源决定；没有任何展开就是一份不带语言的新环境。
    const spreads = node.properties
      .filter(ts.isSpreadAssignment)
      .map((spread) => envState(spread.expression, builders, depth + 1));
    if (spreads.length === 0 || spreads.includes("raw")) return "raw";
    return spreads.includes("pinned") ? "pinned" : "delegated";
  }
  if (ts.isConditionalExpression(node)) {
    const a = envState(node.whenTrue, builders, depth + 1);
    const b = envState(node.whenFalse, builders, depth + 1);
    return a === "raw" || b === "raw"
      ? "raw"
      : a === "pinned" && b === "pinned"
        ? "pinned"
        : "delegated";
  }
  return "raw";
}

function optionsOf(call: ts.CallExpression): ts.ObjectLiteralExpression | null {
  for (const argument of call.arguments.slice(1)) {
    const node = unwrap(argument);
    if (ts.isObjectLiteralExpression(node)) return node;
  }
  return null;
}

function envProperty(options: ts.ObjectLiteralExpression | null): ts.Expression | undefined {
  if (!options) return undefined;
  for (const property of options.properties) {
    if (ts.isPropertyAssignment(property) && property.name.getText() === "env") {
      return property.initializer;
    }
    if (ts.isShorthandPropertyAssignment(property) && property.name.text === "env") {
      return property.name;
    }
  }
  return undefined;
}

export function scanScript(source: ts.SourceFile, builders: ReadonlySet<string>): Finding[] {
  const findings: Finding[] = [];
  const visit = (node: ts.Node) => {
    if (
      ts.isObjectLiteralExpression(node) &&
      node.properties.some(
        (property) =>
          ts.isPropertyAssignment(property) &&
          ts.isIdentifier(property.name) &&
          property.name.text === "ATM3_DATA_DIR",
      ) &&
      !environmentPinned(node)
    ) {
      findings.push({ line: lineOf(node), rule: "environment", text: "ATM3_DATA_DIR" });
    }
    if (ts.isCallExpression(node) && SPAWNS.has(calleeName(node) ?? "")) {
      const target = node.arguments[0];
      if (target && targetOf(target) === "product") {
        const state = envState(envProperty(optionsOf(node)), builders);
        if (state === "raw") {
          findings.push({
            line: lineOf(node),
            rule: "launch",
            text: target.getText().slice(0, 60),
          });
        }
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return findings;
}

function environmentPinned(object: ts.ObjectLiteralExpression): boolean {
  // 直接是 withLanguage 的参数（中间只隔括号、断言）。
  let at: ts.Node = object;
  while (
    at.parent &&
    (ts.isParenthesizedExpression(at.parent) ||
      ts.isAsExpression(at.parent) ||
      ts.isSatisfiesExpression(at.parent))
  ) {
    at = at.parent;
  }
  if (ts.isCallExpression(at.parent) && calleeName(at.parent) === "withLanguage") return true;
  // 赋给变量 X，同一作用域里 withLanguage(X, ...) 处理的正是它。
  if (ts.isVariableDeclaration(at.parent) && ts.isIdentifier(at.parent.name)) {
    const name = at.parent.name.text;
    return callsTo(scopeOf(at.parent), "withLanguage").some((call) => {
      const first = call.arguments[0] && unwrap(call.arguments[0]);
      if (!first) return false;
      if (ts.isIdentifier(first)) return first.text === name;
      // `withLanguage({ ...inherited, ...own })`：X 被展开进参数对象。
      return (
        ts.isObjectLiteralExpression(first) &&
        first.properties.some(
          (property) =>
            ts.isSpreadAssignment(property) &&
            ts.isIdentifier(unwrap(property.expression)) &&
            unwrap(property.expression).getText() === name,
        )
      );
    });
  }
  return false;
}
