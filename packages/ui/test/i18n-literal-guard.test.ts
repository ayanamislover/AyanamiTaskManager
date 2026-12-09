import { existsSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  INITIAL_PENDING_FILE,
  PENDING_FILE,
  addedSinceBaseline,
  baselineRef,
  baselineVerdict,
  isCi,
  offendingFiles,
  parseList,
  ratchetProblems,
  read,
  readBaseline,
  repositoryRoot,
  scanFiles,
  scanSource,
  sha256,
  surfaceProblems,
} from "./i18n-guard.js";

// ADR-018 第 5 节：生产代码不得有中文字面量、可见位置不得有裸字面量；迁移期的待办清单只能缩小。
// 规则实现在 i18n-guard.ts，这里是对整个扫描面的断言与逐条阳性对照。

/** 初始清单（T-1233 定稿）的 SHA-256。清单只能缩小：当前清单必须是它的子集，新文件进不来。 */
const INITIAL_PENDING_SHA256 = "93748148a204a187922982961140f8b68bbb149ac548c4e444f21849d94e4e6d";

const exists = (file: string) => existsSync(join(repositoryRoot, file));
const files = scanFiles();
const offending = offendingFiles(files);
const pending = parseList(read(PENDING_FILE));
const initial = parseList(read(INITIAL_PENDING_FILE));

describe("界面文字守卫：整个扫描面", () => {
  it("扫描面不少于 60 个文件，点名的文件都在", () => {
    expect(surfaceProblems(files)).toEqual([]);
  });

  it("不在待办清单里的文件没有中文字面量、没有可见位置的裸字面量", () => {
    const leaks = [...offending]
      .filter(([file]) => !pending.includes(file))
      .flatMap(([, findings]) => findings)
      .map(({ file, line, kind, text }) => `${file}:${line} ${kind} ${JSON.stringify(text)}`);
    expect(leaks).toEqual([]);
  });

  it("待办清单：存在、不重复、排序、仍有违规、都在初始清单里", () => {
    expect(sha256(read(INITIAL_PENDING_FILE))).toBe(INITIAL_PENDING_SHA256);
    expect(ratchetProblems(pending, initial, new Set(offending.keys()), exists)).toEqual([]);
  });

  it("待办清单相对基线只缩不增（PR 取目标分支，CI 的 push 取 HEAD^1，本地取 origin/main）", (context) => {
    const verdict = baselineVerdict(readBaseline(baselineRef()), initial);
    if (verdict.action === "fail") throw new Error(verdict.why);
    if (verdict.action === "skip") {
      console.warn(verdict.why);
      context.skip();
      return;
    }
    expect(addedSinceBaseline(pending, verdict.list), `baseline ${verdict.ref}`).toEqual([]);
  });
});

describe("界面文字守卫：阳性对照", () => {
  const dialogsFile = "packages/ui/src/components/atm-dialogs.tsx";
  const dialogs = read(dialogsFile);
  const mutate = (from: string, to: string) => {
    expect(dialogs, from).toContain(from);
    return scanSource(dialogsFile, dialogs.replace(from, to));
  };

  it("对照组：已迁移的真实文件本身是干净的", () => {
    expect(scanSource(dialogsFile, dialogs)).toEqual([]);
  });

  it("把 t.x.y 换回中文字面量、JSX 文本、aria-label、模板第二段的中文，都报出这个文件", () => {
    const cases: Array<[string, string, "cjk" | "bare"]> = [
      ["{t.common.cancel}", '{"设置"}', "cjk"],
      ["{t.common.cancel}", "取消", "cjk"],
      ["aria-label={t.common.close}", 'aria-label="关闭"', "cjk"],
      ["`atm-dialog-title-${request.id}`", "`atm-dialog-title-${request.id}标题`", "cjk"],
    ];
    for (const [from, to, kind] of cases) {
      const findings = mutate(from, to);
      expect(
        findings.map((f) => [f.file, f.kind]),
        to,
      ).toContainEqual([dialogsFile, kind]);
    }
  });

  it('中文界面漏英文：<button>Settings</button>、{ label: "Restore" }、aria-label="Close" 都报', () => {
    const cases: Array<[string, string]> = [
      ["{t.common.cancel}", "Settings"],
      ["{t.common.cancel}", '{"Settings"}'],
      ["aria-label={t.common.close}", 'aria-label="Close"'],
      ["const cancel = () =>", 'const restore = { label: "Restore" };\n  const cancel = () =>'],
    ];
    for (const [from, to] of cases) {
      expect(
        mutate(from, to).map((f) => f.kind),
        to,
      ).toContain("bare");
    }
  });

  it("注释、JSDoc、className、机器标识不报", () => {
    const source = [
      "// 中文注释",
      "/** 中文 JSDoc */",
      "export function X() {",
      '  if (!document) throw new Error("ROOT_ELEMENT_MISSING");',
      '  return <div className="atm-x" data-testid="x" role="status" />;',
      "}",
    ].join("\n");
    expect(scanSource("packages/ui/src/features/x.tsx", source)).toEqual([]);
  });

  it("两条检查的范围：英文目录的 title 通过，同样写在组件里报红；英文目录混进中文报红，中文目录通过", () => {
    const entry = 'export const x = { title: "Projects" };';
    expect(scanSource("packages/ui/src/i18n/en/x.ts", entry)).toEqual([]);
    expect(scanSource("packages/ui/src/features/x.tsx", entry).map((f) => f.kind)).toEqual([
      "bare",
    ]);
    const chinese = 'export const x = { title: "项目" };';
    expect(scanSource("packages/ui/src/i18n/en/x.ts", chinese).map((f) => f.kind)).toEqual(["cjk"]);
    expect(scanSource("packages/ui/src/i18n/zh-CN/x.ts", chinese)).toEqual([]);
    expect(scanSource("packages/ui/src/i18n/fixed.ts", chinese)).toEqual([]);
  });

  it("评审 r1 P2-02：全大写不是豁免——按钮文字、aria-label、对象 label、notify 里的大写英文都报", () => {
    const cases = [
      "export const A = () => <button>DELETE</button>;",
      'export const A = () => <button aria-label="CLOSE" />;',
      'export const item = { label: "RESTORE" };',
      'notify("SAVED");',
      'export const A = () => <span title="ATM_DIALOG_PROVIDER_MISSING" />;',
      'throw new Error("DELETE");',
      'throw new Error("Provider missing");',
    ];
    for (const source of cases) {
      expect(
        scanSource("packages/ui/src/features/x.tsx", source).map((f) => f.kind),
        source,
      ).toEqual(["bare"]);
    }
    // 只有 new Error 的参数位置、带下划线的错误码放行。
    expect(
      scanSource(
        "packages/ui/src/features/x.tsx",
        'throw new Error("ATM_DIALOG_PROVIDER_MISSING");',
      ),
    ).toEqual([]);
  });

  it("notify / dialogs.confirm / new Error 的参数是可见位置", () => {
    const source = [
      'notify("Saved");',
      'void dialogs.confirm({ title: t.x, message: "Delete it?" });',
      'void dialogs.prompt("Name");',
      'throw new Error("Something broke");',
    ].join("\n");
    expect(scanSource("packages/ui/src/features/x.ts", source)).toHaveLength(4);
  });

  it("待办清单：不存在的路径、重复、已经干净的文件、初始清单外的文件，各自报红", () => {
    const real = initial[0]!;
    const clean = dialogsFile;
    const offendingSet = new Set([real, "packages/ui/src/new-file.tsx"]);
    const check = (list: string[]) => ratchetProblems(list, initial, offendingSet, exists);
    expect(check([real])).toEqual([]);
    expect(check([real, "packages/ui/src/gone.tsx"]).join()).toMatch(/missing: .*gone\.tsx/u);
    expect(check([real, real]).join()).toContain("duplicate");
    expect(check([clean]).join()).toContain("already clean");
    expect(check(["packages/ui/src/app.tsx", real].sort().reverse()).join()).toContain(
      "not sorted",
    );
    const outside = "packages/ui/src/new-file.tsx";
    expect(ratchetProblems([outside], initial, offendingSet, () => true).join()).toContain(
      "not in the initial list",
    );
  });

  it("迁出后再加回：集合差相对基线报红，而离线规则对同一输入不报", () => {
    const a = initial[0]!;
    const baseline = initial.filter((file) => file !== a);
    const current = [...baseline, a].sort();
    // A 被加回了硬编码文案：它仍有违规、仍在初始清单里，离线规则拦不住。
    expect(ratchetProblems(current, initial, new Set(current), () => true)).toEqual([]);
    expect(addedSinceBaseline(current, baseline)).toEqual([a]);
  });

  it("扫描根被改成空目录时报红", () => {
    expect(surfaceProblems(scanFiles("packages/ui/test/no-such-root", []))).not.toEqual([]);
  });

  it("CI 上的基线引用按事件取；CI=1、CI=true、GITHUB_ACTIONS=true 都算 CI", () => {
    expect(baselineRef({ GITHUB_BASE_REF: "main", CI: "true" })).toBe("origin/main");
    for (const env of [{ CI: "true" }, { CI: "1" }, { CI: "TRUE" }, { GITHUB_ACTIONS: "true" }]) {
      expect(isCi(env), JSON.stringify(env)).toBe(true);
      expect(baselineRef(env), JSON.stringify(env)).toBe("HEAD^1");
    }
    for (const env of [{}, { CI: "0" }, { CI: "false" }, { CI: "" }]) {
      expect(isCi(env), JSON.stringify(env)).toBe(false);
      expect(baselineRef(env), JSON.stringify(env)).toBe("origin/main");
    }
  });

  it("P1：CI 环境取不到基线（引用解析不出 / 缺父提交）报红，本地跳过", () => {
    // 真实仓库里一个不存在的引用。
    const missing = readBaseline("refs/heads/no-such-branch-for-i18n");
    expect(missing.kind).toBe("unresolved");
    for (const env of [{ CI: "1" }, { CI: "true" }, { GITHUB_ACTIONS: "true" }]) {
      expect(baselineVerdict(missing, initial, env).action, JSON.stringify(env)).toBe("fail");
    }
    expect(baselineVerdict(missing, initial, {}).action).toBe("skip");
    // 浅检出没有父提交：`HEAD^1` 解析不出。
    const shallow = readBaseline("HEAD^1", (args) => {
      if (args[0] === "rev-parse") throw new Error("fatal: ambiguous argument 'HEAD^1'");
      throw new Error("not reached");
    });
    expect(shallow.kind).toBe("unresolved");
    expect(baselineVerdict(shallow, initial, { CI: "1" }).action).toBe("fail");
  });

  it("P1：引用在但读不出（列树失败、读文件失败、清单损坏）不当成没有清单，CI 上报红", () => {
    const ok = () => "";
    const cases: Array<[string, (args: string[]) => string]> = [
      [
        "ls-tree fails",
        (args) => {
          if (args[0] === "ls-tree") throw new Error("fatal: not a tree object");
          return ok();
        },
      ],
      [
        "show fails",
        (args) => {
          if (args[0] === "ls-tree") return `100644 blob abc\t${PENDING_FILE}\n`;
          if (args[0] === "show") throw new Error("fatal: bad object");
          return ok();
        },
      ],
      [
        "corrupt list",
        (args) => {
          if (args[0] === "ls-tree") return `100644 blob abc\t${PENDING_FILE}\n`;
          if (args[0] === "show") return "{ not json";
          return ok();
        },
      ],
    ];
    for (const [name, git] of cases) {
      const baseline = readBaseline("HEAD^1", git);
      expect(baseline.kind, name).toBe("unreadable");
      expect(baselineVerdict(baseline, initial, { CI: "1" }).action, name).toBe("fail");
      expect(baselineVerdict(baseline, initial, {}).action, name).toBe("skip");
    }
    // 只有树里确定没有这个路径时才回退初始清单。
    const absent = readBaseline("HEAD^1", ok);
    expect(absent.kind).toBe("initial");
    expect(baselineVerdict(absent, initial, { CI: "1" })).toEqual({
      action: "check",
      ref: "HEAD^1",
      list: initial,
    });
  });
});
