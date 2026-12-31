/**
 * 界面语言与首次升级提示（ADR-018 第 2 节，评审 r1 P2-04）在真实宿主上走一遍：smoke 构建的原生宿主
 * （tao 窗口 + WebView2），经 CDP 像用户一样点。系统显示语言由 smoke 构建的 `ATM_SMOKE_SYSTEM_LANGUAGE`
 * 指定为 en-US（任何机器上结果一样）；`ATM_LANG` 去掉，语言由偏好文件与「系统语言」解析。
 *
 *   1. 新装、第一次是后台启动（登录自启的样子）：服务起来后再开窗，不提示；记录为 none、hadData 为假。
 *   2. 已有 3.x 发布物、清单缺失、没有偏好文件：照常服务、清单写回，开窗有横幅；记录为 pending，hadData 为真。
 *      关窗（整个 WebView 销毁）再从托盘的「打开」开窗：宿主重新注入，横幅还在、记录没变。点关闭：记录 done。
 *   3. 同一个宿主里在设置页切到简体中文：偏好文件写回；关窗再开，首帧就是中文。
 *   4. 重启宿主：横幅不再出现，界面仍是中文。
 *
 * 全部在 output/ 下的沙箱里（合成 LOCALAPPDATA / APPDATA），不碰真实数据根与安装；令牌只在内存里。
 * 截图留在 output/i18n-shots/（real-host-*），报告在 output/language-smoke/report.json，沙箱结束时删掉。
 *
 *   pnpm exec tsx scripts/language-smoke.ts          # 先构建 renderer 与 smoke 宿主（debug）
 *   ATM_SMOKE_HOST_EXE=<exe> pnpm exec tsx scripts/language-smoke.ts
 */
// 先于一切：这里拉起的宿主窗口不抢焦点、压在最底层（scripts/test-windows.ts）。
import "./test-windows.js";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import type { Page } from "@playwright/test";
import { assertSmokeHost } from "./package-native.js";
import {
  assertSandboxDataDir,
  connectRenderer,
  outputRoot,
  readRuntime,
  repoRoot,
  requestShow,
  snapshotLoginItems,
  startSmokeHost,
  stopSmokeHost,
  waitUntil,
  type SmokeHost,
  type SmokeRenderer,
} from "./smoke-host.js";
import { withLanguage } from "./language-env.js";

const native = join(repoRoot, "apps", "desktop", "native");
const reportDir = assertSandboxDataDir(join(outputRoot, "language-smoke"));
const shotsDir = join(outputRoot, "i18n-shots");
const sandbox = assertSandboxDataDir(join(outputRoot, "language-smoke-sandbox"));

/** 报告带上这次跑的是哪个提交、哪个宿主二进制（评审 r2：报告要能对应到被评审的提交）。 */
const report: {
  commit: string | null;
  dirty: boolean;
  host: { path: string; sha256: string } | null;
  checks: Array<{ name: string; passed: boolean; detail?: string }>;
} = {
  commit: null,
  dirty: false,
  host: null,
  checks: [],
};

function check(name: string, passed: boolean, detail?: unknown): void {
  report.checks.push({
    name,
    passed,
    ...(passed || detail === undefined ? {} : { detail: JSON.stringify(detail).slice(0, 400) }),
  });
  process.stdout.write(
    `  ${passed ? "✓" : "✗"} ${name}${passed ? "" : `  ${JSON.stringify(detail)}`}\n`,
  );
}

function smokeHostExe(): string {
  const given = process.env.ATM_SMOKE_HOST_EXE;
  if (given === undefined) {
    const build = (
      command: string,
      args: string[],
      cwd: string,
      env = withLanguage(process.env),
    ) => {
      const result = spawnSync(command, args, { cwd, env, stdio: "inherit", windowsHide: true });
      if (result.status !== 0) throw new Error(`${command} ${args.join(" ")}: ${result.status}`);
    };
    build(
      process.execPath,
      ["node_modules/vite/bin/vite.js", "build", "--config", "apps/desktop/vite.config.ts"],
      repoRoot,
    );
    build("cargo", ["build", "--locked", "-p", "atm-host", "--features", "smoke"], native, {
      ...withLanguage(process.env),
      CARGO_TARGET_DIR: join(native, "target-smoke"),
    });
  }
  const executable = resolve(
    given ?? join(native, "target-smoke", "debug", "AyanamiTaskManager.exe"),
  );
  if (!existsSync(executable)) throw new Error(`smoke host not found: ${executable}`);
  assertSmokeHost(readFileSync(executable));
  return executable;
}

// 先拍 Run 快照再起宿主：快照读不到时宿主还没起来，没有要收拾的。
const executable = smokeHostExe();
const loginItems = snapshotLoginItems([executable]);
{
  const git = (args: string[]) =>
    spawnSync("git", args, { cwd: repoRoot, encoding: "utf8", windowsHide: true }).stdout.trim();
  report.commit = git(["rev-parse", "HEAD"]) || null;
  report.dirty = git(["status", "--porcelain", "--untracked-files=no"]) !== "";
  report.host = {
    path: executable,
    sha256: createHash("sha256").update(readFileSync(executable)).digest("hex"),
  };
}

type Box = { home: string; n: string; env: NodeJS.ProcessEnv };

/** 一个场景一个沙箱：合成 home，N 在 home\Local\AyanamiTaskManager3。 */
function box(name: string): Box {
  const home = join(sandbox, name);
  rmSync(home, { recursive: true, force: true, maxRetries: 3 });
  mkdirSync(join(home, "Local"), { recursive: true });
  mkdirSync(join(home, "Roaming"), { recursive: true });
  const inherited = Object.fromEntries(
    Object.entries(process.env).filter(
      (entry): entry is [string, string] =>
        entry[1] !== undefined &&
        !["ATM_DATA_DIR", "AYANAMI_TASK_DATA_DIR", "ATM3_DATA_DIR"].includes(
          entry[0].toUpperCase(),
        ),
    ),
  );
  return {
    home,
    n: join(home, "Local", "AyanamiTaskManager3"),
    // "user"：不钉 ATM_LANG，这里要验的正是偏好文件与系统语言的解析。
    env: withLanguage(
      {
        ...inherited,
        LOCALAPPDATA: join(home, "Local"),
        APPDATA: join(home, "Roaming"),
        ATM_SMOKE_CORE_USERPROFILE: home,
        ATM_DEV_REPOSITORY_ROOT: repoRoot,
        ATM_SMOKE_SYSTEM_LANGUAGE: "en-US",
      },
      "user",
    ),
  };
}

type Prefs = { language?: string; languageNotice?: string; hadData?: boolean };
const prefs = (b: Box): Prefs | null =>
  existsSync(join(b.n, "preferences.json"))
    ? (JSON.parse(readFileSync(join(b.n, "preferences.json"), "utf8")) as Prefs)
    : null;

async function shot(page: Page, name: string): Promise<void> {
  await page.waitForTimeout(400);
  await page.screenshot({ path: join(shotsDir, `${name}.png`) });
}

async function serving(host: SmokeHost): Promise<void> {
  await waitUntil(async () => readRuntime(host.v3Dir), 180_000, "the service", 250);
}

async function shell(host: SmokeHost): Promise<SmokeRenderer> {
  const renderer = await connectRenderer(host, 120_000);
  await renderer.page.setViewportSize({ width: 1440, height: 900 }).catch(() => undefined);
  await renderer.page.locator(".atm-shell").waitFor({ timeout: 120_000 });
  return renderer;
}

const injected = (page: Page) =>
  page.evaluate(
    () => (window as unknown as { ayanamiDesktop: { language: unknown } }).ayanamiDesktop.language,
  ) as Promise<{ preference: string; resolved: string; source: string; notice?: string }>;

/** 关窗：整个 WebView 销毁（宿主与托盘留着）。再开像托盘的「打开」：第二实例把 SHOW 交给它。 */
async function reopen(host: SmokeHost, renderer: SmokeRenderer): Promise<SmokeRenderer> {
  await renderer.page
    .evaluate(() =>
      (
        window as unknown as { ayanamiDesktop: { closeWindow(): Promise<void> } }
      ).ayanamiDesktop.closeWindow(),
    )
    .catch(() => undefined);
  await renderer.browser.close().catch(() => undefined);
  await new Promise((done) => setTimeout(done, 1500));
  await requestShow(host);
  return shell(host);
}

async function run(b: Box, args: string[], body: (host: SmokeHost) => Promise<void>) {
  const host = startSmokeHost({ executable, v3Dir: b.n, env: b.env, args });
  try {
    await body(host);
  } finally {
    check(`宿主干净退出（${b.home.split(/[\\/]/u).pop()}）`, await stopSmokeHost(host, 30_000));
  }
}

async function main(): Promise<void> {
  rmSync(sandbox, { recursive: true, force: true, maxRetries: 3 });
  mkdirSync(reportDir, { recursive: true });
  mkdirSync(shotsDir, { recursive: true });

  process.stdout.write("[1] 新装、第一次后台启动，之后开窗\n");
  const fresh = box("fresh");
  await run(fresh, ["--background"], async (host) => {
    await serving(host);
    const p = prefs(fresh);
    check(
      "新装：hadData 为假、记录为 none",
      p?.hadData === false && p.languageNotice === "none",
      p,
    );
    await requestShow(host);
    const renderer = await shell(host);
    try {
      const state = await injected(renderer.page);
      check(
        "首帧注入：系统语言 en、来源 system",
        state.resolved === "en" && state.source === "system",
        state,
      );
      check(
        "document.lang 为 en",
        (await renderer.page.evaluate(() => document.documentElement.lang)) === "en",
      );
      check("新装不提示", (await renderer.page.getByTestId("language-banner").count()) === 0);
    } finally {
      await renderer.browser.close().catch(() => undefined);
    }
  });

  process.stdout.write(
    "[2] 已有 3.x 发布物、清单缺失：照常服务并提示；关窗再开仍在；关闭记 done\n",
  );
  const existing = box("existing");
  cpSync(join(fresh.n, "data"), join(existing.n, "data"), { recursive: true });
  await run(existing, [], async (host) => {
    let renderer = await shell(host);
    try {
      const banner = () => renderer.page.getByTestId("language-banner");
      await banner().waitFor({ timeout: 180_000 });
      const p = prefs(existing);
      check(
        "老用户：hadData 为真、记录为 pending",
        p?.hadData === true && p.languageNotice === "pending",
        p,
      );
      check(
        "清单写回来了，库没有被挪走",
        existsSync(join(existing.n, "conversion.json")) &&
          !existsSync(join(existing.n, "quarantine")),
      );
      await shot(renderer.page, "real-host-banner-en");
      renderer = await reopen(host, renderer);
      await banner().waitFor({ timeout: 30_000 });
      check("关窗再开：横幅还在", true);
      check(
        "关窗再开：注入的记录仍是 pending",
        (await injected(renderer.page)).notice === "pending",
      );
      check("挂载与重开都不改记录", prefs(existing)?.languageNotice === "pending", prefs(existing));
      await banner().getByRole("button", { name: "Dismiss" }).click();
      await banner().waitFor({ state: "detached", timeout: 10_000 });
      check("点关闭：记录为 done", prefs(existing)?.languageNotice === "done", prefs(existing));
      check("点关闭不改语言", prefs(existing)?.language === "system", prefs(existing));

      process.stdout.write("[3] 切到简体中文，关窗再开\n");
      await renderer.page.getByRole("button", { name: "Settings" }).first().click();
      await renderer.page.getByTestId("language-setting").waitFor({ timeout: 30_000 });
      await renderer.page.getByRole("combobox", { name: "Interface language" }).click();
      await renderer.page.getByRole("option", { name: "简体中文" }).click();
      await renderer.page.waitForFunction(() => document.documentElement.lang === "zh-CN");
      check("偏好写回 zh-CN", prefs(existing)?.language === "zh-CN", prefs(existing));
      renderer = await reopen(host, renderer);
      const state = await injected(renderer.page);
      check(
        "关窗再开：首帧就是中文",
        state.resolved === "zh-CN" && state.source === "preference",
        state,
      );
      check(
        "窗口按钮是中文",
        (await renderer.page.getByTestId("window-minimize").getAttribute("aria-label")) ===
          "最小化窗口",
      );
    } finally {
      await renderer.browser.close().catch(() => undefined);
    }
  });

  process.stdout.write("[4] 重启宿主\n");
  await run(existing, [], async (host) => {
    const renderer = await shell(host);
    try {
      await renderer.page.waitForTimeout(1500);
      check(
        "处理过的提示重启后不再出现",
        (await renderer.page.getByTestId("language-banner").count()) === 0,
      );
      check("重启后仍是中文", (await injected(renderer.page)).resolved === "zh-CN");
    } finally {
      await renderer.browser.close().catch(() => undefined);
    }
  });
}

let failure: unknown = null;
try {
  await loginItems.restoreAfter(() => main());
} catch (error) {
  failure = error;
  check("中断", false, String(error).slice(0, 400));
} finally {
  rmSync(sandbox, { recursive: true, force: true, maxRetries: 3 });
  writeFileSync(join(reportDir, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
}
const failed = report.checks.filter((c) => !c.passed);
process.stdout.write(
  `\n${report.checks.length - failed.length}/${report.checks.length} checks passed\n`,
);
if (failure !== null || failed.length > 0) process.exit(1);
