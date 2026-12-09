import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { LanguageSetting } from "../src/features/language-setting.js";
import { LanguageProvider, type LanguageBridge, type LanguageState } from "../src/i18n/index.js";
import { LanguageNoticeBanner } from "../src/shell/language-banner.js";

// ADR-018 第 2 节：首帧语言来自宿主注入的状态；设置页的选择与首次升级横幅读同一个 Provider。
// 交互（切换、确认的调用顺序）在 apps/desktop/e2e/language.spec.ts 里用真实浏览器验收。
function render(state: LanguageState, child: ReactNode): string {
  const bridge: LanguageBridge = { language: state, getLanguage: async () => state };
  return renderToStaticMarkup(createElement(LanguageProvider, { bridge }, child));
}

const english: LanguageState = { preference: "en", resolved: "en", source: "preference" };

describe("语言 Provider", () => {
  it("首帧就用宿主注入的语言，不先渲染一屏中文", () => {
    const markup = render(english, createElement(LanguageSetting, { notify: () => undefined }));
    expect(markup).toContain('aria-label="Interface language"');
    expect(markup).toContain("<span>English</span>");
    expect(markup).not.toMatch(/\p{Script=Han}/u);
  });

  it("语言名用本名：两种界面下选项都是「简体中文」「English」，只有「跟随系统」翻译", () => {
    const zh = render(
      { preference: "zh-CN", resolved: "zh-CN", source: "preference" },
      createElement(LanguageSetting, { notify: () => undefined }),
    );
    expect(zh).toContain('aria-label="界面语言"');
    expect(zh).toContain("<span>简体中文</span>");
  });

  it("ATM_LANG 钉住时才有 info 图标，说明放在 tooltip 里，不加常驻文字", () => {
    const pinned = render(
      { ...english, source: "env" },
      createElement(LanguageSetting, { notify: () => undefined }),
    );
    expect(pinned).toMatch(/class="atm-info-tip" role="img" aria-label="[^"]*ATM_LANG/u);
    expect(
      render(english, createElement(LanguageSetting, { notify: () => undefined })),
    ).not.toContain("atm-info-tip");
  });

  it("横幅只在记录为 pending 时出现，中英两行并列", () => {
    const pending = render(
      { preference: "system", resolved: "en", source: "system", notice: "pending" },
      createElement(LanguageNoticeBanner),
    );
    expect(pending).toContain("The interface now follows your Windows display language.");
    expect(pending).toContain("界面语言现在跟随 Windows 显示语言。");
    expect(pending).toContain("切换为简体中文");
    expect(pending).not.toContain('role="dialog"');
    for (const notice of ["undecided", "none", "done", undefined] as const) {
      const state: LanguageState = { preference: "system", resolved: "en", source: "system" };
      expect(
        render(notice ? { ...state, notice } : state, createElement(LanguageNoticeBanner)),
        String(notice),
      ).toBe("");
    }
  });

  it("renderer 在最外层挂 Provider：窗口按钮、应用本体、缩放把手都在里面", () => {
    const renderer = readFileSync(join(process.cwd(), "apps/desktop/src/renderer.tsx"), "utf8");
    const tree = /createRoot\(root\)\.render\(([\s\S]*)\);\s*$/u.exec(renderer)?.[1] ?? "";
    const open = tree.indexOf("<LanguageProvider");
    const close = tree.indexOf("</LanguageProvider>");
    expect(open).toBeGreaterThan(-1);
    for (const element of [
      "<DesktopWindowChrome",
      "<AyanamiTaskManager",
      "<DesktopWindowEdges",
      "<RendererReadySignal",
    ]) {
      const at = tree.indexOf(element);
      expect(at, element).toBeGreaterThan(open);
      expect(at, element).toBeLessThan(close);
    }
    expect(tree).toContain("bridge: desktop");
    // 窗口按钮的文字来自目录，不留中文字面量。
    const chrome = /function DesktopWindowChrome[\s\S]*?\n\}\n/u.exec(renderer)?.[0] ?? "";
    expect(chrome).toContain("useT()");
    expect(chrome).not.toMatch(/\p{Script=Han}/u);
  });
});
