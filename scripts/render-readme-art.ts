/**
 * 生成 README 的头图、数字条、结构图和功能图标（产品截图见 `render-readme-screenshot.ts`）。
 *
 *   pnpm exec tsx scripts/render-readme-art.ts
 */
import { chromium } from "@playwright/test";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { createElement, type ComponentType } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ArrowsClockwiseIcon } from "@phosphor-icons/react/dist/ssr/ArrowsClockwise";
import { BookOpenTextIcon } from "@phosphor-icons/react/dist/ssr/BookOpenText";
import { DevicesIcon } from "@phosphor-icons/react/dist/ssr/Devices";
import { KeyIcon } from "@phosphor-icons/react/dist/ssr/Key";
import { SealCheckIcon } from "@phosphor-icons/react/dist/ssr/SealCheck";
import { SignpostIcon } from "@phosphor-icons/react/dist/ssr/Signpost";
import { WORDMARK_PATH, WORDMARK_VIEW_BOX } from "../packages/ui/src/shell/wordmark-path.js";
import {
  CLIENT_DOTS,
  LANGUAGES,
  README_ASSETS,
  saveWebp,
  THEME_CSS,
  THEMES,
  type Language,
} from "./readme-theme.js";

const WIDTH = 1600;
const assets = resolve(process.cwd(), README_ASSETS);
const logo = `data:image/png;base64,${readFileSync(resolve("logo.png")).toString("base64")}`;

const HERO: Record<Language, Record<string, string>> = {
  zh: {
    title: "换一个 Session，<br>也能接着做。",
    subtitle: "AI 编程 Agent 共用的本机任务账本",
    before: "昨晚",
    beforeTask: "重写选中判定",
    beforeEnd: "上下文用完了",
    memory: "ATM 记着",
    progress: "做到 60%",
    next: "下一步：补边界用例",
    evidence: "证据：12 条用例通过",
    after: "今早",
    afterTask: "接着补边界用例",
    afterEnd: "不用重讲一遍",
  },
  en: {
    title: "New session.<br>Same project.",
    subtitle: "A local task ledger your coding agents share",
    before: "last night",
    beforeTask: "Rewrite hit testing",
    beforeEnd: "Out of context",
    memory: "ATM remembers",
    progress: "60% done",
    next: "Next: cover the edge cases",
    evidence: "Evidence: 12 tests passed",
    after: "this morning",
    afterTask: "Covering the edge cases",
    afterEnd: "No recap needed",
  },
};

/** 数字取自发布时的预算测量（Release 附带的 test-report），改版本时一起改 README 里的那张表。 */
const NUMBERS: Record<Language, ReadonlyArray<readonly [string, string, string]>> = {
  zh: [
    ["19.1", "MiB", "装好之后"],
    ["11.5", "MiB", "后台空闲内存"],
    ["127", "ms", "冷启动到可用"],
    ["1", "个进程", "收在后台时"],
  ],
  en: [
    ["19.1", "MiB", "installed"],
    ["11.5", "MiB", "idle memory"],
    ["127", "ms", "cold start to ready"],
    ["1", "process", "in the background"],
  ],
};

const FLOW: Record<Language, Record<string, string>> = {
  zh: {
    bridge: "转发，不存令牌",
    app: "本机服务、窗口、托盘",
    appTag: "一个进程",
    store: "任务、记录、知识库",
    storeTag: "一个数据库",
    other: "你的另一台电脑",
    otherNote: "局域网直连，传输前先加密",
  },
  en: {
    bridge: "forwards, stores no token",
    app: "service, window, tray",
    appTag: "One process",
    store: "tasks, records, knowledge",
    storeTag: "One database",
    other: "Your other computer",
    otherNote: "over your LAN, encrypted first",
  },
};

const ICONS: ReadonlyArray<readonly [string, ComponentType<Record<string, unknown>>]> = [
  ["resume", ArrowsClockwiseIcon as never],
  ["fix", SignpostIcon as never],
  ["review", SealCheckIcon as never],
  ["knowledge", BookOpenTextIcon as never],
  ["vault", KeyIcon as never],
  ["devices", DevicesIcon as never],
];

const CSS = `${THEME_CSS}
body { width: ${WIDTH}px; }
h1 { font: 800 74px/1.16 "Noto Sans SC", "Segoe UI Variable Display", sans-serif; letter-spacing: -0.01em; }
.hero { height: 800px; }
.row { display: flex; align-items: center; }
.avatar { border-radius: 50%; box-shadow: 0 0 0 6px var(--surface), var(--shadow-small); }
.chip { display: inline-flex; align-items: center; gap: 10px; height: 46px; padding: 0 20px; border-radius: 999px;
  background: var(--surface); box-shadow: var(--shadow-small); font-weight: 600; font-size: 20px; }
.dot { width: 12px; height: 12px; border-radius: 50%; }
.card { position: absolute; padding: 26px 30px; border-radius: 30px; background: var(--surface); box-shadow: var(--shadow); }
.who { display: flex; align-items: center; gap: 12px; color: var(--muted); font-size: 19px; font-weight: 600; }
.task { margin-top: 12px; font-size: 26px; font-weight: 700; }
.tag { display: inline-flex; align-items: center; height: 32px; margin-top: 15px; padding: 0 14px; border-radius: 999px;
  font-size: 17px; font-weight: 650; color: var(--primary); background: var(--soft); }
.tag.warn { color: var(--warn); background: var(--warn-soft); }
.tag.ok { color: var(--ok); background: var(--ok-soft); }
.bar { display: flex; gap: 5px; height: 12px; margin: 22px 0 20px; }
.bar b { border-radius: 99px; }
.flow { height: 560px; }
.flow code { font: 700 26px/1.2 "Cascadia Code", Consolas, monospace; }
.flow p { margin-top: 10px; font-size: 20px; color: var(--muted); white-space: nowrap; }
.wire { position: absolute; width: 100px; text-align: center; font: 600 18px "Cascadia Code", Consolas, monospace; color: var(--muted); margin-top: 38px; }
.numbers { display: grid; grid-template-columns: repeat(4, 1fr); gap: 24px; padding: 40px; height: 290px; }
.number { display: flex; flex-direction: column; justify-content: center; padding: 0 38px; border-radius: 30px;
  background: var(--surface); box-shadow: var(--shadow-small); }
.number strong { font: 800 68px/1 "Noto Sans SC", "Segoe UI Variable Display", sans-serif; letter-spacing: -0.02em;
  background: var(--figure); -webkit-background-clip: text; color: transparent; }
.number em { margin-left: 10px; font-style: normal; font-size: 26px; font-weight: 700; color: var(--muted); }
.number span { margin-top: 20px; font-size: 23px; font-weight: 600; color: var(--text); white-space: nowrap; }
`;

const dot = (client: keyof typeof CLIENT_DOTS) =>
  `<i class="dot" style="background:${CLIENT_DOTS[client]}"></i>`;

function hero(text: Record<string, string>): string {
  const wordmark = `<svg width="430" viewBox="${WORDMARK_VIEW_BOX}"><defs><linearGradient id="wordmark"><stop offset="0" stop-color="var(--wordmark-a)"/><stop offset="0.6" stop-color="var(--wordmark-b)"/><stop offset="1" stop-color="var(--wordmark-c)"/></linearGradient></defs><path d="${WORDMARK_PATH}" fill="url(#wordmark)"/></svg>`;
  const chips = (Object.keys(CLIENT_DOTS) as Array<keyof typeof CLIENT_DOTS>)
    .map((client) => `<span class="chip">${dot(client)}${client}</span>`)
    .join("");
  const thread = (d: string) =>
    `<path d="${d}" stroke="url(#thread)" stroke-width="5" stroke-linecap="round" stroke-dasharray="2 14"/>`;
  return `<div class="canvas hero">
  <div style="position:absolute;left:92px;top:0;bottom:0;display:flex;flex-direction:column;justify-content:center">
    <div class="row" style="gap:20px"><img class="avatar" src="${logo}" width="80" height="80">${wordmark}</div>
    <h1 style="margin-top:44px">${text.title}</h1>
    <p style="margin-top:24px;font-size:28px;color:var(--muted)">${text.subtitle}</p>
    <div class="row" style="gap:14px;margin-top:44px">${chips}</div>
  </div>
  <svg style="position:absolute;inset:0" width="1600" height="800" fill="none"><defs><linearGradient id="thread"><stop stop-color="#f472b6"/><stop offset="1" stop-color="#a78bfa"/></linearGradient></defs>
    ${thread("M1214 180 C 1330 184 1396 236 1352 306")}${thread("M906 520 C 858 580 880 652 986 668")}</svg>
  <div class="card" style="left:800px;top:92px;width:400px"><div class="who">${dot("Codex")}Codex · ${text.before}</div><div class="task">${text.beforeTask}</div><span class="tag warn">${text.beforeEnd}</span></div>
  <div class="card" style="left:920px;top:318px;width:520px;padding:30px 34px">
    <div class="row" style="gap:14px"><img src="${logo}" width="46" height="46" style="border-radius:14px"><b style="font-size:25px">${text.memory}</b><span class="tag" style="margin:0 0 0 auto">${text.progress}</span></div>
    <div class="bar"><b style="width:60%;background:var(--fill)"></b><b style="flex:1;background:var(--soft)"></b></div>
    <div style="font-size:22px;font-weight:650">${text.next}</div><div style="margin-top:8px;font-size:20px;color:var(--muted)">${text.evidence}</div>
  </div>
  <div class="card" style="left:1000px;top:584px;width:470px"><div class="who">${dot("Claude")}Claude Code · ${text.after}</div><div class="task">${text.afterTask}</div><span class="tag ok">${text.afterEnd}</span></div>
</div>`;
}

function flow(text: Record<string, string>): string {
  const line = (d: string) =>
    `<path d="${d}" stroke="url(#thread)" stroke-width="5" stroke-linecap="round" stroke-dasharray="2 14"/>`;
  const chips = (Object.keys(CLIENT_DOTS) as Array<keyof typeof CLIENT_DOTS>)
    .map((client) => `<span class="chip">${dot(client)}${client}</span>`)
    .join("");
  const label = (x: number, value: string) =>
    `<div class="wire" style="left:${x}px;top:118px">${value}</div>`;
  return `<div class="canvas flow">
  <svg style="position:absolute;inset:0" width="1600" height="560" fill="none"><defs><linearGradient id="thread" gradientUnits="userSpaceOnUse" x1="200" x2="1400" y1="0" y2="0"><stop stop-color="#f472b6"/><stop offset="1" stop-color="#a78bfa"/></linearGradient></defs>
    ${line("M252 196 H 352")}${line("M668 196 H 768")}${line("M1108 196 H 1208")}${line("M938 302 V 396")}</svg>
  <div style="position:absolute;left:72px;top:68px;display:grid;gap:14px;justify-items:start">${chips}</div>
  ${label(256, "MCP")}${label(662, "loopback")}${label(1118, "SQL")}
  <div class="card" style="left:368px;top:122px;width:288px"><code>atm-mcp</code><p>${text.bridge}</p></div>
  <div class="card" style="left:784px;top:92px;width:308px"><div class="row" style="gap:14px"><img src="${logo}" width="52" height="52" style="border-radius:16px"><b style="font-size:30px">ATM</b></div><p>${text.app}</p><span class="tag">${text.appTag}</span></div>
  <div class="card" style="left:1224px;top:106px;width:304px"><code>atm.sqlite</code><p>${text.store}</p><span class="tag">${text.storeTag}</span></div>
  <div class="card" style="left:718px;top:408px;width:440px;padding:22px 30px"><div class="task" style="margin:0;font-size:24px">${text.other}</div><p style="margin-top:6px">${text.otherNote}</p></div>
</div>`;
}

const numbers = (items: (typeof NUMBERS)[Language]) =>
  `<div class="canvas numbers">${items
    .map(
      ([value, unit, caption]) =>
        `<div class="number"><div><strong>${value}</strong><em>${unit}</em></div><span>${caption}</span></div>`,
    )
    .join("")}</div>`;

const browser = await chromium.launch();
try {
  const page = await browser.newPage({
    viewport: { width: WIDTH, height: 800 },
    deviceScaleFactor: 2,
  });
  for (const theme of THEMES)
    for (const language of LANGUAGES)
      for (const [name, body] of [
        ["hero", hero(HERO[language])],
        ["numbers", numbers(NUMBERS[language])],
        ["flow", flow(FLOW[language])],
      ] as const) {
        await page.setContent(
          `<html class="${theme}"><style>${CSS}</style><body>${body}</body></html>`,
        );
        await page.evaluate(() => document.fonts.ready);
        const png = await page.locator(".canvas").screenshot({ omitBackground: true });
        await saveWebp(page, png, resolve(assets, `${name}-${language}-${theme}.webp`));
      }
} finally {
  await browser.close();
}

mkdirSync(assets, { recursive: true });
for (const [name, Icon] of ICONS) {
  const glyph = renderToStaticMarkup(
    createElement(Icon, { size: 52, weight: "fill", color: "#ffffff", x: 22, y: 22 }),
  );
  writeFileSync(
    resolve(assets, `icon-${name}.svg`),
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96" width="96" height="96"><defs><linearGradient id="candy" x1="0" y1="0" x2="1" y2="1"><stop stop-color="#f472b6"/><stop offset="1" stop-color="#a78bfa"/></linearGradient></defs><rect width="96" height="96" rx="28" fill="url(#candy)"/>${glyph}</svg>\n`,
    "utf8",
  );
}
process.stdout.write(`wrote hero, numbers, flow and icons to ${README_ASSETS}\n`);
