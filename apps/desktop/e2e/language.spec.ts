import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";

// ADR-018 第 2 节：语言切换与首次升级横幅（T-1233 基础设施）。界面数据照常走真实的 e2e 服务；
// 宿主桥是页内的替身，语言方法按宿主的契约实现（setLanguage 只认三个值、ackLanguageNotice 记 done），
// 调用顺序记在 window.__languageCalls 里。截图给人工验收（output/i18n-shots/）。
const apiUrl = "http://127.0.0.1:4394/api/v1";
const headers = { authorization: "Bearer e2e-user-token" };
const shots = resolve("output", "i18n-shots");

type Injected = {
  preference: "system" | "zh-CN" | "en";
  resolved: "zh-CN" | "en";
  source: "env" | "preference" | "system";
  notice?: "undecided" | "pending" | "none" | "done";
};

test.beforeAll(() => mkdirSync(shots, { recursive: true }));

async function withBridge(page: Page, language: Injected, systemLang: "zh-CN" | "en" = "en") {
  await page.addInitScript(
    ({ endpoint, token, language, systemLang }) => {
      const state = window as any;
      const stored = window.sessionStorage.getItem("__language");
      let current = stored ? JSON.parse(stored) : language;
      const listeners = new Set<(value: unknown) => void>();
      state.__languageCalls = [];
      const save = () => window.sessionStorage.setItem("__language", JSON.stringify(current));
      state.ayanamiDesktop = {
        language: Object.freeze({ ...current }),
        notifyRendererReady: () => undefined,
        runtimeRequest: async (input: {
          path: string;
          method?: string;
          headers?: Record<string, string>;
          body?: string;
        }) => {
          const response = await fetch(`${endpoint}${input.path}`, {
            method: input.method ?? "GET",
            headers: { ...input.headers, authorization: `Bearer ${token}` },
            ...(input.body === undefined ? {} : { body: input.body }),
          });
          return {
            status: response.status,
            statusText: response.statusText,
            headers: Object.fromEntries(response.headers.entries()),
            body: await response.text(),
          };
        },
        minimizeWindow: async () => undefined,
        toggleMaximizeWindow: async () => false,
        isWindowMaximized: async () => false,
        closeWindow: async () => undefined,
        onWindowMaximizedChange: () => () => undefined,
        onNavigate: () => () => undefined,
        getAutoLaunch: async () => false,
        setAutoLaunch: async (enabled: boolean) => enabled,
        getLanguage: async () => {
          state.__languageCalls.push("getLanguage");
          return current;
        },
        setLanguage: async (preference: string) => {
          state.__languageCalls.push(`setLanguage:${preference}`);
          if (!["system", "zh-CN", "en"].includes(preference)) throw new Error("bad");
          const resolved =
            current.source === "env"
              ? current.resolved
              : preference === "system"
                ? systemLang
                : preference;
          const source =
            current.source === "env" ? "env" : preference === "system" ? "system" : "preference";
          current = { ...current, preference, resolved, source };
          save();
          for (const listener of listeners) listener(current);
          return current;
        },
        ackLanguageNotice: async () => {
          state.__languageCalls.push("ackLanguageNotice");
          current = { ...current, notice: "done" };
          save();
          return current;
        },
        onLanguageChange: (listener: (value: unknown) => void) => {
          listeners.add(listener);
          return () => listeners.delete(listener);
        },
      };
    },
    {
      endpoint: apiUrl.replace(/\/api\/v1$/u, ""),
      token: headers.authorization.slice(7),
      language,
      systemLang,
    },
  );
}

/** 宿主侧的写调用（getLanguage 在开发模式的 StrictMode 下会调两次，不计）。 */
async function writes(page: Page): Promise<string[]> {
  const calls = (await page.evaluate(() => (window as any).__languageCalls)) as string[];
  return calls.filter((call) => call !== "getLanguage");
}

async function chooseLanguage(page: Page, label: string, option: string) {
  await page.getByRole("combobox", { name: label }).click();
  await page.getByRole("option", { name: option }).click();
}

test("设置页的语言选择即刻切换整棵树（含窗口按钮）与 document.lang", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await withBridge(page, { preference: "system", resolved: "zh-CN", source: "system" });
  await page.goto("/#settings");
  const setting = page.getByTestId("language-setting");
  await expect(setting).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
  await expect(page.getByTestId("window-minimize")).toHaveAttribute("aria-label", "最小化窗口");
  await expect(page.getByRole("combobox", { name: "界面语言" })).toHaveText("跟随系统");
  await setting.scrollIntoViewIfNeeded();
  await page.screenshot({ path: resolve(shots, "settings-language-zh.png") });

  await chooseLanguage(page, "界面语言", "English");
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.getByTestId("window-minimize")).toHaveAttribute(
    "aria-label",
    "Minimize window",
  );
  await expect(page.getByRole("combobox", { name: "Interface language" })).toHaveText("English");
  // 页面没有重载：替身的调用记录还在。
  expect(await page.evaluate(() => (window as any).__languageCalls)).toContain("setLanguage:en");
  await page.getByRole("combobox", { name: "Interface language" }).click();
  await expect(page.getByRole("option", { name: "简体中文" })).toBeVisible();
  // 等进场动效结束再截图（读到的是插值中间态时弹层是半透明的）。
  const popover = page.locator(".atm-select-popover");
  await expect.poll(() => popover.evaluate((e) => getComputedStyle(e).opacity)).toBe("1");
  await page.screenshot({ path: resolve(shots, "settings-language-en.png") });
  await page.getByRole("option", { name: "System" }).click();
  // 跟随系统：替身的系统语言是英文。
  await expect(page.getByRole("combobox", { name: "Interface language" })).toHaveText("System");
  await chooseLanguage(page, "Interface language", "简体中文");
  await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
  await expect(page.getByRole("combobox", { name: "界面语言" })).toHaveText("简体中文");
});

test("ATM_LANG 钉住时选择照样保存，生效语言不变，info 图标说明原因", async ({ page }) => {
  await withBridge(page, { preference: "system", resolved: "en", source: "env" });
  await page.goto("/#settings");
  const tip = page.getByTestId("language-setting").getByRole("img");
  await expect(tip).toHaveAttribute("title", /ATM_LANG/u);
  await chooseLanguage(page, "Interface language", "简体中文");
  expect(await page.evaluate(() => (window as any).__languageCalls)).toContain("setLanguage:zh-CN");
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.getByRole("combobox", { name: "Interface language" })).toHaveText("简体中文");
});

test("首次升级横幅：挂载不记录，关窗再开仍在，关闭只记 done", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await withBridge(page, {
    preference: "system",
    resolved: "en",
    source: "system",
    notice: "pending",
  });
  await page.goto("/#overview");
  const banner = page.getByTestId("language-banner");
  await expect(banner).toBeVisible();
  await expect(banner).toContainText("The interface now follows your Windows display language.");
  await expect(banner).toContainText("界面语言现在跟随 Windows 显示语言。");
  await page.screenshot({ path: resolve(shots, "upgrade-banner-en.png") });
  expect(await writes(page)).toEqual([]);
  // 关窗会销毁整个 WebView：重新加载等价于再开窗，记录没变，横幅照样出现。
  await page.reload();
  await expect(banner).toBeVisible();
  await banner.getByRole("button", { name: "Dismiss" }).click();
  await expect(banner).toBeHidden();
  expect(await writes(page)).toEqual(["ackLanguageNotice"]);
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await page.reload();
  await expect(page.locator(".atm-shell")).toBeVisible();
  await expect(banner).toHaveCount(0);
});

test("首次升级横幅：切换为简体中文先保存语言再记 done", async ({ page }) => {
  await withBridge(page, {
    preference: "system",
    resolved: "en",
    source: "system",
    notice: "pending",
  });
  await page.goto("/#overview");
  const banner = page.getByTestId("language-banner");
  await banner.getByRole("button", { name: "切换为简体中文" }).click();
  await expect(banner).toBeHidden();
  await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
  expect(await writes(page)).toEqual(["setLanguage:zh-CN", "ackLanguageNotice"]);
  await page.screenshot({ path: resolve(shots, "upgrade-banner-after-switch-zh.png") });
});

for (const notice of ["undecided", "none", "done"] as const) {
  test(`记录为 ${notice} 时不显示横幅`, async ({ page }) => {
    await withBridge(page, { preference: "system", resolved: "en", source: "system", notice });
    await page.goto("/#overview");
    await expect(page.locator(".atm-shell")).toBeVisible();
    await expect(page.getByTestId("language-banner")).toHaveCount(0);
  });
}
