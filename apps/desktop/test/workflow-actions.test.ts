import { readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const root = resolve(import.meta.dirname, "../../..");
const workflowDirectory = resolve(root, ".github/workflows");
const releaseWorkflowPath = resolve(workflowDirectory, "windows-release-validation.yml");
const releaseRunnerPath = resolve(root, "scripts/release.ts");
const distributionSmokePath = resolve(root, "scripts/distribution-smoke.ts");

type ReleaseValidationSources = {
  workflow: string;
  releaseRunner: string;
  distributionSmoke: string;
};

const releaseGateContracts = [
  {
    name: "full release orchestration",
    source: "workflow",
    needle: "run: pnpm release --full",
  },
  { name: "lint", source: "releaseRunner", needle: '{ name: "lint", args: ["lint"] },' },
  {
    name: "format",
    source: "releaseRunner",
    needle: '{ name: "format", args: ["format:check"] },',
  },
  {
    name: "typecheck",
    source: "releaseRunner",
    needle: '{ name: "typecheck", args: ["typecheck"] },',
  },
  { name: "unit tests", source: "releaseRunner", needle: '{ name: "test", args: ["test"] },' },
  { name: "desktop E2E", source: "releaseRunner", needle: '{ name: "e2e", args: ["test:e2e"] },' },
  { name: "build", source: "releaseRunner", needle: '{ name: "build", args: ["build"] },' },
  {
    name: "native package",
    source: "releaseRunner",
    needle: '{ name: "package", args: ["exec", "tsx", "scripts/package-native.ts", "--release"] },',
  },
  {
    name: "packaged smoke",
    source: "releaseRunner",
    needle: '{ name: "packaged-smoke", args: ["smoke:packaged"] },',
  },
  {
    name: "distribution smoke",
    source: "releaseRunner",
    needle:
      '{ name: "distribution-smoke", args: ["exec", "tsx", "scripts/distribution-smoke.ts"] },',
  },
  {
    name: "install drill",
    source: "releaseRunner",
    needle:
      'name: "install-drill",\n    args: ["exec", "tsx", "scripts/install-drill.ts", "--rebuild-packages"],',
  },
  {
    name: "budget",
    source: "releaseRunner",
    needle:
      'name: "budget",\n    args: ["exec", "tsx", "scripts/budget-measure.ts", "--json", "output/budget-report.json"],',
  },
  {
    name: "portable smoke",
    source: "distributionSmoke",
    needle: "  await portable();",
  },
  {
    name: "installed smoke",
    source: "distributionSmoke",
    needle: "  installedState = await installedHalf();",
  },
  {
    name: "clean machine declaration",
    source: "workflow",
    needle: 'ATM_DISTRIBUTION_CLEAN_MACHINE: "1"',
  },
] as const satisfies ReadonlyArray<{
  name: string;
  source: keyof ReleaseValidationSources;
  needle: string;
}>;

function missingReleaseGates(sources: ReleaseValidationSources): string[] {
  return releaseGateContracts
    .filter((contract) => !sources[contract.source].includes(contract.needle))
    .map((contract) => contract.name);
}

/** 一条 `run`：所在行号，与写在同一行的值（去掉成对的引号与行尾注释）。 */
type RunLine = { line: number; value: string };

/**
 * workflow 里的 `run` 一律是一行一条命令：pwsh 跑多行脚本时只看最后一条的退出码，前面的失败被吞掉
 * （#47 上 cargo fmt --check 报了 diff，job 照样绿）。不去模拟 YAML 折叠、空行、缩进指示符的语义，
 * 而是不许出现任何能让值跨行的写法：块标量（`|`、`>` 及其指示符）、跨行的引号、带缩进续行的纯量。
 * 返回违反的 `[行号, 原文]`，以及全部合规的 run（按出现顺序）。
 */
function scanRuns(source: string): { violations: Array<[number, string]>; runs: RunLine[] } {
  const lines = source.split(/\r?\n/u);
  const violations: Array<[number, string]> = [];
  const runs: RunLine[] = [];
  lines.forEach((line, index) => {
    const m = /^(\s*(?:-\s+)?)run:(.*)$/u.exec(line);
    if (!m) return;
    const keyColumn = (m[1] ?? "").length;
    const raw = (m[2] ?? "").trim();
    const next = lines.slice(index + 1).find((l) => l.trim() !== "");
    const continues = next !== undefined && next.length - next.trimStart().length > keyColumn;
    const quote = raw[0] === '"' || raw[0] === "'" ? raw[0] : undefined;
    const closed = quote === undefined || (raw.length > 1 && raw.lastIndexOf(quote) > 0);
    if (raw === "" || /^[|>]/u.test(raw) || !closed || continues) {
      violations.push([index + 1, line.trim()]);
      return;
    }
    const value = quote ? raw.slice(1, raw.lastIndexOf(quote)) : raw.replace(/\s+#.*$/u, "");
    runs.push({ line: index + 1, value });
  });
  return { violations, runs };
}

/** 第一条真正构建或测试原生代码的 run 所在行号；没有时为 -1。 */
function firstNativeRun(source: string): number {
  const run = scanRuns(source).runs.find(({ value }) =>
    /^(?:cargo |pnpm (?:test|build|release)\b)/u.test(value),
  );
  return run?.line ?? -1;
}

function readWorkflows(): Array<{ name: string; source: string }> {
  return readdirSync(workflowDirectory)
    .filter((name) => /\.ya?ml$/u.test(name))
    .map((name) => ({
      name,
      source: readFileSync(resolve(workflowDirectory, name), "utf8"),
    }));
}

describe("GitHub Actions runtime policy", () => {
  it("uses the current official Node 24 action majors", () => {
    const source = readWorkflows()
      .map(({ source }) => source)
      .join("\n");

    expect(source).toContain("uses: actions/checkout@v7");
    expect(source).toContain("uses: actions/setup-node@v7");
    expect(source).toContain("uses: pnpm/setup@v2");
    expect(source).not.toMatch(/uses:\s*pnpm\/action-setup@/u);
    expect(source).not.toMatch(/uses:\s*actions\/(?:checkout|setup-node)@v[1-4](?:\D|$)/u);
  });

  it("keeps pnpm cache and frozen-lockfile installation explicit", () => {
    const ci = readFileSync(resolve(workflowDirectory, "ci.yml"), "utf8");

    expect(ci).toMatch(/uses:\s*pnpm\/setup@v2[\s\S]*?with:\s*[\s\S]*?install:\s*false/u);
    expect(ci).toMatch(/uses:\s*actions\/setup-node@v7[\s\S]*?cache:\s*pnpm/u);
    expect(ci).toContain("run: pnpm install --frozen-lockfile");
  });

  // pnpm test 构建并检查原生 shim，打包要构建 shim 与桌面原生工作区（宿主、启动器、安装器）；
  // 两条 Windows 流水线都得先把两处固定的工具链装上。
  it("installs the pinned Rust toolchains before anything native is built", () => {
    for (const name of ["ci.yml", "windows-release-validation.yml"]) {
      const source = readFileSync(resolve(workflowDirectory, name), "utf8");
      // 第一条真正构建原生代码的 run（按行号；注释里提到的 cargo 不算，run 只能是单行，见下面的守卫）。
      const firstUse = firstNativeRun(source);
      expect(firstUse, name).toBeGreaterThan(0);
      for (const directory of ["apps/desktop/native/mcp-shim", "apps/desktop/native"]) {
        const step = new RegExp(
          `working-directory: ${directory.replaceAll("/", "\\/")}\\s+run: rustup toolchain install`,
          "u",
        );
        expect(source, `${name} ${directory}`).toMatch(step);
        const installed = source.slice(0, source.search(step)).split("\n").length;
        expect(installed, `${name} ${directory}`).toBeLessThan(firstUse);
      }
    }
    for (const file of [
      "apps/desktop/native/mcp-shim/rust-toolchain.toml",
      "apps/desktop/native/rust-toolchain.toml",
    ]) {
      const toolchain = readFileSync(resolve(root, file), "utf8");
      expect(toolchain, file).toMatch(/^channel = "\d+\.\d+\.\d+"$/mu);
      expect(toolchain, file).toContain('components = ["clippy", "rustfmt"]');
    }
  });

  it("CI checks the desktop native workspace, drill and smoke builds included", () => {
    const ci = readFileSync(resolve(workflowDirectory, "ci.yml"), "utf8");
    // 每条单独一步：写进同一个多行 run 块时 pwsh 只看最后一条的退出码，前面的失败被吞掉。
    for (const command of [
      "cargo fmt --all --check",
      "cargo clippy --workspace --all-targets --locked -- -D warnings",
      "cargo clippy -p atm-setup --features drill --all-targets --locked -- -D warnings",
      "cargo clippy -p atm-host --features smoke --all-targets --locked -- -D warnings",
      "cargo test --workspace --locked",
    ])
      expect(ci).toMatch(
        new RegExp(`^\\s+run: ${command.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&")}$`, "mu"),
      );
  });

  it("keeps every run to one command on one line", () => {
    for (const { name, source } of readWorkflows())
      expect(scanRuns(source).violations, name).toEqual([]);
  });

  it("the run guard rejects every way a value can span lines and accepts single lines", () => {
    const step = (run: string) => `jobs:\n  verify:\n    steps:\n${run}\n      - run: pnpm build\n`;
    const rejected = [
      "      - run: |\n          cargo fmt --all --check\n          cargo test",
      "      - name: x\n        run: | # checks\n          node -e 1\n          node -e 0",
      "      - run: |2\n            node -e 1\n            node -e 0",
      "      - run: >\n          node -e 1\n\n          node -e 0",
      "      - run: >2\n            node -e 1\n            node -e 0",
      // 块里只有一条也不行：守卫不判断块里有几条命令。
      "      - run: |\n          cargo test --workspace --locked",
      '      - run: "node -e 1\n          node -e 0"',
      "      - run: node -e 1\n\n          node -e 0",
      "      - run:\n          cargo test",
    ];
    for (const sample of rejected)
      expect(scanRuns(step(sample)).violations, sample).toHaveLength(1);
    const accepted = [
      "      - run: cargo test",
      '      - run: "cargo test --workspace"',
      "      - run: cargo test # the whole workspace",
      "      - name: x\n        run: cargo test\n        working-directory: apps",
      "      - run: cargo test\n        working-directory: apps",
    ];
    for (const sample of accepted) expect(scanRuns(step(sample)).violations, sample).toEqual([]);
  });

  it("finds the first native run however it is quoted", () => {
    const source = [
      "    steps:",
      "      - run: pnpm install --frozen-lockfile",
      "      # cargo test runs later",
      '      - run: "cargo test --workspace --locked"',
      "      - run: rustup toolchain install",
      "      - run: cargo fmt --all --check",
    ].join("\n");
    expect(firstNativeRun(source)).toBe(4);
  });

  it("keeps the full test gate bounded on Windows runners", () => {
    const packageJson = JSON.parse(readFileSync(resolve(root, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    expect(packageJson.scripts?.test).toBe("vitest run --maxWorkers=1 --no-file-parallelism");
  });

  it("runs every release-only gate on a clean Windows runner", () => {
    const sources: ReleaseValidationSources = {
      workflow: readFileSync(releaseWorkflowPath, "utf8"),
      releaseRunner: readFileSync(releaseRunnerPath, "utf8"),
      distributionSmoke: readFileSync(distributionSmokePath, "utf8"),
    };

    expect(sources.workflow).toContain("runs-on: windows-latest");
    expect(sources.workflow).toContain("run: pnpm install --frozen-lockfile");
    expect(sources.workflow).not.toContain("pnpm release -- --full");
    expect(sources.workflow).toContain("output/release-verification.json");
    expect(sources.workflow).toContain("release/");
    expect(missingReleaseGates(sources)).toEqual([]);
  });

  // distribution-smoke 验的是用户拿到的生产二进制：不能借 smoke 构建的钩子退出，
  // 并且要主动塞调试参数，证明生产宿主把它们清掉了。
  it("checks the production binaries without smoke hooks, and tries to open a debug port", () => {
    const source = ["distribution-smoke.ts", "distribution-common.ts", "distribution-installed.ts"]
      .map((name) => readFileSync(resolve(root, "scripts", name), "utf8"))
      .join("\n");

    expect(source).not.toContain("pnpm.cmd");
    expect(source).not.toContain("--smoke-quit");
    expect(source).not.toContain("package-smoke");
    expect(source).toContain('WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=0"');
    expect(source).toContain('join(webviewProfile, "DevToolsActivePort")');
  });

  it("detects each release gate independently when its contract is removed", () => {
    const sources: ReleaseValidationSources = {
      workflow: readFileSync(releaseWorkflowPath, "utf8"),
      releaseRunner: readFileSync(releaseRunnerPath, "utf8"),
      distributionSmoke: readFileSync(distributionSmokePath, "utf8"),
    };

    for (const contract of releaseGateContracts) {
      const mutated = {
        ...sources,
        [contract.source]: sources[contract.source].replace(contract.needle, ""),
      };
      expect(missingReleaseGates(mutated), contract.name).toContain(contract.name);
    }
  });
});
