import { describe, expect, it } from "vitest";
import { offendingFiles, read, scanFiles, scanSource, surfaceProblems } from "./i18n-guard.js";

// ADR-018 第 5 节：生产代码不得有中文字面量、可见位置不得有裸字面量。迁移期的待办清单（棘轮）在 T-1237 删除，
// 扫描面里一个违规都不许有。规则实现在 i18n-guard.ts，这里是对整个扫描面的断言与逐条阳性对照。

const files = scanFiles();

describe("界面文字守卫：整个扫描面", () => {
  it("扫描面不少于 60 个文件，点名的文件都在", () => {
    expect(surfaceProblems(files)).toEqual([]);
  });

  it("扫描面里没有中文字面量、没有可见位置的裸字面量", () => {
    const leaks = [...offendingFiles(files).values()]
      .flat()
      .map(({ file, line, kind, text }) => `${file}:${line} ${kind} ${JSON.stringify(text)}`);
    expect(leaks).toEqual([]);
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

  it("扫描根被改成空目录时报红", () => {
    expect(surfaceProblems(scanFiles("packages/ui/test/no-such-root", []))).not.toEqual([]);
  });
});
