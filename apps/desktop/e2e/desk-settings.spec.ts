import { mkdirSync, readdirSync, rmSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import Database from "better-sqlite3";
import { expect, request as createRequest, test, type Locator, type Page } from "@playwright/test";
import { startRelay, type RunningRelay } from "../../relay/src/server.js";
import {
  DEFAULT_APP_ID,
  DEFAULT_APP_NAME,
  createApp,
  createToken,
} from "../../relay/src/tokens.js";

// 设置页「多台电脑」（ADR-019 WI-11 最小）：界面经 ui-bridge 走真实的管理入口与连接器，没有任何替身。
// 中继是仓库里的 atm-relay，起在 127.0.0.1 上；中继地址与 token 经「手机同步」的配置接口保存（开启同步复用它）。
// 全部交互都是真实点击。配对码含 token 与同步密钥：断言只比较出布尔值（失败信息里不会出现码本身），截图时遮住，
// 不打日志；这个文件关掉失败时自动留的 trace、截图与录像，失败时先把屏幕上的码清掉再留页面快照（评审 R1-7）。
// 用例最后退出同步：之后的用例不再捕获（退出后暂时不能重新加入，所以整个 e2e 里只开这一次）。
const apiUrl = "http://127.0.0.1:4394/api/v1";
const baseURL = "http://127.0.0.1:9999";
const headers = { authorization: "Bearer e2e-user-token" };
const project = "DESKE2E";
const shots = resolve("output", "playwright");

test.use({ trace: "off", screenshot: "off", video: "off" });

test.afterEach(async ({ page }, info) => {
  if (info.status === info.expectedStatus) return;
  await page
    .evaluate(() => {
      for (const code of document.querySelectorAll(".atm-pairing-code code")) code.textContent = "";
      for (const input of document.querySelectorAll<HTMLInputElement>("#desk-pairing-code")) {
        input.value = "";
      }
    })
    .catch(() => undefined);
});

let relay: RunningRelay | null = null;
let relayToken = "";

test.beforeAll(async () => {
  mkdirSync(shots, { recursive: true });
  const dataDir = resolve("output", "e2e", "desk-relay");
  rmSync(dataDir, { recursive: true, force: true });
  mkdirSync(dataDir, { recursive: true });
  relay = await startRelay({
    dataDir,
    host: "127.0.0.1",
    port: 0,
    bootstrap: false,
    accessLog: false,
  });
  createApp(relay.db, DEFAULT_APP_ID, DEFAULT_APP_NAME);
  relayToken = createToken(relay.db, DEFAULT_APP_ID, "e2e-desk").plaintext;

  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  await expect
    .poll(
      async () => {
        try {
          return (await api.get(`${apiUrl}/system/status`)).status();
        } catch {
          return 0;
        }
      },
      { timeout: 30_000 },
    )
    .toBe(200);
  const projects = (await (await api.get(`${apiUrl}/projects`)).json()) as Array<{ code: string }>;
  if (!projects.some((p) => p.code === project)) {
    const created = await api.post(`${apiUrl}/projects`, {
      data: { name: "Desk E2E", sourcePath: null, code: project, description: "desk e2e" },
    });
    expect(created.ok()).toBeTruthy();
  }
  await api.dispose();
});

test.afterAll(async () => {
  await relay?.close();
  relay = null;
});

async function openSettings(page: Page): Promise<Locator> {
  await page.goto("/#settings");
  await page.evaluate(() => {
    window.localStorage.setItem("atm.theme", "light");
    window.localStorage.setItem("atm.workspace.expanded", "false");
  });
  await page.reload();
  const desk = page.locator("section.atm-settings-desk");
  await expect(desk.locator("h2")).toBeVisible();
  return desk;
}

async function shoot(section: Locator, name: string, mask: Locator[] = []): Promise<void> {
  await section.scrollIntoViewIfNeeded();
  // 等入场与状态切换的过渡结束再拍。
  await section.page().waitForTimeout(400);
  await section.screenshot({ path: resolve(shots, name), animations: "disabled", mask });
}

/** e2e 宿主的库（`output/e2e/data` 下唯一的 atm.sqlite）。 */
function e2eDatabase(): string {
  const found: string[] = [];
  const walk = (dir: string) => {
    for (const name of readdirSync(dir)) {
      const path = join(dir, name);
      if (statSync(path).isDirectory()) walk(path);
      else if (name === "atm.sqlite") found.push(path);
    }
  };
  walk(resolve("output", "e2e", "data"));
  expect(found, found.join("\n")).toHaveLength(1);
  return found[0]!;
}

test("设置页的多台电脑：加入出错、开启后显示配对码、立即同步、继续同步与二次确认的退出", async ({
  page,
  browser,
  context,
}) => {
  test.setTimeout(150_000);
  await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: baseURL });
  const desk = await openSettings(page);
  await expect(desk.getByRole("heading", { name: "多台电脑" })).toBeVisible();
  await expect(desk.locator(".atm-sync-lamp")).toHaveText("未开启");
  await expect(desk.getByRole("button", { name: "开启同步" })).toBeDisabled();
  await expect(desk.getByText("先在「手机同步」里保存中继地址和 token")).toBeVisible();

  // 加入：没填就点、填了认不出的码。
  await desk.getByRole("button", { name: "加入", exact: true }).click();
  await expect(desk.getByRole("alert")).toHaveText("先粘贴配对码");
  await desk.getByRole("textbox", { name: "配对码" }).fill("atmd1:not-a-pairing-code");
  await desk.getByRole("button", { name: "加入", exact: true }).click();
  await expect(desk.getByRole("alert")).toHaveText(
    "配对码无法识别，请完整粘贴另一台电脑上的配对码",
  );
  await desk.getByRole("textbox", { name: "配对码" }).fill("");
  await shoot(desk, "wi11-desk-setup-zh.png");

  const english = await browser.newContext({ locale: "en-US", baseURL });
  const enPage = await english.newPage();
  const enDesk = await openSettings(enPage);
  await expect(enDesk.getByRole("heading", { name: "Multiple computers" })).toBeVisible();
  await shoot(enDesk, "wi11-desk-setup-en.png");

  // 中继按「手机同步」的配置接口保存（不启用手机同步）：开启同步复用它。
  const api = await createRequest.newContext({ extraHTTPHeaders: headers });
  const saved = await api.put(`${apiUrl}/sync/config`, {
    data: { relayUrl: relay!.url, appId: "atm", token: relayToken, deviceName: "E2E 电脑" },
  });
  expect(saved.ok(), await saved.text()).toBeTruthy();
  await expect(desk.getByRole("button", { name: "开启同步" })).toBeEnabled({ timeout: 15_000 });

  // 开启：配对码只在点了之后出现，可以复制、重新获取。
  await desk.getByRole("button", { name: "开启同步" }).click();
  await expect(page.getByText("已开启多台电脑同步").first()).toBeVisible({ timeout: 30_000 });
  const codeBox = desk.locator(".atm-desk-pairing");
  await expect(codeBox).toBeVisible();
  const first = (await codeBox.locator("code").textContent())!.trim();
  expect(first.startsWith("atmd1:")).toBe(true);
  await codeBox.getByRole("button", { name: "复制" }).click();
  await expect(page.getByText("配对码已复制").first()).toBeVisible();
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  expect(copied === first, "the clipboard holds the code on screen").toBe(true);
  await page.evaluate(() => navigator.clipboard.writeText(""));
  await codeBox.getByRole("button", { name: "重新获取" }).click();
  await expect
    .poll(async () => (await codeBox.locator("code").textContent())?.trim() !== first, {
      message: "a new code replaces the old one",
    })
    .toBe(true);
  await expect(desk.locator(".atm-sync-lamp")).toHaveText("正常", { timeout: 30_000 });
  await expect(desk.locator(".atm-sync-devices")).toContainText(project);

  await desk.getByRole("button", { name: "立即同步" }).click();
  await expect(page.getByText("同步完成").first()).toBeVisible({ timeout: 30_000 });
  await expect(desk.locator(".atm-sync-facts")).toContainText("成功");
  await shoot(desk, "wi11-desk-enabled-zh.png", [codeBox.locator(".atm-pairing-code")]);

  await enPage.reload();
  await expect(enDesk.locator(".atm-sync-lamp")).toHaveText("Connected", { timeout: 30_000 });
  await shoot(enDesk, "wi11-desk-enabled-en.png");

  // 库外改了一个同步中的项目：出站整体暂停，点「继续同步」恢复。
  const db = new Database(e2eDatabase());
  db.pragma("busy_timeout = 5000");
  db.prepare("UPDATE projects SET description = 'changed outside ATM' WHERE code = ?").run(project);
  db.close();
  await expect(desk.locator(".atm-sync-lamp")).toHaveText("已暂停", { timeout: 15_000 });
  await expect(desk.getByText("检测到库被外部修改，已暂停上传")).toBeVisible();
  await shoot(desk, "wi11-desk-paused-zh.png", [codeBox.locator(".atm-pairing-code")]);
  await desk.getByRole("button", { name: "继续同步" }).click();
  // 外部内容不同步：按同步版本恢复，原内容进本机冲突记录（评审 min-WI11-r2 重新评估）。
  await expect(page.getByText("已继续同步").first()).toBeVisible({ timeout: 30_000 });
  await expect(desk.getByText("检测到库被外部修改，已暂停上传")).toHaveCount(0);
  await expect(desk.locator(".atm-sync-lamp")).toHaveText("正常", { timeout: 30_000 });
  const check = new Database(e2eDatabase(), { readonly: true });
  const after = check.prepare("SELECT description FROM projects WHERE code = ?").get(project) as {
    description: string;
  };
  const kept = check
    .prepare(
      "SELECT count(*) AS n FROM sync_conflicts WHERE source = 'QUARANTINE' AND instr(lost_json, 'changed outside ATM') > 0",
    )
    .get() as { n: number };
  const sent = check
    .prepare(
      "SELECT count(*) AS n FROM sync_outbox WHERE instr(tx_json, 'changed outside ATM') > 0",
    )
    .get() as { n: number };
  check.close();
  expect(after.description).toBe("desk e2e");
  expect(kept.n).toBe(1);
  expect(sent.n).toBe(0);

  // 退出要二次确认，并说明退出后暂时不能重新加入。先取消，再确认。
  await desk.getByRole("button", { name: "退出同步" }).click();
  const confirm = page.getByRole("alertdialog", { name: "退出同步" });
  await expect(confirm).toContainText("暂时不能重新加入");
  await confirm.getByRole("button", { name: "取消" }).click();
  await expect(confirm).toHaveCount(0);
  await expect(desk.locator(".atm-sync-lamp")).toHaveText("正常");
  await desk.getByRole("button", { name: "退出同步" }).click();
  await page
    .getByRole("alertdialog", { name: "退出同步" })
    .getByRole("button", { name: "退出同步" })
    .click();
  await expect(page.getByText("已退出同步").first()).toBeVisible({ timeout: 30_000 });
  await expect(desk.locator(".atm-sync-lamp")).toHaveText("未开启");
  await expect(desk.getByText("这台电脑退出过同步，暂时不能重新加入")).toBeVisible();
  await expect(desk.getByRole("button", { name: "开启同步" })).toBeDisabled();
  await expect(desk.locator(".atm-desk-pairing")).toHaveCount(0);

  // 收尾：手机同步的中继配置清掉，后面的用例从未配置开始。
  const cleared = await api.put(`${apiUrl}/sync/config`, { data: { token: "" } });
  expect(cleared.ok(), await cleared.text()).toBeTruthy();
  await api.dispose();
  await english.close();
});
