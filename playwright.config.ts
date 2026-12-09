import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "apps/desktop/e2e",
  timeout: 60_000,
  fullyParallel: false,
  retries: 0,
  workers: 1,
  reporter: [
    ["line"],
    ["html", { outputFolder: "playwright-report", open: "never" }],
    ["json", { outputFile: "output/e2e/results.json" }],
  ],
  webServer: {
    command: "pnpm exec tsx scripts/start-e2e.ts",
    url: "http://127.0.0.1:9999",
    timeout: 120_000,
    reuseExistingServer: false,
  },
  use: {
    baseURL: "http://127.0.0.1:9999",
    // ADR-018 第 6 节：既有用例按中文文字定位。浏览器模式没有宿主桥，语言取 navigator.language，这里钉成中文；
    // 英文用例（english.spec.ts，T-1237）在自己的文件里覆盖。
    locale: "zh-CN",
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
    video: "retain-on-failure",
  },
});
