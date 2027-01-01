/**
 * README 各张图共用的外观：颜色取自 `packages/ui/src/tokens.css`，图和产品本体是同一套设计。
 *
 * 图一律出成文件（GitHub 不渲染内联 SVG 与样式），明暗各一份，用 `<picture>` 切换。位图存成两倍分辨率的 WebP。
 * 放在 `.github/readme`，不放 `docs/`：那里的东西会随安装包发出去。
 */
import type { Page } from "@playwright/test";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";

export const THEMES = ["light", "dark"] as const;
export const LANGUAGES = ["zh", "en"] as const;
export type Theme = (typeof THEMES)[number];
export type Language = (typeof LANGUAGES)[number];

export const README_ASSETS = ".github/readme";

/** 各客户端在图里的圆点颜色。 */
export const CLIENT_DOTS = {
  Codex: "#8cc9a4",
  Claude: "#f2a27c",
  Kimi: "#7fb2f5",
  Grok: "#bf93f5",
} as const;

export const THEME_CSS = `
* { box-sizing: border-box; margin: 0; }
:root {
  --bg: #fbf7ff; --surface: #ffffff; --text: #3b2f55; --muted: #6a5d84;
  --primary: #9333ea; --soft: #f3e8ff; --fill: linear-gradient(135deg, #f472b6, #a78bfa); --figure: var(--fill);
  --aurora-a: rgb(251 207 232 / 0.85); --aurora-b: rgb(221 214 254 / 0.95); --aurora-c: rgb(191 219 254 / 0.75);
  --shadow: 0 24px 60px rgb(190 90 220 / 0.2); --shadow-small: 0 10px 30px rgb(190 90 220 / 0.14);
  --wordmark-a: #9b5cf0; --wordmark-b: #c26ae0; --wordmark-c: #ec5f9f;
  --ok: #2d7a52; --ok-soft: #dff5e8; --warn: #9a5d05; --warn-soft: #fdeed3;
}
.dark {
  --bg: #241e30; --surface: #322a46; --text: #f6f0ff; --muted: #c7b8dd;
  --primary: #dcb8ff; --soft: #463a61; --fill: linear-gradient(135deg, #d9669f, #8f73e6); --figure: linear-gradient(135deg, #ff9ccb, #bda6ff);
  --aurora-a: rgb(190 90 180 / 0.3); --aurora-b: rgb(130 100 220 / 0.38); --aurora-c: rgb(80 110 200 / 0.28);
  --shadow: 0 24px 60px rgb(0 0 0 / 0.38); --shadow-small: 0 10px 30px rgb(0 0 0 / 0.28);
  --wordmark-a: #e2cdff; --wordmark-b: #f0cdf0; --wordmark-c: #ffc6de;
  --ok: #a5e3bd; --ok-soft: #2c4a40; --warn: #f8cf94; --warn-soft: #54422f;
}
body {
  background: transparent; color: var(--text); -webkit-font-smoothing: antialiased;
  font-family: "Segoe UI Variable Text", "Segoe UI", "Noto Sans SC", "Microsoft YaHei UI", sans-serif;
}
.canvas {
  position: relative; overflow: hidden; border-radius: 44px;
  background:
    radial-gradient(900px 620px at 16% 0%, var(--aurora-a), transparent 70%),
    radial-gradient(900px 700px at 100% 12%, var(--aurora-b), transparent 72%),
    radial-gradient(1000px 560px at 62% 112%, var(--aurora-c), transparent 72%), var(--bg);
}
`;

/** 并排几张图之间的空隙（图上的像素）。 */
const GAP = 48;

/**
 * 把 PNG 转成 WebP 存盘（浏览器自己会编码，不为这个多装一个图像库）。给了 `radius` 就裁成圆角。
 * 给几张就并排拼成一张，总宽不变：README 里并排放两个 `<img>` 没法和上面的大图对齐边缘。
 */
export async function saveWebp(
  page: Page,
  pngs: Buffer | Buffer[],
  path: string,
  radius = 0,
): Promise<void> {
  const sources = [pngs].flat().map((png) => `data:image/png;base64,${png.toString("base64")}`);
  const url = await page.evaluate(
    async ({ sources, corner, gap }) => {
      const images = await Promise.all(
        sources.map(async (source) => {
          const image = new Image();
          image.src = source;
          await image.decode();
          return image;
        }),
      );
      const { naturalWidth, naturalHeight } = images[0]!;
      const width = (naturalWidth - gap * (images.length - 1)) / images.length;
      const height = Math.round((naturalHeight * width) / naturalWidth);
      const canvas = document.createElement("canvas");
      canvas.width = naturalWidth;
      canvas.height = height;
      const context = canvas.getContext("2d")!;
      context.imageSmoothingQuality = "high";
      if (corner > 0) {
        context.beginPath();
        for (const index of images.keys())
          context.roundRect(index * (width + gap), 0, width, height, corner);
        context.clip();
      }
      for (const [index, image] of images.entries())
        context.drawImage(image, index * (width + gap), 0, width, height);
      return canvas.toDataURL("image/webp", 0.9);
    },
    { sources, corner: radius, gap: GAP },
  );
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, Buffer.from(url.slice(url.indexOf(",") + 1), "base64"));
}
