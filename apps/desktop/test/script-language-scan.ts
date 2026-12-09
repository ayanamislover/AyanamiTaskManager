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
 *   一律当作产品启动，它的 `env` 必须「钉过」（评审 r2 R2-P2-01 收紧）：
 *   - `withLanguage(...)` 或已核实的公共构造函数（`builders`）的调用结果；
 *   - 本地函数 / 方法的调用结果：它的**每一个 return** 都钉过（函数里别处调一次 withLanguage 不算）；
 *   - 局部变量按初始值、解构按产出对象里的同名属性、属性访问按产出对象的属性值判断；
 *   - 形参按本文件里每个调用点传进来的值判断，没传的按默认值；
 *   - 启动封装（`wrappers`）的形参与载体类型（`carriers`）的 `.env` 视为已检查：封装的每个调用点另按启动点检查，
 *     载体在本文件里构造时的 `env` 由 `carrierProblems` 检查；
 *   - 对象字面量从后往前看：后写的展开 / 属性覆盖先写的；
 *   - `options` 可以是直接写的对象，也可以是初始值为对象的局部变量。
 *   没给 `env`（继承 `process.env`）、`process.env`、最后一个来源没钉的对象、解析不出的属性都算没钉。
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

/** 只认 `name(...)` 形式的调用（`probe.start()` 这类同名方法不是这个函数的调用点）。 */
function directCallsTo(node: ts.Node, name: string): ts.CallExpression[] {
  return callsTo(node, name).filter((call) => ts.isIdentifier(call.expression));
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
    ts.isSatisfiesExpression(at) ||
    ts.isAwaitExpression(at)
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

/**
 * 公共的东西（评审 r2 R2-P2-01）：
 * - `builders`：跨文件的环境构造函数，用例核实函数体调用了 withLanguage；
 * - `wrappers`：启动封装（`startSmokeHost(options)` 的 `options.env`、`run(cmd, args, env)` 的第三个参数）。
 *   它们的每个调用点都按启动点检查；封装内部读这个形参（`input.env`）视为已检查；
 * - `carriers`：只由封装或已钉环境构造的类型（`SmokeHost`、budget-measure 的 `Host`），
 *   其 `.env` 视为已检查；用例核实这些类型在本文件里构造时的 `env` 都钉过。
 */
export type Wrapper = { module: string; name: string; arg: number; prop?: string };
export type ScanConfig = {
  builders: ReadonlySet<string>;
  wrappers: readonly Wrapper[];
  carriers: ReadonlySet<string>;
  /** 跨文件、返回带 `env` 的对象的函数（`prepareSandbox`、`decoyEnvironment`）：用例核实返回对象的 env 钉过。 */
  producers: ReadonlySet<string>;
};

type EnvState = "pinned" | "accepted" | "raw";

const worst = (states: EnvState[]): EnvState =>
  states.length === 0 || states.includes("raw")
    ? "raw"
    : states.includes("accepted")
      ? "accepted"
      : "pinned";

/** 函数体里（不进嵌套函数）所有 `return` 的表达式；箭头函数的表达式体本身。 */
function returnsOf(body: ts.Node): ts.Expression[] {
  if (!ts.isBlock(body)) return [body as ts.Expression];
  const found: ts.Expression[] = [];
  const visit = (child: ts.Node) => {
    if (ts.isFunctionLike(child) || ts.isClassLike(child)) return;
    if (ts.isReturnStatement(child) && child.expression) found.push(child.expression);
    ts.forEachChild(child, visit);
  };
  ts.forEachChild(body, visit);
  return found;
}

function wrapperOf(fn: ts.SignatureDeclaration, config: ScanConfig): Wrapper | null {
  const name = functionName(fn);
  return config.wrappers.find((wrapper) => wrapper.name === name) ?? null;
}

/** 对象字面量里某个属性的值（后写的覆盖先写的；展开里的同名属性按展开来源判断）。 */
function propertyState(
  object: ts.ObjectLiteralExpression,
  name: string,
  config: ScanConfig,
  depth: number,
): EnvState | null {
  for (const property of [...object.properties].reverse()) {
    if (ts.isPropertyAssignment(property) && property.name.getText() === name) {
      return envState(property.initializer, config, depth + 1);
    }
    if (ts.isShorthandPropertyAssignment(property) && property.name.text === name) {
      return envState(property.name, config, depth + 1);
    }
  }
  return null;
}

/** 一个产出对象的表达式里 `.env`（或别的属性）的状态：对象字面量，或返回对象字面量的本地函数调用。 */
function memberState(
  producer: ts.Expression | undefined,
  name: string,
  config: ScanConfig,
  depth: number,
): EnvState {
  if (!producer || depth > 16) return "raw";
  const node = unwrap(producer);
  if (ts.isObjectLiteralExpression(node)) return propertyState(node, name, config, depth) ?? "raw";
  if (ts.isCallExpression(node)) {
    const callee = calleeName(node);
    if (callee && config.producers.has(callee) && name === "env") return "pinned";
    const declaration = callee ? declarationOf(callee, node) : null;
    if (declaration?.kind !== "function") return "raw";
    return worst(returnsOf(declaration.body).map((r) => memberState(r, name, config, depth + 1)));
  }
  if (ts.isIdentifier(node)) {
    const declaration = declarationOf(node.text, node);
    if (declaration?.kind === "variable")
      return memberState(declaration.init, name, config, depth + 1);
    if (declaration?.kind === "parameter") {
      return parameterMemberState(declaration.param, declaration.fn, name, config, depth);
    }
    return "raw";
  }
  return "raw";
}

/**
 * 形参的属性（`box.env`）：启动封装的形参与载体类型视为已检查；否则看本文件里每个调用点
 * 传进来的那个对象的同名属性。
 */
function parameterMemberState(
  param: ts.ParameterDeclaration,
  fn: ts.SignatureDeclaration,
  name: string,
  config: ScanConfig,
  depth: number,
): EnvState {
  const wrapper = wrapperOf(fn, config);
  const index = fn.parameters.indexOf(param);
  if (wrapper && wrapper.arg === index && wrapper.prop === name) return "accepted";
  const type = typeName(param);
  if (type && config.carriers.has(type) && name === "env") return "accepted";
  const fnName = functionName(fn);
  const sites = fnName ? directCallsTo(fn.getSourceFile(), fnName) : [];
  if (sites.length === 0) return "raw";
  return worst(
    sites.map((site) => {
      const argument = site.arguments[index];
      return argument === undefined ? "raw" : memberState(argument, name, config, depth + 1);
    }),
  );
}

function typeName(param: ts.ParameterDeclaration): string | null {
  const type = param.type;
  return type && ts.isTypeReferenceNode(type) ? type.typeName.getText() : null;
}

/** 形参：封装的形参已在调用点检查；否则看本文件里每个调用点传进来的值，没传的看默认值。 */
function parameterState(
  param: ts.ParameterDeclaration,
  fn: ts.SignatureDeclaration,
  config: ScanConfig,
  depth: number,
): EnvState {
  const wrapper = wrapperOf(fn, config);
  const index = fn.parameters.indexOf(param);
  if (wrapper && wrapper.arg === index && wrapper.prop === undefined) {
    // 调用点没传时用默认值：默认值本身也得钉过。
    return param.initializer ? envState(param.initializer, config, depth + 1) : "accepted";
  }
  const name = functionName(fn);
  const sites = name ? directCallsTo(fn.getSourceFile(), name) : [];
  if (sites.length === 0) {
    return param.initializer ? envState(param.initializer, config, depth + 1) : "raw";
  }
  return worst(
    sites.map((site) => {
      const argument = site.arguments[index];
      if (argument !== undefined) return envState(argument, config, depth + 1);
      return param.initializer ? envState(param.initializer, config, depth + 1) : "raw";
    }),
  );
}

function envState(expr: ts.Expression | undefined, config: ScanConfig, depth = 0): EnvState {
  if (!expr || depth > 16) return "raw";
  const node = unwrap(expr);
  if (ts.isCallExpression(node)) {
    const name = calleeName(node);
    if (name === "withLanguage" || (name && config.builders.has(name))) return "pinned";
    const declaration = name ? declarationOf(name, node) : null;
    // 本地函数：每一个 return 都得是钉过的环境（函数里别处调一次 withLanguage 不算）。
    if (declaration?.kind === "function") {
      return worst(returnsOf(declaration.body).map((r) => envState(r, config, depth + 1)));
    }
    return "raw";
  }
  if (ts.isIdentifier(node)) {
    const declaration = declarationOf(node.text, node);
    if (!declaration) return "raw";
    if (declaration.kind === "variable") {
      // `const { env } = f()`：按 f() 产出的对象里的 env 判断。
      const binding = node.parent && declarationIsBinding(node.text, declaration.init);
      return binding
        ? memberState(declaration.init, node.text, config, depth + 1)
        : envState(declaration.init, config, depth + 1);
    }
    if (declaration.kind === "parameter") {
      return parameterState(declaration.param, declaration.fn, config, depth);
    }
    return "raw";
  }
  if (ts.isPropertyAccessExpression(node)) {
    if (node.getText() === "process.env") return "raw";
    return memberState(node.expression, node.name.text, config, depth + 1);
  }
  if (ts.isObjectLiteralExpression(node)) {
    // 后写的覆盖先写的：从后往前找第一个可能决定 ATM_LANG 的来源。
    for (const property of [...node.properties].reverse()) {
      if (ts.isSpreadAssignment(property)) return envState(property.expression, config, depth + 1);
      if (property.name?.getText() === "ATM_LANG") return "raw";
    }
    return "raw";
  }
  if (ts.isConditionalExpression(node)) {
    return worst([
      envState(node.whenTrue, config, depth + 1),
      envState(node.whenFalse, config, depth + 1),
    ]);
  }
  return "raw";
}

/** `const { a, b } = init` 形式的声明。 */
function declarationIsBinding(name: string, init: ts.Expression | undefined): boolean {
  const declaration = init?.parent;
  return (
    !!declaration &&
    ts.isVariableDeclaration(declaration) &&
    ts.isObjectBindingPattern(declaration.name) &&
    declaration.name.elements.some((e) => ts.isIdentifier(e.name) && e.name.text === name)
  );
}

/** 启动调用的 options：直接写的对象字面量，或初始值是对象字面量的局部变量。 */
function optionsOf(call: ts.CallExpression, from = 1): ts.ObjectLiteralExpression | null {
  for (const argument of call.arguments.slice(from)) {
    let node = unwrap(argument);
    if (ts.isIdentifier(node)) {
      const declaration = declarationOf(node.text, node);
      if (declaration?.kind === "variable" && declaration.init) node = unwrap(declaration.init);
    }
    if (ts.isObjectLiteralExpression(node)) return node;
  }
  return null;
}

function envOfOptions(options: ts.ObjectLiteralExpression | null, config: ScanConfig): EnvState {
  if (!options) return "raw";
  return propertyState(options, "env", config, 0) ?? "raw";
}

function importsFrom(source: ts.SourceFile, name: string, module: string): boolean {
  return source.statements.some(
    (statement) =>
      ts.isImportDeclaration(statement) &&
      ts.isStringLiteral(statement.moduleSpecifier) &&
      statement.moduleSpecifier.text === module &&
      statement.importClause?.namedBindings !== undefined &&
      ts.isNamedImports(statement.importClause.namedBindings) &&
      statement.importClause.namedBindings.elements.some((e) => e.name.text === name),
  );
}

export function scanScript(source: ts.SourceFile, config: ScanConfig): Finding[] {
  const findings: Finding[] = [];
  const wrappers = config.wrappers.filter((w) => importsFrom(source, w.name, w.module));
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
        if (envOfOptions(optionsOf(node), config) === "raw") {
          findings.push({
            line: lineOf(node),
            rule: "launch",
            text: target.getText().slice(0, 60),
          });
        }
      }
    }
    // 启动封装的调用点（别的文件导入来用）。
    if (ts.isCallExpression(node) && ts.isIdentifier(node.expression)) {
      const wrapper = wrappers.find((w) => w.name === (node.expression as ts.Identifier).text);
      if (wrapper) {
        const argument = node.arguments[wrapper.arg];
        const state =
          wrapper.prop === undefined
            ? argument === undefined
              ? "pinned" // 没传：用封装的默认值，默认值在封装自己的文件里检查
              : envState(argument, config)
            : argument === undefined
              ? "raw"
              : memberState(argument, wrapper.prop, config, 0);
        if (state === "raw") {
          findings.push({ line: lineOf(node), rule: "launch", text: `${wrapper.name}(...)` });
        }
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return findings;
}

/** 跨文件的产出函数：它的每个 return 都是对象，且对象的 env 钉过。 */
export function producerProblems(
  source: ts.SourceFile,
  name: string,
  config: ScanConfig,
): number[] {
  const lines: number[] = [];
  let found = false;
  const visit = (node: ts.Node) => {
    if (ts.isFunctionDeclaration(node) && node.name?.text === name && node.body) {
      found = true;
      for (const value of returnsOf(node.body)) {
        const object = unwrap(value);
        const state = ts.isObjectLiteralExpression(object)
          ? propertyState(object, "env", config, 0)
          : null;
        if (state === null || state === "raw") lines.push(lineOf(value));
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  if (!found) lines.push(0);
  return lines;
}

/** 载体类型在本文件里构造时（返回类型或变量类型标注为它的对象字面量），`env` 都要钉过。 */
export function carrierProblems(source: ts.SourceFile, type: string, config: ScanConfig): number[] {
  const lines: number[] = [];
  let constructed = 0;
  const visit = (node: ts.Node) => {
    if (
      (ts.isFunctionDeclaration(node) ||
        ts.isArrowFunction(node) ||
        ts.isMethodDeclaration(node)) &&
      node.type &&
      node.type.getText() === type &&
      node.body
    ) {
      for (const value of returnsOf(node.body)) {
        const object = unwrap(value);
        if (!ts.isObjectLiteralExpression(object)) continue;
        constructed += 1;
        const state = propertyState(object, "env", config, 0);
        if (state === null || state === "raw") lines.push(lineOf(object));
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  if (constructed === 0) lines.push(0);
  return lines;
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
