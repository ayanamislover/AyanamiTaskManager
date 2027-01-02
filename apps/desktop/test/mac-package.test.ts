import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { stampAgentGuide } from "../src/agent-guide-stamp.js";
import { MAC_APP, macText } from "../../../scripts/mac-text.js";
import { BUNDLE_ID, infoPlist, stampInstaller } from "../../../scripts/package-mac.js";
import {
  LICENSE_TEXT_PENDING,
  renderThirdPartyNotices,
} from "../../../scripts/third-party-notices.js";

const read = (path: string) => readFileSync(join(process.cwd(), path), "utf8");

// 打包与安装本身在 Mac 上真的跑（scripts/mac-smoke.ts）；这里只守不用 Mac 也看得出来的部分。安装脚本只看文字：
// Windows 上叫 bash，起来的可能是用户的 WSL。
describe("Mac 包", () => {
  it("给 Agent 看的说明书、协议与 Skills 里没有 Windows 才有的位置", () => {
    const documents = readdirSync("integrations", { recursive: true, encoding: "utf8" })
      .filter((path) => path.endsWith(".md"))
      .map((path) => join("integrations", path))
      .concat("ATM_AGENT_GUIDE.md", "docs/agent-integration.md");
    const windows = /%\w+%|\$env:|\b(?:atm|atm-mcp|AyanamiTaskManager)\.exe\b|`\w+\\\w|PowerShell/u;
    // 命令要能照抄：不留占位符，也不说位置会变。
    const placeholder = /<atm(?:\.exe)?>|更新后会变/u;
    for (const path of documents) {
      expect(macText(read(path)), path).not.toMatch(windows);
      expect(macText(read(path)), path).not.toMatch(placeholder);
    }
    // 阳性对照：没换过的说明书认得出来。
    expect(read("ATM_AGENT_GUIDE.md")).toMatch(windows);
    for (const text of ["<atm.exe>", "更新后会变"]) {
      expect(read("docs/agent-integration.md")).toContain(text);
      expect(text).toMatch(placeholder);
    }
  });

  it("换成的位置就是 Mac 上装的地方", () => {
    const guide = macText(
      stampAgentGuide(read("ATM_AGENT_GUIDE.md"), { version: "1.2.3", commit: "0123456" }),
    );
    expect(guide).toContain(`stdio 命令是 \`${MAC_APP}/Contents/MacOS/atm-mcp\``);
    expect(guide).toContain("~/Library/Application Support/AyanamiTaskManager/ATM_AGENT_GUIDE.md");
    expect(guide).toContain(
      "~/Library/Application Support/AyanamiTaskManager3/runtime/daemon.json",
    );
    expect(guide).toContain("`~/.codex/config.toml`");
    expect(guide).toContain("Application Support/Claude/claude_desktop_config.json");
    expect(guide).toContain("与 `runtime/daemon.json` 的 `version` 不一致");
    const commands = macText(read("docs/agent-integration.md"));
    expect(commands).toContain(`atm="${MAC_APP}/Contents/MacOS/atm"\n"$atm" status\n`);
    // Mac 上已经对的写法不动。
    const same = "`~/.claude/skills`、`WAITING\\_\\*`、`100%`\n";
    expect(macText(same)).toBe(same);
  });

  it("程序、登录项、安装脚本认的是同一个名字", () => {
    expect(infoPlist("1.2.3")).toContain(`<string>${BUNDLE_ID}</string>`);
    expect(infoPlist("1.2.3").split("<string>1.2.3</string>")).toHaveLength(3);
    expect(read("apps/desktop/native/host-mac/src/login_item.rs")).toContain(
      `pub const LABEL: &str = "${BUNDLE_ID}";`,
    );
    expect(read("scripts/install-mac.sh")).toContain(`LABEL="${BUNDLE_ID}"`);
  });

  it("发布的安装脚本带着版本号，下载完整才执行", () => {
    const source = read("scripts/install-mac.sh");
    expect(stampInstaller(source, "1.2.3")).toContain('\nVERSION="1.2.3"\n');
    expect(() => stampInstaller(stampInstaller(source, "1.2.3"), "1.2.4")).toThrow(
      "INSTALLER_VERSION_LINE_MISSING",
    );
    // 管道里断在半路的脚本什么都不会做：最后一行才开始执行。
    expect(source.trimEnd().split("\n").at(-1)).toBe('main "$@" </dev/null');
    // 系统自带的 bash 3.2 把紧跟着的中文也算进变量名，脚本就停在那一行：要写成 `${NAME}。`。
    expect(source.match(/\$\w+\P{ASCII}/gu)).toBeNull();
  });

  it("几种许可任选、其中有 MIT 而包里没带文本时，补标准 MIT 文本", () => {
    const text = (license: string) =>
      renderThirdPartyNotices({
        components: [
          { ecosystem: "cargo", name: "x", version: "1.0.0", license, authors: ["A"], texts: [] },
        ],
      });
    expect(text("Zlib OR Apache-2.0 OR MIT")).toContain("Permission is hereby granted");
    expect(text("Apache-2.0 AND MIT")).toContain(LICENSE_TEXT_PENDING);
    expect(text("MIT-0")).toContain(LICENSE_TEXT_PENDING);
  });
});
