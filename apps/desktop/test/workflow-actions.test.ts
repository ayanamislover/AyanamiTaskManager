import { readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";
import { load } from "js-yaml";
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

type Step = Record<string, unknown>;

/** 用 YAML 解析器读出每个 job 的步骤（锚点、别名、引号与转义都已解码）。 */
function jobSteps(source: string): Array<{ job: string; steps: Step[] }> {
  const doc = load(source) as { jobs?: Record<string, { steps?: unknown }> } | null;
  return Object.entries(doc?.jobs ?? {}).map(([job, body]) => ({
    job,
    steps: Array.isArray(body?.steps) ? (body.steps as Step[]) : [],
  }));
}

/**
 * workflow 里的每个 `run` 解码后只能是一条命令：pwsh 跑多行脚本时只看最后一条的退出码，前面的失败
 * 被吞掉（#47 上 cargo fmt --check 报了 diff，job 照样绿）。按解析后的值判断，与源文件怎么写无关：
 * 值里除了末尾的一个换行不能再有换行；命令之间只许用 `&&`（遇到失败就停）。`;`、`||`、管道 `|`、
 * 后台 `&` 都能让后一条的结果盖住前一条的失败，不看引号一律拒绝：宁可让参数里带这些字符的命令
 * 换个写法，也不去解释 shell 语法。
 */
function runViolations(source: string): string[] {
  const found: string[] = [];
  for (const { job, steps } of jobSteps(source))
    steps.forEach((step, index) => {
      if (!("run" in step)) return;
      const run = step.run;
      const where = `${job}.steps[${index}]`;
      if (typeof run !== "string") found.push(`${where}: run 不是字符串`);
      else if (/[\r\n]/u.test(run.replace(/\r?\n$/u, ""))) found.push(`${where}: 多行 ${run}`);
      else if (/[;|]/u.test(run.replaceAll("&&", "")))
        found.push(`${where}: 用 ; 或 | 连了命令 ${run}`);
      else if (run.replaceAll("&&", "").includes("&")) found.push(`${where}: 用 & 连了命令 ${run}`);
    });
  return found;
}

/**
 * 分支保护只要求名为 `verify` 的检查，它本身不跑测试，只汇总别的 job。写漏一处门槛就悄悄失效：没有
 * always() 时前面的 job 失败它会被跳过，而被跳过的必需检查算通过；新加的 job 没写进来，红了也没人拦。
 */
function mergeGateViolations(source: string): string[] {
  type Job = { if?: unknown; needs?: unknown; steps?: Step[] };
  const { verify, ...rest } = (load(source) as { jobs: Record<string, Job> }).jobs;
  const parts = Object.keys(rest).sort();
  if (!verify || parts.length === 0) return ["没有汇总其他 job 的 verify"];
  const found: string[] = [];
  if (verify.if !== "${{ always() }}") found.push(`verify 的 if 不是 always()：${verify.if}`);
  const needs = [verify.needs ?? []].flat().sort();
  if (needs.join() !== parts.join()) found.push(`verify 的 needs 是 [${needs}]，job 有 [${parts}]`);
  const fail = verify.steps?.find((step) => step.run === "exit 1")?.if;
  const checked = String(fail)
    .replace(/^\$\{\{|\}\}$/gu, "")
    .split("||")
    .map((part) => part.trim())
    .sort();
  if (checked.join() !== parts.map((job) => `needs.${job}.result != 'success'`).join())
    found.push(`verify 没有逐个看 [${parts}] 的 result：${fail}`);
  return found;
}

const isNative = (run: unknown) =>
  typeof run === "string" && /^(?:cargo|pnpm (?:test|build|release))\b/u.test(run.trim());

/** 每个用到原生构建的 job：第一条原生 run 的步骤序号，与给定目录里 `rustup toolchain install` 的序号。 */
function toolchainOrder(source: string, directory: string) {
  return jobSteps(source)
    .map(({ job, steps }) => ({
      job,
      firstNative: steps.findIndex((s) => isNative(s.run)),
      installed: steps.findIndex(
        (s) =>
          typeof s.run === "string" &&
          s.run.trim() === "rustup toolchain install" &&
          s["working-directory"] === directory,
      ),
    }))
    .filter(({ firstNative }) => firstNative >= 0);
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
      // 按解析后的步骤顺序：每个用到原生构建的 job 里，两处工具链都装在第一条原生 run 之前。
      for (const directory of ["apps/desktop/native/mcp-shim", "apps/desktop/native"]) {
        const jobs = toolchainOrder(source, directory);
        expect(jobs.length, `${name} ${directory}`).toBeGreaterThan(0);
        for (const { job, firstNative, installed } of jobs) {
          expect(installed, `${name} ${job} ${directory}`).toBeGreaterThanOrEqual(0);
          expect(installed, `${name} ${job} ${directory}`).toBeLessThan(firstNative);
        }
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
      expect(
        jobSteps(ci).some(({ steps }) => steps.some((s) => s.run === command)),
        command,
      ).toBe(true);
  });

  // 平台层（ADR-021）只有在 Mac 上才跑得到：清单里少一个 crate，它在 macOS 上坏了没有人知道。
  it("CI runs the portable crates and the MCP bridge on macOS", () => {
    const ci = readFileSync(resolve(workflowDirectory, "ci.yml"), "utf8");
    const { jobs } = load(ci) as { jobs: Record<string, { "runs-on"?: unknown }> };
    expect(jobs.macos?.["runs-on"]).toBe("macos-latest");
    expect(jobs["mac-app"]?.["runs-on"]).toBe("macos-latest");
    const steps = jobSteps(ci)
      .filter(({ job }) => job.startsWith("mac"))
      .flatMap((job) => job.steps);
    const tests = (directory: string) =>
      steps
        .filter((step) => step["working-directory"] === directory)
        .map((step) => String(step.run))
        .filter((run) => run.startsWith("cargo test --locked"));
    expect(tests("apps/desktop/native/mcp-shim")).toEqual(["cargo test --locked"]);
    const command = tests("apps/desktop/native").join(" ");
    const tested = [...command.matchAll(/ -p atm-(\S+)/gu)].map(([, crate]) => crate);
    const manifest = readFileSync(resolve(root, "apps/desktop/native/Cargo.toml"), "utf8");
    const members = JSON.parse(/^members = (.*)$/mu.exec(manifest)?.[1] ?? "[]") as string[];
    const windowsOnly = ["build-support", "host", "launcher", "setup"];
    expect(tested.sort()).toEqual(members.filter((name) => !windowsOnly.includes(name)).sort());
  });

  it("the required check fails when any other CI job did not succeed", () => {
    const ci = readFileSync(resolve(workflowDirectory, "ci.yml"), "utf8");
    expect(mergeGateViolations(ci)).toEqual([]);
    // 阳性对照：每一种写漏都要认得出来。
    const without = (text: string, by = "") => {
      expect(ci).toContain(text);
      return ci.replace(text, by);
    };
    for (const broken of [
      without("    if: ${{ always() }}\n"),
      without("needs: [js, rust, macos, mac-app]", "needs: [js, rust, macos]"),
      without(" || needs.rust.result != 'success'"),
      without("needs.js.result != 'success' ||", "needs.js.result != 'success' &&"),
      `${ci}  extra:\n    steps: []\n`,
      "jobs:\n  verify:\n    steps:\n      - run: pnpm test\n",
    ])
      expect(mergeGateViolations(broken), broken).not.toEqual([]);
  });

  it("keeps every run to one command", () => {
    for (const { name, source } of readWorkflows()) expect(runViolations(source), name).toEqual([]);
  });

  it("the run guard judges the decoded value, however the YAML spells it", () => {
    const step = (run: string) => `jobs:\n  verify:\n    steps:\n${run}\n      - run: pnpm build\n`;
    const rejected = [
      "      - run: |\n          cargo fmt --all --check\n          cargo test",
      "      - name: x\n        run: | # checks\n          node -e 1\n          node -e 0",
      "      - run: |2\n            node -e 1\n            node -e 0",
      "      - run: >\n          node -e 1\n\n          node -e 0",
      "      - run: >2\n            node -e 1\n            node -e 0",
      "      - name: x\n        run : |\n          node -e 1\n          node -e 0",
      '      - name: x\n        "run": |\n          node -e 1\n          node -e 0',
      '      - {run: "node -e 1\\nnode -e 0"}',
      '      - run: "node -e 1\\nnode -e 0"',
      "      - run: node -e 1\n\n          node -e 0",
      "      - run: node -e 1; node -e 0",
      '      - run: node -e "process.exit(1)" || node -e "process.exit(0)"',
      "      - run: cargo fmt --all --check || cargo fmt --all",
      '      - run: node -e "process.exit(1)" | node -e "process.exit(0)"',
      "      - run: cargo test & cargo build",
      "      - run: cargo test &&& cargo build",
    ];
    for (const sample of rejected) expect(runViolations(step(sample)), sample).toHaveLength(1);
    const accepted = [
      "      - run: cargo test",
      '      - run: "cargo test --workspace"',
      "      - run: cargo test # the whole workspace",
      "      - run: cargo build && cargo test",
      // 只有一条命令的块：解码后只是末尾多一个换行。
      "      - run: |\n          cargo test --workspace --locked",
      "      - run: >\n          cargo clippy --workspace\n          -- -D warnings",
      // 缩进更深的注释不是续行。
      "      - run: cargo test\n          # explanation\n        working-directory: apps",
      "      - name: x\n        run: cargo test\n        working-directory: apps",
    ];
    for (const sample of accepted) expect(runViolations(step(sample)), sample).toEqual([]);
  });

  it("the toolchain order sees a native run however the YAML spells it", () => {
    const workflow = (early: string) =>
      [
        "jobs:",
        "  verify:",
        "    env:",
        "      NATIVE: &native cargo test --workspace --locked",
        "    steps:",
        "      - run: pnpm install --frozen-lockfile",
        early,
        "      - run: rustup toolchain install",
        "        working-directory: apps/desktop/native",
        "      - run: cargo fmt --all --check",
      ].join("\n");
    for (const early of [
      "      - {run: 'cargo test --workspace --locked', working-directory: apps/desktop/native}",
      '      - run: "  cargo test --workspace --locked"',
      "      - run: &early cargo test --workspace --locked",
      "      - run: *native",
      "      - run: |\n          cargo test --workspace --locked",
      "      # cargo test, mentioned in a comment, does not count\n      - run: pnpm --version",
    ]) {
      const counted = !early.includes("does not count");
      expect(toolchainOrder(workflow(early), "apps/desktop/native"), early).toEqual([
        { job: "verify", firstNative: counted ? 1 : 3, installed: 2 },
      ]);
    }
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
