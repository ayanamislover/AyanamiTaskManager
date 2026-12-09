import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import ts from "typescript";

/**
 * ADR-018 第 5 节的两条 TS 字面量守卫与迁移期棘轮。纯函数放在这里，用例与阳性对照共用同一套实现。
 *
 * - 中文检查：生产代码的字符串字面量、模板字符串各段、JSX 文本与属性值里不得有汉字或全角标点。
 * - 可见位置检查：JSX 文本、点名的 JSX 属性与对象属性、notify / dialogs.confirm / dialogs.prompt / new Error
 *   的参数，不得是含字母或汉字的裸字面量。
 *
 * 用 TypeScript 编译器 API 遍历 AST：注释不是节点，天然不扫。
 */

export const repositoryRoot = process.cwd();

/** 汉字与全角标点（CJK 符号与标点、全角 ASCII）。必须带 u 标志。 */
export const CJK = new RegExp("[\\p{Script=Han}\\u3000-\\u303F\\uFF01-\\uFF5E]", "u");
const LETTER = /\p{L}/u;
/**
 * 内部不变量的错误码（`new Error("ATM_DIALOG_PROVIDER_MISSING")`）。只在 `new Error(...)` 的参数位置放行，
 * 且必须带下划线、全大写：评审 r1 P2-02——全大写本身证明不了是机器标识，`<button>DELETE</button>`、
 * `aria-label="CLOSE"`、`{ label: "RESTORE" }` 照样报。确需原样显示的专名进 `fixed.ts`。
 */
const ERROR_CODE = /^[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+$/u;

export const VISIBLE_NAMES = new Set([
  "aria-label",
  "title",
  "placeholder",
  "alt",
  "label",
  "description",
  "text",
  "message",
  "confirmLabel",
  "cancelLabel",
]);

export type Finding = { file: string; line: number; kind: "cjk" | "bare"; text: string };

const CATALOG_ZH = "packages/ui/src/i18n/zh-CN/";
const CATALOG_EN = "packages/ui/src/i18n/en/";
const FIXED = "packages/ui/src/i18n/fixed.ts";

/** 中文检查豁免：中文目录与专名表。英文目录不豁免。 */
export function cjkExempt(file: string): boolean {
  return file.startsWith(CATALOG_ZH) || file === FIXED;
}

/** 可见位置检查豁免：两份目录与专名表整体不扫。 */
export function bareExempt(file: string): boolean {
  return file.startsWith(CATALOG_ZH) || file.startsWith(CATALOG_EN) || file === FIXED;
}

function lineOf(source: ts.SourceFile, node: ts.Node): number {
  return source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1;
}

function literalTexts(node: ts.Node): string[] {
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return [node.text];
  if (ts.isTemplateExpression(node)) {
    return [node.head.text, ...node.templateSpans.map((span) => span.literal.text)];
  }
  return [];
}

/**
 * 一个表达式「直接」给出的字面量：穿过括号、条件、`??` / `||` / `&&` / `+`、模板字符串与 JSX 表达式容器，
 * 不进函数调用（`t.x(...)` 的参数不是可见文字）。
 */
function visibleLiterals(node: ts.Node | undefined): ts.Node[] {
  if (!node) return [];
  if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node)) {
    return visibleLiterals(node.expression);
  }
  if (ts.isJsxExpression(node)) return visibleLiterals(node.expression);
  if (ts.isConditionalExpression(node)) {
    return [...visibleLiterals(node.whenTrue), ...visibleLiterals(node.whenFalse)];
  }
  if (ts.isBinaryExpression(node)) {
    const op = node.operatorToken.kind;
    if (
      op === ts.SyntaxKind.QuestionQuestionToken ||
      op === ts.SyntaxKind.BarBarToken ||
      op === ts.SyntaxKind.AmpersandAmpersandToken ||
      op === ts.SyntaxKind.PlusToken
    ) {
      return [...visibleLiterals(node.left), ...visibleLiterals(node.right)];
    }
    return [];
  }
  return literalTexts(node).length > 0 ? [node] : [];
}

function isBare(text: string): boolean {
  const trimmed = text.trim();
  return LETTER.test(trimmed);
}

function propertyName(name: ts.PropertyName | ts.JsxAttributeName): string | null {
  if (ts.isIdentifier(name) || ts.isStringLiteral(name)) return name.text;
  if (ts.isJsxNamespacedName(name)) return `${name.namespace.text}:${name.name.text}`;
  return null;
}

/** `notify(…)`、`dialogs.confirm(…)`、`dialogs.prompt(…)`。 */
function isVisibleCall(node: ts.CallExpression): boolean {
  const callee = node.expression;
  if (ts.isIdentifier(callee)) return callee.text === "notify";
  if (ts.isPropertyAccessExpression(callee)) {
    const method = callee.name.text;
    if (method === "notify") return true;
    return (
      (method === "confirm" || method === "prompt") &&
      ts.isIdentifier(callee.expression) &&
      callee.expression.text === "dialogs"
    );
  }
  return false;
}

export function scanSource(file: string, text: string): Finding[] {
  const source = ts.createSourceFile(
    file,
    text,
    ts.ScriptTarget.Latest,
    true,
    file.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
  );
  const findings: Finding[] = [];
  const checkCjk = !cjkExempt(file);
  const checkBare = !bareExempt(file);
  const report = (node: ts.Node, kind: Finding["kind"], value: string) =>
    findings.push({ file, line: lineOf(source, node), kind, text: value.trim().slice(0, 60) });
  const bare = (nodes: ts.Node[], allowErrorCode = false) => {
    for (const node of nodes) {
      for (const value of literalTexts(node)) {
        if (allowErrorCode && ERROR_CODE.test(value.trim())) continue;
        if (isBare(value)) report(node, "bare", value);
      }
    }
  };

  const visit = (node: ts.Node) => {
    if (checkCjk) {
      if (ts.isJsxText(node)) {
        if (CJK.test(node.text)) report(node, "cjk", node.text);
      } else if (ts.isTemplateExpression(node)) {
        for (const value of literalTexts(node)) if (CJK.test(value)) report(node, "cjk", value);
      } else if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
        if (CJK.test(node.text)) report(node, "cjk", node.text);
      }
    }
    if (checkBare) {
      if (ts.isJsxText(node) && isBare(node.text)) report(node, "bare", node.text);
      // `<button>{"Settings"}</button>`：子节点位置的表达式容器与 JSX 文本同样可见。
      if (
        ts.isJsxExpression(node) &&
        (ts.isJsxElement(node.parent) || ts.isJsxFragment(node.parent))
      ) {
        bare(visibleLiterals(node.expression));
      }
      if (ts.isJsxAttribute(node)) {
        const name = propertyName(node.name);
        if (name && VISIBLE_NAMES.has(name)) bare(visibleLiterals(node.initializer));
      }
      if (ts.isPropertyAssignment(node)) {
        const name = propertyName(node.name);
        if (name && VISIBLE_NAMES.has(name)) bare(visibleLiterals(node.initializer));
      }
      if (ts.isCallExpression(node) && isVisibleCall(node)) {
        bare(node.arguments.flatMap((argument) => visibleLiterals(argument)));
      }
      if (
        ts.isNewExpression(node) &&
        ts.isIdentifier(node.expression) &&
        node.expression.text === "Error" &&
        file.startsWith("packages/ui/src/")
      ) {
        bare(
          (node.arguments ?? []).flatMap((argument) => visibleLiterals(argument)),
          true,
        );
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return findings;
}

// —— 扫描面 ——

export const SCAN_ROOT = "packages/ui/src";
export const EXTRA_FILES = ["apps/desktop/src/renderer.tsx"];

function walk(dir: string, out: string[]): void {
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) walk(path, out);
    else if (/\.(ts|tsx)$/u.test(entry) && !entry.endsWith(".d.ts")) out.push(path);
  }
}

/** 扫描面里的全部文件（相对仓库根、`/` 分隔、排序）。`root` 可换掉，阳性对照用。 */
export function scanFiles(root = SCAN_ROOT, extra = EXTRA_FILES): string[] {
  const files: string[] = [];
  const absolute = join(repositoryRoot, root);
  if (existsSync(absolute)) walk(absolute, files);
  return [
    ...files.map((path) => relative(repositoryRoot, path).replaceAll("\\", "/")),
    ...extra.filter((file) => existsSync(join(repositoryRoot, file))),
  ].sort();
}

/** 扫描面自检：文件够多、点名的文件都在。防止扫描根被改错或移走之后永远是绿的。 */
export const NAMED_FILES = [
  "packages/ui/src/features/settings.tsx",
  "packages/ui/src/shell/sidebar.tsx",
  "packages/ui/src/components/atm-dialogs.tsx",
  "packages/ui/src/presentation.tsx",
  "apps/desktop/src/renderer.tsx",
];

export function surfaceProblems(files: readonly string[]): string[] {
  const problems: string[] = [];
  if (files.length < 60) problems.push(`only ${files.length} files scanned`);
  for (const file of NAMED_FILES) if (!files.includes(file)) problems.push(`not scanned: ${file}`);
  return problems;
}

export function read(file: string): string {
  return readFileSync(join(repositoryRoot, file), "utf8");
}

/** 有违规的文件（不看待办清单）。 */
export function offendingFiles(files: readonly string[]): Map<string, Finding[]> {
  const result = new Map<string, Finding[]>();
  for (const file of files) {
    const findings = scanSource(file, read(file));
    if (findings.length > 0) result.set(file, findings);
  }
  return result;
}

// —— 迁移期棘轮 ——

export const PENDING_FILE = "packages/ui/test/i18n-pending.json";
export const INITIAL_PENDING_FILE = "packages/ui/test/i18n-pending.initial.json";

export function parseList(text: string): string[] {
  const value: unknown = JSON.parse(text);
  if (!Array.isArray(value) || !value.every((entry) => typeof entry === "string")) {
    throw new Error("the pending list must be a JSON array of paths");
  }
  return value as string[];
}

export function sha256(text: string): string {
  return createHash("sha256").update(text.replaceAll("\r\n", "\n")).digest("hex");
}

/** 清单自身的规则：存在、不重复、排序、仍有违规、在初始清单里。返回问题（空 = 通过）。 */
export function ratchetProblems(
  pending: readonly string[],
  initial: readonly string[],
  offending: ReadonlySet<string>,
  exists: (file: string) => boolean,
): string[] {
  const problems: string[] = [];
  const seen = new Set<string>();
  pending.forEach((file, index) => {
    if (seen.has(file)) problems.push(`duplicate: ${file}`);
    seen.add(file);
    if (index > 0 && pending[index - 1]! >= file) problems.push(`not sorted at: ${file}`);
    if (!exists(file)) problems.push(`missing: ${file}`);
    else if (!offending.has(file)) problems.push(`already clean, remove it: ${file}`);
    if (!initial.includes(file)) problems.push(`not in the initial list: ${file}`);
  });
  return problems;
}

/** 相对基线的集合差：当前清单必须是基线清单的子集（已迁出的文件不得加回）。 */
export function addedSinceBaseline(pending: readonly string[], baseline: readonly string[]) {
  return pending.filter((file) => !baseline.includes(file));
}

export type Baseline =
  | { kind: "list"; ref: string; list: string[] }
  /** 基线提交的树里确定没有清单（引入棘轮的那一个提交 / PR）：以初始清单为基线。 */
  | { kind: "initial"; ref: string }
  /** 基线引用解析不出（浅检出缺父提交、目标分支没拉）。 */
  | { kind: "unresolved"; ref: string; why: string }
  /** 引用在，但列树、读文件或解析清单失败：不能当成「没有清单」。 */
  | { kind: "unreadable"; ref: string; why: string };

export type GitRunner = (args: string[]) => string;

const runGit: GitRunner = (args) =>
  execFileSync("git", args, {
    cwd: repositoryRoot,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });

/**
 * 是不是 CI：`CI` 为 `1` / `true`（不分大小写；发布验证工作流与 release.ts 设的是 `CI=1`），
 * 或 `GITHUB_ACTIONS=true`。
 */
export function isCi(env: NodeJS.ProcessEnv = process.env): boolean {
  const ci = env.CI?.trim().toLowerCase();
  return ci === "1" || ci === "true" || env.GITHUB_ACTIONS?.trim().toLowerCase() === "true";
}

/**
 * 基线：PR 取目标分支（`GITHUB_BASE_REF`），CI 的 push / 手动触发取 `HEAD^1`，本地取 `origin/main`。
 */
export function baselineRef(env: NodeJS.ProcessEnv = process.env): string {
  if (env.GITHUB_BASE_REF) return `origin/${env.GITHUB_BASE_REF}`;
  if (isCi(env)) return "HEAD^1";
  return "origin/main";
}

const reason = (error: unknown) =>
  error instanceof Error ? error.message.split("\n")[0]! : String(error);

/**
 * 读基线清单。只有「引用解析得出、`git ls-tree` 成功且确定没有这个路径」才回退初始清单；
 * 其余任何失败都如实报成 unresolved / unreadable，由 {@link baselineVerdict} 决定报红还是跳过。
 */
export function readBaseline(ref: string, git: GitRunner = runGit): Baseline {
  try {
    git(["rev-parse", "--verify", "--quiet", `${ref}^{commit}`]);
  } catch (error) {
    return {
      kind: "unresolved",
      ref,
      why: `${ref} does not resolve to a commit (${reason(error)})`,
    };
  }
  let listing: string;
  try {
    listing = git(["ls-tree", "--full-tree", ref, "--", PENDING_FILE]);
  } catch (error) {
    return { kind: "unreadable", ref, why: `cannot list ${ref}: ${reason(error)}` };
  }
  if (listing.trim() === "") return { kind: "initial", ref };
  try {
    return { kind: "list", ref, list: parseList(git(["show", `${ref}:${PENDING_FILE}`])) };
  } catch (error) {
    return { kind: "unreadable", ref, why: `cannot read ${ref}:${PENDING_FILE}: ${reason(error)}` };
  }
}

export type BaselineVerdict =
  | { action: "check"; ref: string; list: readonly string[] }
  | { action: "skip"; why: string }
  | { action: "fail"; why: string };

/** CI 上取不到或读不出基线直接报红；本地明确跳过并给出原因。 */
export function baselineVerdict(
  baseline: Baseline,
  initial: readonly string[],
  env: NodeJS.ProcessEnv = process.env,
): BaselineVerdict {
  if (baseline.kind === "list") return { action: "check", ref: baseline.ref, list: baseline.list };
  if (baseline.kind === "initial") return { action: "check", ref: baseline.ref, list: initial };
  const why = `i18n ratchet baseline ${baseline.kind}: ${baseline.why}`;
  return isCi(env) ? { action: "fail", why } : { action: "skip", why };
}
