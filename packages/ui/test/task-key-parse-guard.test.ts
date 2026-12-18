import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";

// WI-01（规格 §2.10、§2.11）：编号的格式由原生服务的 ProjectKeys 决定。同步过的项目里有机器段、`~` 后缀与
// `CODE~<ULID>`，界面与手机端自己按 `-T-` 这类分隔符拼或切编号会错。这条守卫扫当前发行链路里的 TS 生产代码
// （渲染层与它依赖的 client、protocol，手机端与它依赖的 sync-protocol），出现即红，白名单逐次写明理由。
//
// 2.x 的 Node 实现（apps/daemon、packages/storage-sqlite、mcp、cli、agent-dispatch、application、sync）
// 不在发行链路上，3.0 只拿它们生成 2.x 夹具与跨实现对照（docs/architecture.md），不扫。
//
// 判断用 TypeScript 的语法树：只看正则字面量、`RegExp(...)` / `new RegExp(...)` 的模式、字符串与模板字符串，
// 注释天然不算。
// - 正则里出现 `-T-`、`-[DR]-`、`-(?:T|D|R)-` 这类分隔符：在解析编号。`RegExp` 构造的模式取第一个实参里
//   能静态看出的文字（字符串、模板、`String.raw`、`+` 拼接；变量部分当作占位），按正则同样检查（评审第 5 轮 P2-03）。
// - 字符串或模板片段以分隔符开头或结尾（`"-T-"`、`` `${code}-T-${n}` ``、`` `${code}-RR-` ``）：在拼或切编号。
//   完整的示例编号（`"ATM-T-0547"`）不算：那是数据，不是拼法。

const roots = [
  "packages/ui/src",
  "packages/client/src",
  "packages/protocol/src",
  "packages/sync-protocol/src",
  "apps/mobile/src",
].map((root) => join(process.cwd(), root));

const LETTERS = "(?:T|D|R|B|RR|RS)";
const REGEX_SEPARATOR = new RegExp(
  [`-${LETTERS}-`, "-\\[[A-Z]+\\]-", "-\\((?:\\?:)?[A-Z]{1,2}(?:\\|[A-Z]{1,2})+\\)-"].join("|"),
  "u",
);
const TEXT_SEPARATOR = new RegExp(`^-${LETTERS}-|-${LETTERS}-$`, "u");

function scriptKind(file: string): ts.ScriptKind {
  return file.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
}

/** `RegExp(p, …)`、`new RegExp(p, …)`（含 `globalThis.RegExp`）的模式里能静态看出的文字；不是这种调用时为 undefined。 */
function regExpPattern(node: ts.Node): string | undefined {
  if (!ts.isNewExpression(node) && !ts.isCallExpression(node)) return undefined;
  const callee = node.expression;
  const named =
    (ts.isIdentifier(callee) && callee.text === "RegExp") ||
    (ts.isPropertyAccessExpression(callee) && callee.name.text === "RegExp");
  const first = node.arguments?.[0];
  if (!named || !first) return undefined;
  return staticText(first);
}

/** 表达式里能静态看出的文字：变量部分换成占位 `§`。 */
function staticText(node: ts.Expression): string {
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return node.text;
  if (ts.isTemplateExpression(node))
    return [node.head.text, ...node.templateSpans.map((span) => `§${span.literal.text}`)].join("");
  if (ts.isTaggedTemplateExpression(node)) {
    const template = node.template;
    return ts.isNoSubstitutionTemplateLiteral(template)
      ? (template.rawText ?? template.text)
      : [
          template.head.rawText ?? template.head.text,
          ...template.templateSpans.map((span) => `§${span.literal.rawText ?? span.literal.text}`),
        ].join("");
  }
  if (ts.isParenthesizedExpression(node)) return staticText(node.expression);
  if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.PlusToken)
    return staticText(node.left) + staticText(node.right);
  return "§";
}

/** 每一次拼或切编号：`文件:行: 那个字面量（或整段模板）的原文`。 */
export function keyShapes(files: Record<string, string>): string[] {
  const found: string[] = [];
  for (const [file, source] of Object.entries(files)) {
    const sf = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true, scriptKind(file));
    const report = (node: ts.Node) => {
      const line = sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1;
      found.push(`${file}:${line}: ${node.getText(sf)}`);
    };
    const visit = (node: ts.Node): void => {
      const pattern = regExpPattern(node);
      if (pattern !== undefined) {
        if (REGEX_SEPARATOR.test(pattern)) {
          report(node);
          return;
        }
      } else if (ts.isRegularExpressionLiteral(node)) {
        if (REGEX_SEPARATOR.test(node.text)) report(node);
      } else if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
        if (TEXT_SEPARATOR.test(node.text)) report(node);
      } else if (ts.isTemplateExpression(node)) {
        const parts = [node.head.text, ...node.templateSpans.map((span) => span.literal.text)];
        if (parts.some((text) => TEXT_SEPARATOR.test(text))) report(node);
      }
      ts.forEachChild(node, visit);
    };
    visit(sf);
  }
  return found;
}

/** `[文件, 那个字面量的原文, 理由]`：每条恰好命中一次。 */
const ALLOWED: readonly (readonly [string, string, string])[] = [
  [
    "packages/ui/src/task-sort.ts",
    "/-T-(\\d+)$/u",
    "排序回退：只在任务没有 localNo 时（2.x 数据形状）用；原生服务总给 localNo 与 site，带 `~` 的键不解析",
  ],
  [
    "packages/sync-protocol/src/keys.ts",
    "/^[A-Z][A-Z0-9_-]{0,31}-T-\\d{4,}$/",
    "手机协议的任务键校验：WI-06 / WI-13 的边界（规格 §2.11），在那边改",
  ],
  [
    "apps/mobile/src/data/demo-backend.ts",
    '"-T-"',
    "演示模式的本地后端：只有内置的演示项目（从未同步），新任务按原写法取下一个号；真数据的编号由电脑端服务给",
  ],
  [
    "apps/mobile/src/data/demo-backend.ts",
    '`${project.code}-T-${String(next).padStart(4, "0")}`',
    "同上",
  ],
];

function productionFiles(): Record<string, string> {
  const files: Record<string, string> = {};
  const walk = (directory: string) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = join(directory, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (
        /\.(?:ts|tsx)$/u.test(entry.name) &&
        !/\.(?:test|spec)\.tsx?$|\.d\.ts$/u.test(entry.name)
      )
        files[relative(process.cwd(), path).replaceAll("\\", "/")] = readFileSync(path, "utf8");
    }
  };
  for (const root of roots) walk(root);
  return files;
}

function violations(files: Record<string, string>) {
  const used = ALLOWED.map(() => 0);
  const unexpected: string[] = [];
  for (const hit of keyShapes(files)) {
    const index = ALLOWED.findIndex(
      ([file, text]) => hit.startsWith(`${file}:`) && hit.slice(hit.indexOf(": ") + 2) === text,
    );
    if (index < 0) unexpected.push(hit);
    else used[index]! += 1;
  }
  return { unexpected, used };
}

describe("发行链路的 TS 不自己拼或切编号", () => {
  it("扫到的只有白名单里的那几次，每条恰好一次", () => {
    const files = productionFiles();
    expect(Object.keys(files).length).toBeGreaterThan(100);
    const { unexpected, used } = violations(files);
    expect(unexpected).toEqual([]);
    expect(used).toEqual(ALLOWED.map(() => 1));
  });

  it("阳性对照：独立写的拼法与解析都认得出，注释与完整示例编号不算", () => {
    const bad = {
      "a.ts": 'const n = Number(key.split("-T-")[1]);',
      "b.ts": "const key = `${code}-T-${String(n).padStart(4, '0')}`;",
      "c.ts": "const m = /-T-(\\d+)$/u.exec(key);",
      "d.ts": "const kind = /^(.*)-(?:T|D|R)-\\d+$/iu.exec(value);",
      "e.ts": "const record = /-[DR]-\\d+$/iu.test(value);",
      "f.ts": "const prefix = `${this.code()}-RR-`;",
      "g.tsx": "const k = <span>{`${code}-T-`}</span>;",
      "h.ts": "const parts = /^(D|R)-(\\d{3,})$/u; const s = /(T|D)-\\d/u; const p = /-(D|R)-/u;",
    };
    const hits = keyShapes(bad);
    for (const file of ["a.ts", "b.ts", "c.ts", "d.ts", "e.ts", "f.ts", "g.tsx"])
      expect(
        hits.filter((hit) => hit.startsWith(`${file}:`)),
        file,
      ).toHaveLength(1);
    expect(hits.filter((hit) => hit.startsWith("h.ts:"))).toEqual(["h.ts:1: /-(D|R)-/u"]);

    const fine = {
      "x.ts": [
        '// 例如 key.split("-T-")',
        "/* `${code}-T-${n}` */",
        'task("ATM-T-0547", "手机 App");',
        'const label = "已创建 ATM-T-xxxx";',
        'const code = "A-T-B";',
      ].join("\n"),
    };
    expect(keyShapes(fine)).toEqual([]);
  });

  it("阳性对照：RegExp 构造的各种写法都按正则检查（评审第 5 轮 P2-03）", () => {
    const bad = {
      "a.ts": 'const m = new RegExp("^(.+)-T-(\\d+)$", "u").exec(key);',
      "b.ts": 'const m = RegExp("-[DR]-\\d+$").test(key);',
      "c.ts": "const m = new RegExp(`^${code}-T-(\\d+)$`, 'u');",
      "d.ts": "const m = new RegExp(String.raw`^(.*)-(?:T|D|R)-\\d+$`);",
      "e.ts": 'const m = new RegExp("^" + code + "-RR-(\\d+)$");',
      "f.ts": 'const m = new globalThis.RegExp("-T-");',
      "g.ts": 'const m = new RegExp(\n  "^(.+)" +\n    "-T-(\\d+)$",\n  "u",\n);',
    };
    const hits = keyShapes(bad);
    for (const file of Object.keys(bad))
      expect(
        hits.filter((hit) => hit.startsWith(`${file}:`)),
        file,
      ).toHaveLength(1);
    const fine = {
      "x.ts": [
        'const a = new RegExp("^[a-z]+$", "u");',
        "const b = new RegExp(pattern);",
        '// new RegExp("-T-(\\d+)$")',
      ].join("\n"),
    };
    expect(keyShapes(fine)).toEqual([]);
  });

  it("白名单按那一次放行：同一个文件里多出的一次、别的文件里同样的写法都会变红", () => {
    const twice = {
      "packages/ui/src/task-sort.ts": "const a = /-T-(\\d+)$/u; const b = /-T-(\\d+)$/u;",
    };
    expect(violations(twice).used[0]).toBe(2);
    const elsewhere = { "packages/ui/src/other.ts": "const a = /-T-(\\d+)$/u;" };
    expect(violations(elsewhere).unexpected).toEqual(["packages/ui/src/other.ts:1: /-T-(\\d+)$/u"]);
  });
});
