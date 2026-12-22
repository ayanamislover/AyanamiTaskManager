import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const root = process.cwd();
const read = (path: string) => readFileSync(join(root, path), "utf8");

/** 宿主注入页面的 window.ayanamiDesktop 桥（取代 Electron 的 preload）。 */
function bridgeScript(): string {
  const source = read("apps/desktop/native/host/src/bridge.rs");
  const script = /const INIT_SCRIPT: &str = r#"([\s\S]*?)"#;/u.exec(source)?.[1];
  if (script === undefined) throw new Error("INIT_SCRIPT block not found");
  return script;
}

describe("runtime secret safety guards", () => {
  it("keeps the legacy token filename confined to cleanup compatibility code", () => {
    const candidates = [
      "apps/daemon/src/runtime-discovery.ts",
      "apps/daemon/src/main.ts",
      "apps/desktop/src/renderer.tsx",
      "apps/desktop/native/host/src/bridge.rs",
      "apps/desktop/native/host/src/child_env.rs",
      "apps/desktop/native/host/src/headless.rs",
      "packages/cli/src/index.ts",
      "packages/cli/src/runtime.ts",
    ];
    const occurrences = candidates.filter((path) => read(path).includes("local.token"));
    expect(occurrences).toEqual(["apps/daemon/src/runtime-discovery.ts"]);

    const legacyWriter = (source: string) =>
      /(?:writeFileSync|copyFileSync|\.writeFile)\([^)]*local\.token/u.test(source);
    expect(legacyWriter('writeFileSync(join(runtime, "local.token"), token)')).toBe(true);
    for (const path of occurrences) expect(legacyWriter(read(path)), path).toBe(false);
  });

  it("does not publish a CLI token argument or expose the descriptor through the page bridge", () => {
    const cli = read("packages/cli/src/index.ts");
    expect(cli).not.toContain("--token");
    expect(cli).not.toContain("--endpoint");
    const exposes = (script: string): string[] =>
      [/\bruntime\s*:/u, /getRuntime/u, /\btoken\b/iu, /daemon\.json/u]
        .filter((pattern) => pattern.test(script))
        .map(String);
    const script = bridgeScript();
    expect(exposes(script)).toEqual([]);
    expect(script).toContain('runtimeRequest: (input) => call("runtimeRequest", [input])');
    // 阳性对照
    expect(exposes(`${script}\n    runtime: () => call("getRuntime", []),`)).toHaveLength(2);
  });

  it("the page bridge and renderer never expose the daemon descriptor or raw token", () => {
    const bridge = read("apps/desktop/native/host/src/bridge.rs");
    const renderer = read("apps/desktop/src/renderer.tsx");
    expect(bridge).toContain("const INIT_SCRIPT: &str");
    expect(bridge).not.toMatch(/getRuntime|atm:get-runtime/u);
    expect(bridge).not.toMatch(/\bruntime\s*[:,]/u);
    expect(renderer).not.toContain("desktop?.runtime");
    expect(renderer).toContain("desktop.runtimeRequest");
  });

  // 3.0 没有用户凭证：界面的请求在宿主进程里直接分发，HTTP 只认 Agent token（atm-http 自己的用例守着）。
  // 2.x 那一套（ATM-T-0503）不许从宿主、写 daemon.json 的 runtime、写客户端配置的 agents 里回来。
  it("keeps a user credential out of the host, daemon.json and the Agent configs", () => {
    const sources = Object.fromEntries(
      ["host", "runtime", "agents"].flatMap((crate) => {
        const directory = `apps/desktop/native/${crate}/src`;
        return readdirSync(join(root, directory))
          .filter((name) => name.endsWith(".rs"))
          .map((name) => [`${crate}/${name}`, read(`${directory}/${name}`)]);
      }),
    ) as Record<string, string>;
    const leaks = (files: Record<string, string>): string[] =>
      Object.keys(files).filter((name) => /user_?token/iu.test(files[name] ?? ""));
    expect(Object.keys(sources)).toEqual(
      expect.arrayContaining([
        "host/bridge.rs",
        "host/child_env.rs",
        "host/headless.rs",
        "host/app.rs",
        "runtime/entries.rs",
        "agents/config.rs",
      ]),
    );
    expect(leaks(sources)).toEqual([]);

    // 阳性对照：写回任何一处，守卫都要点名那个文件。
    for (const [name, line] of [
      ["host/bridge.rs", "let user_token = frame;"],
      ["runtime/entries.rs", '"userToken": user,'],
      ["agents/config.rs", 'env.insert("ATM_USER_TOKEN", user);'],
    ] as const)
      expect(leaks({ ...sources, [name]: `${sources[name]}\n${line}` })).toEqual([name]);
  });

  it("always rotates the desktop token, whatever the parent environment says", () => {
    const rotates = (source: string) =>
      source.includes("let token = crate::rng::hex(32);") &&
      !/env::var(?:_os)?\([^)]*token/iu.test(source);
    const entries = read("apps/desktop/native/runtime/src/entries.rs");
    expect(rotates(entries)).toBe(true);
    // 阳性对照：换成写死的，或者之后再用环境变量盖一次。
    const minted = "let token = crate::rng::hex(32);";
    expect(rotates(entries.replace(minted, 'let token = "0".repeat(64);'))).toBe(false);
    const override = 'let token = std::env::var("ATM_TOKEN").unwrap_or(token);';
    expect(rotates(entries.replace(minted, `${minted}\n    ${override}`))).toBe(false);
  });
});
