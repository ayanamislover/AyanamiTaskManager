/**
 * 生成 Mac 版的发布产物（ADR-021 第 5 节），只能在 Apple 芯片的 Mac 上跑：
 *
 *   output/package-mac/AyanamiTaskManager.app
 *   output/package-mac/atm-<v>-macos-arm64.tar.gz          上面那个 .app
 *   output/package-mac/atm-<v>-macos-arm64.tar.gz.sha256
 *   output/package-mac/install-mac.sh                       填好版本号的安装脚本
 *
 *   pnpm exec tsx scripts/package-mac.ts              # 构建全部并打包
 *   pnpm exec tsx scripts/package-mac.ts --no-build   # 只重新打包已有的构建产物
 *
 * 只有 ad-hoc 签名（没有付费的开发者账号）：经安装脚本用 curl 下载的包不带隔离标记，能直接打开。
 */
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { basename, join, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { stampAgentGuide } from "../apps/desktop/src/agent-guide-stamp.js";
import { resolveAgentGuideBuild } from "./agent-guide-build.js";
import { macText } from "./mac-text.js";
import {
  buildMachinePathNeedles,
  findBuildMachinePath,
  findTestBuildMarkers,
} from "./package-content-policy.js";
import { cargoHome, releaseRustEnv } from "./rust-build-env.js";
import {
  buildThirdPartyNotices,
  LICENSE_TEXT_PENDING,
  MAC_PACKAGE,
  THIRD_PARTY_NOTICES,
} from "./third-party-notices.js";

export const BUNDLE_ID = "com.ayanamislover.atm";
const NAME = "AyanamiTaskManager";
const NATIVE = "apps/desktop/native";
/** 里面只有 128 与 256 两种大小：再小的图 macOS 26 认不出圆角的外形，会垫上一块灰底。 */
const ICON = join(NATIVE, "host-mac", "assets", `${NAME}.icns`);

const run = (command: string, args: string[], cwd: string, env = process.env): void => {
  const result = spawnSync(command, args, { cwd, env, stdio: "inherit" });
  if (result.status !== 0)
    throw new Error(`BUILD_FAILED: ${command} ${args.join(" ")} 退出 ${String(result.status)}`);
};

export const packageName = (version: string): string => `atm-${version}-macos-arm64.tar.gz`;

/** 平时只在菜单栏（LSUIElement），打开窗口时程序自己进 Dock；右键菜单等系统文字跟着系统语言走。 */
export function infoPlist(version: string): string {
  const text = (value: string) => `<string>${value}</string>`;
  const entries: ReadonlyArray<readonly [string, string]> = [
    ["CFBundleDevelopmentRegion", text("zh-Hans")],
    ["CFBundleLocalizations", `<array>${text("zh-Hans")}${text("en")}</array>`],
    ["CFBundleExecutable", text(NAME)],
    ["CFBundleIconFile", text(NAME)],
    ["CFBundleIdentifier", text(BUNDLE_ID)],
    ["CFBundleInfoDictionaryVersion", text("6.0")],
    ["CFBundleName", text(NAME)],
    ["CFBundlePackageType", text("APPL")],
    ["CFBundleShortVersionString", text(version)],
    ["CFBundleVersion", text(version)],
    ["LSApplicationCategoryType", text("public.app-category.developer-tools")],
    ["LSMinimumSystemVersion", text("13.0")],
    ["LSUIElement", "<true/>"],
    ["NSHighResolutionCapable", "<true/>"],
    ["NSHumanReadableCopyright", text("AGPL-3.0-only")],
    ["NSLocalNetworkUsageDescription", text("让你的另一台电脑连到这台 Mac 上的 ATM。")],
    ["NSPrincipalClass", text("NSApplication")],
  ];
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
    '<plist version="1.0">',
    "<dict>",
    ...entries.map(([key, value]) => `\t<key>${key}</key>\n\t${value}`),
    "</dict>",
    "</plist>",
    "",
  ].join("\n");
}

/** 发出去的安装脚本自己知道要装哪个版本。 */
export function stampInstaller(script: string, version: string): string {
  const blank = 'VERSION=""';
  if (script.split(blank).length !== 2) throw new Error("INSTALLER_VERSION_LINE_MISSING");
  return script.replace(blank, `VERSION="${version}"`);
}

function files(directory: string): string[] {
  return readdirSync(directory, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => join(entry.parentPath, entry.name));
}

function build(root: string): void {
  run(
    process.execPath,
    ["node_modules/vite/bin/vite.js", "build", "--config", "apps/desktop/vite.config.ts"],
    root,
  );
  const cargo = (cwd: string, args: string[]) =>
    run("cargo", ["build", "--release", "--locked", ...args], cwd, releaseRustEnv(root));
  cargo(join(root, NATIVE, "mcp-shim"), ["--bin", "atm-mcp"]);
  cargo(join(root, NATIVE), ["-p", "atm-host-mac", "-p", "atm-cli"]);
}

function assemble(root: string, app: string, version: string): void {
  const contents = join(app, "Contents");
  const macos = join(contents, "MacOS");
  const resources = join(contents, "Resources");
  mkdirSync(macos, { recursive: true });
  mkdirSync(resources, { recursive: true });
  const release = join(root, NATIVE, "target", "release");
  for (const [from, to] of [
    [join(release, "atm-host-mac"), NAME],
    [join(release, "atm"), "atm"],
    [join(root, NATIVE, "mcp-shim", "target", "release", "atm-mcp"), "atm-mcp"],
  ] as const) {
    if (!existsSync(from)) throw new Error(`NATIVE_ARTIFACT_MISSING: ${from}`);
    copyFileSync(from, join(macos, to));
    chmodSync(join(macos, to), 0o755);
  }
  writeFileSync(join(contents, "Info.plist"), infoPlist(version));
  copyFileSync(join(root, ICON), join(resources, basename(ICON)));
  copyFileSync(join(root, "LICENSE"), join(resources, "LICENSE"));
  cpSync(join(root, "apps", "desktop", "dist", "renderer"), join(resources, "renderer"), {
    recursive: true,
  });
  // Agent 文档：说明书、docs 与 Skills。docs/assets 是仓库首页的图，不带。
  const pictures = join(root, "docs", "assets");
  cpSync(join(root, "docs"), join(resources, "docs"), {
    recursive: true,
    filter: (source) => source !== pictures,
  });
  cpSync(join(root, "integrations"), join(resources, "integrations"), { recursive: true });
  const guide = readFileSync(join(root, "ATM_AGENT_GUIDE.md"), "utf8");
  writeFileSync(
    join(resources, "ATM_AGENT_GUIDE.md"),
    stampAgentGuide(guide, resolveAgentGuideBuild(root)),
  );
  for (const file of files(resources).filter((name) => name.endsWith(".md")))
    writeFileSync(file, macText(readFileSync(file, "utf8")));
  const notices = buildThirdPartyNotices(root, MAC_PACKAGE);
  if (notices.includes(LICENSE_TEXT_PENDING)) throw new Error("PACKAGED_LICENSE_TEXT_MISSING");
  writeFileSync(join(resources, THIRD_PARTY_NOTICES), notices);
}

/** 测试构建的痕迹、打包人自己的路径都不能出现在发出去的字节里。 */
function check(root: string, app: string): void {
  const needles = buildMachinePathNeedles([homedir(), cargoHome(), root]);
  for (const file of files(app)) {
    const bytes = readFileSync(file);
    const found = findBuildMachinePath(bytes, needles);
    if (found !== null)
      throw new Error(`PACKAGED_CONTENT_MAINTAINER_PATH: ${relative(app, file)} (${found})`);
    if (!file.includes("/Contents/MacOS/")) continue;
    const markers = findTestBuildMarkers(bytes);
    if (markers.length > 0)
      throw new Error(`PACKAGED_TEST_BUILD: ${relative(app, file)} (${markers.join(", ")})`);
  }
}

/** 里面的可执行文件先签，再签整个包。 */
function sign(app: string): void {
  const codesign = (...args: string[]) => run("codesign", ["--force", "--sign", "-", ...args], app);
  for (const name of ["atm", "atm-mcp"])
    codesign("--identifier", `${BUNDLE_ID}.${name}`, join(app, "Contents", "MacOS", name));
  codesign(app);
  run("codesign", ["--verify", "--deep", "--strict", app], app);
}

export function packageMac(input: { root: string; build: boolean }): string {
  if (process.platform !== "darwin" || process.arch !== "arm64")
    throw new Error("PACKAGE_MAC_NEEDS_APPLE_SILICON: 只能在 Apple 芯片的 Mac 上打包");
  const root = resolve(input.root);
  const { version } = JSON.parse(readFileSync(join(root, "package.json"), "utf8")) as {
    version: string;
  };
  if (input.build) build(root);
  const out = join(root, "output", "package-mac");
  rmSync(out, { recursive: true, force: true });
  const app = join(out, `${NAME}.app`);
  assemble(root, app, version);
  check(root, app);
  sign(app);
  const archive = join(out, packageName(version));
  // 不加这个，tar 会把扩展属性另存成 `._` 开头的文件，解开后签名就对不上。
  const env = { ...process.env, COPYFILE_DISABLE: "1" };
  run("/usr/bin/tar", ["-czf", archive, "-C", out, `${NAME}.app`], out, env);
  const digest = createHash("sha256").update(readFileSync(archive)).digest("hex");
  writeFileSync(`${archive}.sha256`, `${digest}  ${basename(archive)}\n`);
  const installer = readFileSync(join(root, "scripts", "install-mac.sh"), "utf8");
  writeFileSync(join(out, "install-mac.sh"), stampInstaller(installer, version), { mode: 0o755 });
  return archive;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href)
  console.log(packageMac({ root: process.cwd(), build: !process.argv.includes("--no-build") }));
