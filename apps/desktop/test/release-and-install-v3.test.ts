import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { ciVerdict } from "../../../scripts/ci-verdict.js";

// ATM-R-475 / W8d-3：一条命令发版在用户自己的机器上跑。它不卸载用户的安装，在上面更新；
// 运行文件、lifecycle 日志与本地更新源都从数据根 N 读。
const source = readFileSync(join(process.cwd(), "scripts", "release-and-install.ts"), "utf8");

describe("release-and-install", () => {
  it("从不卸载、不清场、不再借 distribution-smoke 的跳过开关", () => {
    expect(source).not.toMatch(/["']--uninstall["']/u);
    expect(source).not.toMatch(/clearInstallation|needsCleanRoom|stopInstalledShims/u);
    expect(source).not.toContain("ATM_DISTRIBUTION_SKIP_INSTALLED");
  });

  it("运行文件、lifecycle 日志与更新源都在 N", () => {
    expect(source).toContain('const v3Root = join(localAppData, "AyanamiTaskManager3");');
    expect(source).toContain('const runtimePath = join(v3Root, "runtime", "daemon.json");');
    expect(source).toContain('const lifecycleLog = join(v3Root, "logs", "lifecycle.ndjson");');
    expect(source).toContain("const feed = updateFeedDir(v3Root);");
    // Agent HTTP 拒绝带 Sec-Fetch-* 的请求：不用全局 fetch。
    expect(source).not.toMatch(/(?<![A-Za-z])fetch\(/u);
    expect(source).toContain("await agentFetch(`${runtime.endpoint}/api/v1/system/status`");
  });

  it("已有安装走更新，没装过的用候选 setup install", () => {
    const present = source.indexOf("if (installed) {");
    const update = source.indexOf('join(installRoot, "atm-setup.exe"), [\n    "--update",');
    const install = source.indexOf('run(releaseFile("setup"), ["install", ');
    expect(present).toBeGreaterThan(0);
    expect(update).toBeGreaterThan(present);
    expect(install).toBeGreaterThan(update);
    expect(source).not.toContain('"--force"');
  });

  // v3.5.0 是在 verify 红着的时候装上并发布的；本机流水线不跑 Rust 工作区的用例，看不出来。
  it("装机前核对 CI 结论：在投递更新与首次安装之前；升版又要装的在开跑前就拒绝", () => {
    const skipped = source.indexOf('if (flag("skip-install")) {');
    const asked = source.indexOf("ciVerdictOf(candidate.gitHead)");
    expect(skipped).toBeGreaterThan(0);
    expect(asked).toBeGreaterThan(skipped);
    expect(asked).toBeLessThan(source.indexOf("deliverUpdate(feed"));
    expect(asked).toBeLessThan(source.indexOf('run(releaseFile("setup"), ["install", '));
    // 只有显式参数能放行，两处报错都写明下一步。
    expect(source).toContain('if (flag("allow-red-ci")) {');
    for (const code of ["CI_NOT_GREEN: ", "CI_NOT_RUN_YET: "]) {
      const at = source.indexOf(code);
      expect(at, code).toBeGreaterThan(0);
      const message = source.slice(at, source.indexOf("\n", at));
      expect(message).toContain("--resume");
      expect(message).toContain("--allow-red-ci");
    }
    expect(source.indexOf("CI_NOT_RUN_YET: ")).toBeLessThan(source.indexOf("bumpVersion(root"));
  });

  it("verify 全部跑完且最近一次是 success 才算绿", () => {
    const run = (conclusion: string | null, started: string, completed: string | null) => ({
      status: completed ? "completed" : "in_progress",
      conclusion,
      started_at: started,
      completed_at: completed,
    });
    // c0970a2e（v3.5.0）与 626ff9d8（v3.8.1）当时的记录，次序照接口返回。
    const v350 = [
      run("failure", "2026-12-19T15:02:47Z", "2026-12-19T15:17:34Z"),
      run("failure", "2026-12-19T13:03:25Z", "2026-12-19T13:18:24Z"),
      run("failure", "2026-12-19T13:03:18Z", "2026-12-19T13:20:43Z"),
    ];
    const v381 = [
      run("success", "2026-12-21T04:17:13Z", "2026-12-21T04:39:56Z"),
      run("success", "2026-12-21T03:34:13Z", "2026-12-21T04:05:56Z"),
      run("success", "2026-12-21T03:34:13Z", "2026-12-21T04:04:29Z"),
    ];
    expect(ciVerdict(v381).green).toBe(true);
    expect(ciVerdict(v350)).toEqual({
      green: false,
      detail: "最近一次 verify 是 failure（2026-12-19T15:17:34Z）",
    });
    expect(ciVerdict([]).green).toBe(false);
    expect(ciVerdict([run(null, "2026-12-21T05:00:00Z", null), ...v381]).green).toBe(false);
    // 重跑过的看最近那次，与次序无关。
    const rerun = run("success", "2026-12-19T16:00:00Z", "2026-12-19T16:20:00Z");
    expect(ciVerdict([...v350, rerun]).green).toBe(true);
    expect(
      ciVerdict([...v381, run("cancelled", "2026-12-21T06:00:00Z", "2026-12-21T06:01:00Z")]).green,
    ).toBe(false);
  });
});
