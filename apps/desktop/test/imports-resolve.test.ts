import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join, posix } from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";

// 2.x 的包删掉以后，指向已删文件的 import 有几处没人拦：e2e 与多数 test 目录不进 typecheck，.mjs 生成脚本
// 平时没人跑，node_modules 里残留的 workspace 链接还会让本机照样解析得到、到 CI 才断。
// 这里按 git 里有的文件核对：相对路径要落在存在的文件上，`@ayanami-task/*` 要是仓库里有的包。

const root = process.cwd();

function repositoryFiles(): string[] {
  const listed = execFileSync(
    "git",
    ["ls-files", "--cached", "--others", "--exclude-standard", "-z"],
    { cwd: root, encoding: "utf8" },
  )
    .split("\0")
    .filter(Boolean);
  // 工作树里删了、还没提交的文件仍在索引里，不算存在。
  const deleted = execFileSync("git", ["ls-files", "--deleted", "-z"], {
    cwd: root,
    encoding: "utf8",
  }).split("\0");
  const gone = new Set(deleted);
  return listed.filter((file) => !gone.has(file));
}

type Reference = { specifier: string; line: number };

/** 语法树里的每一处引用：静态与动态 import、re-export、require、类型里的 import() 与 new URL(…, import.meta.url)。 */
function references(file: string, source: string): Reference[] {
  const tree = ts.createSourceFile(
    file,
    source,
    ts.ScriptTarget.Latest,
    true,
    file.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
  );
  const found: Reference[] = [];
  const add = (node: ts.Node | undefined) => {
    if (node && ts.isStringLiteralLike(node))
      found.push({
        specifier: node.text,
        line: tree.getLineAndCharacterOfPosition(node.getStart(tree)).line + 1,
      });
  };
  const visit = (node: ts.Node): void => {
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) add(node.moduleSpecifier);
    else if (ts.isExternalModuleReference(node)) add(node.expression);
    else if (ts.isImportTypeNode(node) && ts.isLiteralTypeNode(node.argument))
      add(node.argument.literal);
    else if (
      ts.isCallExpression(node) &&
      (node.expression.kind === ts.SyntaxKind.ImportKeyword ||
        (ts.isIdentifier(node.expression) && node.expression.text === "require"))
    )
      add(node.arguments[0]);
    else if (
      ts.isNewExpression(node) &&
      ts.isIdentifier(node.expression) &&
      node.expression.text === "URL" &&
      node.arguments?.[1]?.getText(tree) === "import.meta.url"
    )
      add(node.arguments[0]);
    ts.forEachChild(node, visit);
  };
  visit(tree);
  return found;
}

function directoriesOf(files: readonly string[]): Set<string> {
  return new Set([
    ".",
    ...files.flatMap((file) => {
      const parts = file.split("/").slice(0, -1);
      return parts.map((_, index) => parts.slice(0, index + 1).join("/"));
    }),
  ]);
}

export function brokenImports(
  sources: Record<string, string>,
  files: readonly string[],
  packages: ReadonlySet<string>,
): string[] {
  const known = new Set(files);
  const directories = directoriesOf(files);
  const resolves = (from: string, specifier: string): boolean => {
    const path = posix.join(posix.dirname(from), specifier.replace(/[?#].*$/u, ""));
    // 构建产物不进 git：只核对它所属的包还在。
    const built = /^((?:apps|packages)\/[^/]+)\/dist\//u.exec(path)?.[1];
    if (built) return known.has(`${built}/package.json`);
    const stem = path.replace(/\.[cm]?js$/u, "");
    return (
      known.has(path) ||
      directories.has(path.replace(/\/$/u, "")) ||
      [".ts", ".tsx", ".mts", ".cts", ".d.ts", "/index.ts", "/index.tsx"].some((suffix) =>
        known.has(`${stem}${suffix}`),
      )
    );
  };
  return Object.entries(sources).flatMap(([file, source]) =>
    references(file, source)
      .filter(({ specifier }) => {
        if (/^\.{1,2}(?:\/|$)/u.test(specifier)) return !resolves(file, specifier);
        const name = /^@ayanami-task\/[^/]+/u.exec(specifier)?.[0];
        return name !== undefined && !packages.has(name);
      })
      .map(({ specifier, line }) => `${file}:${line} ${specifier}`),
  );
}

type Manifest = { name?: string } & Record<string, unknown>;

/** `workspace:*` 依赖里，仓库没有对应包的那些。 */
export function missingWorkspaces(manifests: Record<string, Manifest>): string[] {
  const names = new Set(Object.values(manifests).map((manifest) => manifest.name));
  return Object.entries(manifests).flatMap(([path, manifest]) =>
    ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"].flatMap(
      (field) =>
        Object.entries((manifest[field] ?? {}) as Record<string, string>)
          .filter(([name, range]) => range.startsWith("workspace:") && !names.has(name))
          .map(([name]) => `${path} ${field}: ${name}`),
    ),
  );
}

function workspaceManifests(files: readonly string[]): Record<string, Manifest> {
  return Object.fromEntries(
    files
      .filter((file) => /^(?:(?:apps|packages)\/[^/]+\/)?package\.json$/u.test(file))
      .map((file) => [file, JSON.parse(readFileSync(join(root, file), "utf8")) as Manifest]),
  );
}

// 讲历史的几份说的是当时的路径，不要求还在；reuse-map 审计的是另一个仓库。
const HISTORICAL_DOCUMENTS = [
  "docs/adr/",
  "docs/audit-1.1.4-remediation.md",
  "docs/feedback-closeout.md",
  "docs/reuse-map.md",
];

const PUBLIC_ROOT_DOCUMENTS = [
  "ATM_AGENT_GUIDE.md",
  "CONTRIBUTING.md",
  "README.en.md",
  "README.md",
  "SECURITY.md",
];

/**
 * 文档里点名、仓库里却没有的路径。整篇都看：除了反引号，标题和框图里也会写包名。
 * 后面跟着通配、花括号、尖括号或省略号的，只核对最后一个 `/` 之前的目录。
 */
export function missingDocumentPaths(
  documents: Record<string, string>,
  files: readonly string[],
): string[] {
  const known = new Set([...files, ...directoriesOf(files)]);
  return Object.entries(documents).flatMap(([document, source]) =>
    source.split("\n").flatMap((text, index) =>
      [...text.matchAll(/(?<![\w./\\~-])(?:apps|packages|scripts)\/[\w.@/-]*/gu)]
        .map((match) => {
          const open = /[*{<…]/u.test(text[match.index + match[0].length] ?? "");
          const path = open ? match[0].slice(0, match[0].lastIndexOf("/")) : match[0];
          return path.replace(/[./]+$/u, "");
        })
        .filter((path) => !known.has(path))
        .map((path) => `${document}:${index + 1} ${path}`),
    ),
  );
}

describe("引用都落在存在的文件与包上", () => {
  it("匹配器认得出每一种指向已删内容的写法（阳性对照）", () => {
    const files = [
      "packages/ui/package.json",
      "packages/ui/src/app.tsx",
      "packages/ui/src/styles.css",
      "scripts/smoke.ts",
    ];
    const packages = new Set(["@ayanami-task/ui"]);
    const broken: Record<string, string> = {
      "packages/ui/test/a.test.ts": 'import { a } from "../../domain/src/index.js";',
      "apps/desktop/e2e/b.spec.ts": 'const core = await import("../src/core-main.js");',
      "scripts/c.mjs": 'export * from "./gone.mjs";',
      "scripts/d.cjs": 'const d = require("./gone.cjs");',
      "scripts/e.ts": 'type E = typeof import("./gone.js");',
      "scripts/f.mjs": 'new URL("../packages/application/src/index.ts", import.meta.url);',
      "scripts/g.ts": 'import { serve } from "@ayanami-task/daemon";',
      "scripts/h.ts": 'import "@ayanami-task/mcp/schema.json";',
      "scripts/i.mjs": 'import { x } from "../packages/domain/dist/index.js";',
    };
    for (const [file, source] of Object.entries(broken))
      expect(brokenImports({ [file]: source }, files, packages), file).toHaveLength(1);
    // 解析得到的、第三方包、注释与字符串里的都不算。
    expect(
      brokenImports(
        {
          "scripts/ok.ts": [
            'import { App } from "../packages/ui/src/app.js";',
            'import css from "../packages/ui/src/styles.css?raw";',
            'import { smoke } from "./smoke.js";',
            'import { built } from "../packages/ui/dist/index.js";',
            'import { ui } from "@ayanami-task/ui";',
            'import { z } from "zod";',
            'new URL("../packages/ui", import.meta.url);',
            '// import "./gone.js";',
            "const text = `import './gone.js'`;",
          ].join("\n"),
        },
        files,
        packages,
      ),
    ).toEqual([]);
    expect(
      missingWorkspaces({
        "packages/ui/package.json": { name: "@ayanami-task/ui" },
        "apps/desktop/package.json": {
          name: "@ayanami-task/desktop",
          dependencies: { "@ayanami-task/ui": "workspace:*", react: "19.2.8" },
          devDependencies: { "@ayanami-task/daemon": "workspace:*" },
        },
      }),
    ).toEqual(["apps/desktop/package.json devDependencies: @ayanami-task/daemon"]);
  });

  it("仓库里没有指向已删文件或已删包的引用", () => {
    const files = repositoryFiles();
    const manifests = workspaceManifests(files);
    const packages = new Set(Object.values(manifests).map((manifest) => manifest.name ?? ""));
    const sources = Object.fromEntries(
      files
        .filter((file) => /\.(?:ts|tsx|mts|cts|js|mjs|cjs)$/u.test(file))
        .map((file) => [file, readFileSync(join(root, file), "utf8")]),
    );
    // 扫描面不能是空的，否则永远是绿的；平时没人编译的那几类也要在里面。
    expect(Object.keys(sources).length).toBeGreaterThan(450);
    for (const expected of [
      "apps/desktop/e2e/desk-settings.spec.ts",
      "apps/desktop/native/service/tests/data/knowledge-v1-vectors.mjs",
      "packages/ui/test/task-key-parse-guard.test.ts",
      "scripts/packaged-smoke.ts",
    ])
      expect(Object.keys(sources)).toContain(expected);
    expect(brokenImports(sources, files, packages)).toEqual([]);

    expect(Object.keys(manifests).length).toBeGreaterThanOrEqual(10);
    expect(missingWorkspaces(manifests)).toEqual([]);
  });

  it("文档匹配器认得出每一种写法（阳性对照）", () => {
    const files = ["packages/ui/src/app.tsx", "apps/relay/README.md", "scripts/smoke.ts"];
    for (const source of [
      "实现在 `packages/sync`。",
      "连接器见 `packages/sync/src/connector.ts:12`。",
      "## 7. 电脑侧连接器（packages/sync）",
      "│ 同步连接器 packages/sync  │",
      "用例在 `packages/sync/test/*.test.ts`。",
      "跑 `pnpm exec tsx scripts/benchmark.ts`。",
      "standalone daemon（`apps/daemon`）",
    ])
      expect(missingDocumentPaths({ "docs/a.md": source }, files), source).toHaveLength(1);
    expect(
      missingDocumentPaths(
        {
          "docs/ok.md": [
            "界面在 `packages/ui/`，入口是 `packages/ui/src/app.tsx:3`。",
            "`packages/ui/src/*.tsx`、`apps/{relay,mobile}`、packages/… 与 scripts/smoke.ts.",
            "`GET /v1/apps/{app}/documents`、[中继](../apps/gone/README.md)",
          ].join("\n"),
        },
        files,
      ),
    ).toEqual([]);
  });

  // 除讲历史的几份以外，文档说的都是现在的仓库；docs/ 整个随包发给 Agent，写着不存在的路径它会照着去找。
  it("文档点名的 apps/、packages/、scripts/ 路径都还在", () => {
    const files = repositoryFiles();
    for (const entry of HISTORICAL_DOCUMENTS)
      expect(
        files.some((file) => file.startsWith(entry)),
        entry,
      ).toBe(true);
    const documents = Object.fromEntries(
      files
        .filter(
          (file) =>
            PUBLIC_ROOT_DOCUMENTS.includes(file) ||
            (/^docs\/.*\.md$/u.test(file) &&
              !HISTORICAL_DOCUMENTS.some((entry) => file.startsWith(entry))),
        )
        .map((file) => [file, readFileSync(join(root, file), "utf8")]),
    );
    expect(Object.keys(documents).length).toBeGreaterThan(20);
    for (const expected of [
      ...PUBLIC_ROOT_DOCUMENTS,
      "docs/architecture.md",
      "docs/mobile-sync.md",
      "docs/security-model.md",
    ])
      expect(Object.keys(documents)).toContain(expected);
    expect(missingDocumentPaths(documents, files)).toEqual([]);
    // 同一个扫描面里写回一处旧路径就会被点名，上面的空数组不是扫不到东西。
    const planted = `${documents["docs/architecture.md"]}\n旧实现在 \`packages/storage-sqlite\`。\n`;
    expect(
      missingDocumentPaths({ ...documents, "docs/architecture.md": planted }, files),
    ).toHaveLength(1);
  });
});
