import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { LegacyDataPage } from "../src/features/legacy-data.js";

describe("LegacyDataPage（ATM-D-806）", () => {
  const source = {
    state: "LEGACY_DATA" as const,
    reason: "the 2.x data was never converted",
    version: "9.9.9",
    dataDir: "C:/Users/u/AppData/Local/AyanamiTaskManager",
  };
  const markup = renderToStaticMarkup(
    createElement(LegacyDataPage, { source, copy: async () => undefined }),
  );

  it("说清先装哪个版本、旧数据没动，给下载地址与旧数据目录", () => {
    expect(markup).toContain("需要先转换 2.x 的数据");
    expect(markup).toContain("旧数据没有改动");
    expect(markup).toContain("用 ATM 9.9.9 转换");
    expect(markup).toContain("/releases/tag/v9.9.9");
    expect(markup).toContain(source.reason);
    expect(markup).toContain(source.dataDir);
    // 这一页没有任何会改数据的操作，只有复制。
    expect(markup.match(/<button/g)?.length).toBe(1);
  });

  it("App 在这个状态下换成这一页", () => {
    const app = readFileSync(join(process.cwd(), "packages", "ui", "src", "app.tsx"), "utf8");
    expect(app).toContain('source?.state === "LEGACY_DATA"');
    expect(app).toContain("<LegacyDataPage");
  });
});
