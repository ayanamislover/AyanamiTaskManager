import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve, sep } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { resolveAgentGuideBuild } from "../../../scripts/agent-guide-build.js";
import { APP_LAYOUT, assembleAppDirectory } from "../../../scripts/app-layout.js";
import { findForbiddenPackagedEntries } from "../../../scripts/package-content-policy.js";
import {
  buildAgentDocumentationManifest,
  buildStampedSourceManifest,
  compareAgentDocumentationManifests,
} from "../src/agent-documentation-manifest.js";
import {
  agentGuideStampLine,
  readAgentGuideBuild,
  stampAgentGuide,
} from "../src/agent-guide-stamp.js";

const root = resolve(__dirname, "../../..");
const sourceGuide = readFileSync(join(root, "ATM_AGENT_GUIDE.md"), "utf8");
const build = { version: "1.2.3", commit: "0123456789ab" };
const temporary: string[] = [];

afterEach(() => {
  for (const directory of temporary.splice(0)) rmSync(directory, { recursive: true, force: true });
});

function scratch(): string {
  const directory = mkdtempSync(join(tmpdir(), "atm-guide-stamp-"));
  temporary.push(directory);
  return directory;
}

// ATM-T-0412：两个 Agent 会话各自比对 guide 副本的字节数和 mtime，才确认本机那份是旧构建。
describe("Agent Guide 构建戳", () => {
  it("源仓那份不带戳：戳只存在于打包产物，源文件不会每次构建都变", () => {
    expect(readAgentGuideBuild(sourceGuide)).toBeNull();
  });

  it("在一级标题下插入一行戳，其余逐字不变，并能读回版本与 commit", () => {
    const stamped = stampAgentGuide(sourceGuide, build);
    expect(readAgentGuideBuild(stamped)).toEqual(build);
    const lines = stamped.split("\n");
    expect(lines[0]).toBe(sourceGuide.split("\n")[0]);
    expect(lines[2]).toBe(agentGuideStampLine(build));
    expect(stamped.replace(`${agentGuideStampLine(build)}\n\n`, "")).toBe(sourceGuide);
    expect(() => stampAgentGuide(stamped, build)).toThrow("AGENT_GUIDE_ALREADY_STAMPED");
  });

  it("CRLF 的工作区文件盖戳后不混入裸 LF", () => {
    const crlf = sourceGuide.replaceAll("\n", "\r\n");
    const stamped = stampAgentGuide(crlf, build);
    expect(stamped.replaceAll("\r\n", "")).not.toContain("\n");
    expect(readAgentGuideBuild(stamped)).toEqual(build);
  });

  it("拒绝说不清来历的版本或 commit，以及缺标题的 guide", () => {
    expect(() => stampAgentGuide(sourceGuide, { version: "dev", commit: build.commit })).toThrow(
      "VERSION_INVALID",
    );
    expect(() => stampAgentGuide(sourceGuide, { version: "1.2.3", commit: "HEAD" })).toThrow(
      "COMMIT_INVALID",
    );
    expect(() => stampAgentGuide("no title\n", build)).toThrow("AGENT_GUIDE_TITLE_MISSING");
    const dirty = stampAgentGuide(sourceGuide, { ...build, commit: "0123456789ab-dirty" });
    expect(readAgentGuideBuild(dirty)?.commit).toBe("0123456789ab-dirty");
  });

  it("构建身份取自 package.json 与 HEAD，工作区有已跟踪改动时带 -dirty", () => {
    const version = JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;
    const answers = (status: string) => (args: string[]) =>
      args[0] === "rev-parse" ? "0123456789ab\n" : status;
    expect(resolveAgentGuideBuild(root, answers(""))).toEqual({
      version,
      commit: "0123456789ab",
    });
    expect(resolveAgentGuideBuild(root, answers(" M README.md\n")).commit).toBe(
      "0123456789ab-dirty",
    );
  });

  it("装配的版本目录盖戳后与「源仓盖戳」的期望 manifest 完全一致；漏盖则只有 guide 一项不符", () => {
    const dir = scratch();
    const stub = join(dir, "stub.exe");
    writeFileSync(stub, "");
    const resourcesOf = (target: string, stampedGuide?: string) =>
      join(
        assembleAppDirectory({
          root,
          target: join(dir, target),
          hostExe: stub,
          ...(stampedGuide === undefined ? {} : { stampedGuide }),
        }),
        APP_LAYOUT.resources,
      );

    const unstamped = compareAgentDocumentationManifests(
      buildStampedSourceManifest(root, build),
      buildAgentDocumentationManifest(resourcesOf("plain"), "bundled"),
    );
    expect(unstamped.map((mismatch) => mismatch.path)).toEqual(["ATM_AGENT_GUIDE.md"]);

    const resources = resourcesOf("stamped", stampAgentGuide(sourceGuide, build));
    expect(
      compareAgentDocumentationManifests(
        buildStampedSourceManifest(root, build),
        buildAgentDocumentationManifest(resources, "bundled"),
      ),
    ).toEqual([]);
    expect(
      readAgentGuideBuild(readFileSync(join(resources, "ATM_AGENT_GUIDE.md"), "utf8")),
    ).toEqual(build);
  });

  // packaged-smoke 用同一套函数核对「源仓 → 包 → 装出去的」三份文档：漂移、缺失、多余都要认得出来。
  it("manifest 认得出内容漂移、缺失和额外文件，不把用户的知识库算进来", () => {
    const dir = scratch();
    const bundled = join(dir, "bundled");
    const data = join(dir, "data");
    const write = (path: string, text: string) => {
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, text, "utf8");
    };
    write(join(bundled, "ATM_AGENT_GUIDE.md"), "# Guide\n");
    write(join(bundled, "docs", "agent-integration.md"), "integration\n");
    write(join(bundled, "docs", "adr", "ADR-001.md"), "adr\n");
    write(join(bundled, "integrations", "skills", "atm-task", "SKILL.md"), "skill\n");
    cpSync(join(bundled, "ATM_AGENT_GUIDE.md"), join(data, "ATM_AGENT_GUIDE.md"));
    cpSync(join(bundled, "docs"), join(data, "docs"), { recursive: true });
    cpSync(join(bundled, "integrations", "skills"), join(data, "skills"), { recursive: true });
    write(join(data, "knowledge", "imported.md"), "# 用户自己的知识\n");

    const expected = buildAgentDocumentationManifest(bundled, "bundled");
    expect(expected.entries.map((entry) => entry.path).sort()).toEqual([
      "ATM_AGENT_GUIDE.md",
      "docs/adr/ADR-001.md",
      "docs/agent-integration.md",
      "skills/atm-task/SKILL.md",
    ]);
    const mismatches = () =>
      compareAgentDocumentationManifests(
        expected,
        buildAgentDocumentationManifest(data, "installed"),
      ).map(({ kind, path }) => `${kind} ${path}`);
    expect(mismatches()).toEqual([]);

    const tracked = join(data, "docs", "agent-integration.md");
    writeFileSync(tracked, "integration\ndrift\n", "utf8");
    expect(mismatches()).toEqual(["content docs/agent-integration.md"]);
    // 长度一样、内容不同也要认出来：只比字节数不够。
    writeFileSync(tracked, "INTEGRATION\n", "utf8");
    expect(mismatches()).toEqual(["content docs/agent-integration.md"]);
    write(join(data, "docs", "extra-after-install.md"), "extra\n");
    rmSync(tracked);
    expect(mismatches()).toEqual([
      "missing docs/agent-integration.md",
      "extra docs/extra-after-install.md",
    ]);
  });

  // 3.4.0 第一次打包时才发现：docs 里放了给用例生成向量的 .mjs，整套流水线跑到打包才红。
  it("真仓库的 docs 与 integrations 拼进包里，没有一个是包内容守卫禁止的", () => {
    const dir = scratch();
    const stub = join(dir, "stub.exe");
    writeFileSync(stub, "");
    const target = assembleAppDirectory({ root, target: join(dir, "app"), hostExe: stub });
    const entries = readdirSync(target, { recursive: true, withFileTypes: true })
      .filter((entry) => entry.isFile())
      .map((entry) => relative(target, join(entry.parentPath, entry.name)).split(sep).join("/"));
    expect(entries.length).toBeGreaterThan(20);
    expect(findForbiddenPackagedEntries(entries)).toEqual([]);
  });
});
