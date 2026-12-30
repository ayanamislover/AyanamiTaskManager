import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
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
// 用例最后退出同步：之后的用例不再捕获。自建中继收在「改用自建中继」里；局域网直连在 two-computers.spec.ts。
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
    // 中继就在本机、没有网络延迟：前面的用例攒下二十来个项目时，第一次同步一秒内会超过默认的 50 个请求。
    limits: { requestsPerSecond: 2_000 },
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
  // 不依赖前面的用例：手机同步的用例会留下已保存的 token，这里先清掉，从「中继没保存」开始。
  const cleared = await api.put(`${apiUrl}/sync/config`, { data: { token: "" } });
  expect(cleared.ok(), await cleared.text()).toBeTruthy();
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

/** 没开启时，自建中继的两栏收着：先展开。 */
async function openRelay(desk: Locator, summary = "改用自建中继"): Promise<void> {
  await desk.getByText(summary).click();
  await expect(desk.locator("#desk-pairing-code")).toBeVisible();
}

async function shoot(section: Locator, name: string, mask: Locator[] = []): Promise<void> {
  await section.scrollIntoViewIfNeeded();
  // 等入场与状态切换的过渡结束再拍。
  await section.page().waitForTimeout(400);
  await section.screenshot({ path: resolve(shots, name), animations: "disabled", mask });
}

/** 一个测试串在文件里可能的样子：原文、base64、base64url、hex。 */
function plainForms(text: string): string[] {
  const bytes = Buffer.from(text, "utf8");
  return [text, bytes.toString("base64"), bytes.toString("base64url"), bytes.toString("hex")];
}

/**
 * 目录下（递归）含有这个测试串任何一种样子的文件。宿主独占打开的文件（单实例锁之类，Windows 上读会 EBUSY）
 * 读不了：记在 `locked` 里，调用方断言库文件不在其中。
 */
function scanFor(dir: string, text: string, locked: string[] = []): string[] {
  const forms = plainForms(text).map((f) => Buffer.from(f, "utf8"));
  const hits: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true, recursive: true })) {
    if (!entry.isFile()) continue;
    const path = join(entry.parentPath, entry.name);
    let bytes: Buffer;
    try {
      bytes = readFileSync(path);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EBUSY") throw error;
      locked.push(path);
      continue;
    }
    if (forms.some((f) => bytes.includes(f))) hits.push(path);
  }
  return hits;
}

/** e2e 宿主的库：数据根是 `output/e2e/data/v3`（scripts/start-e2e.ts 的 `--n`），库在它的 `data` 下（旁边的备份不算）。 */
function e2eDatabase(): string {
  const path = resolve("output", "e2e", "data", "v3", "data", "atm.sqlite");
  expect(existsSync(path), path).toBe(true);
  return path;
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
  await openRelay(desk);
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
  await openRelay(enDesk, "Use your own relay instead");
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
  await expect(desk.locator(".atm-sync-facts")).toContainText("自建中继");
  await expect(desk.getByText("全部修改已上传，可以关掉这台电脑")).toBeVisible({ timeout: 15_000 });
  await shoot(desk, "wi11-desk-enabled-zh.png", [codeBox.locator(".atm-pairing-code")]);

  await enPage.reload();
  await expect(enDesk.locator(".atm-sync-lamp")).toHaveText("Connected", { timeout: 30_000 });
  await shoot(enDesk, "wi11-desk-enabled-en.png");

  // 库外改了一个同步中的项目：出站整体暂停，点「继续同步」恢复。
  const db = new DatabaseSync(e2eDatabase());
  db.exec("PRAGMA busy_timeout = 5000");
  db.prepare("UPDATE projects SET description = 'changed outside ATM' WHERE code = ?").run(project);
  db.close();
  await expect(desk.locator(".atm-sync-lamp")).toHaveText("已暂停", { timeout: 15_000 });
  await expect(desk.getByText("检测到库被外部修改，已暂停上传")).toBeVisible();
  await shoot(desk, "wi11-desk-paused-zh.png", [codeBox.locator(".atm-pairing-code")]);
  await desk.getByRole("button", { name: "继续同步" }).click();
  // 继续同步：按本机当前内容作为新修改发出（ATM-D-796，第 3 轮评审后重新评估）。
  await expect(page.getByText("已继续同步").first()).toBeVisible({ timeout: 30_000 });
  await expect(desk.getByText("检测到库被外部修改，已暂停上传")).toHaveCount(0);
  await expect(desk.locator(".atm-sync-lamp")).toHaveText("正常", { timeout: 30_000 });
  const check = new DatabaseSync(e2eDatabase(), { readOnly: true });
  const after = check.prepare("SELECT description FROM projects WHERE code = ?").get(project) as {
    description: string;
  };
  const sent = check
    .prepare(
      "SELECT count(*) AS n FROM sync_outbox WHERE instr(tx_json, 'changed outside ATM') > 0",
    )
    .get() as { n: number };
  check.close();
  expect(after.description).toBe("changed outside ATM");
  expect(sent.n).toBeGreaterThan(0);

  // 密钥库随同步一起走（ATM-D-797）：在「密钥库」页里真点新建，传上去之后密钥标「已同步」，「多台电脑」里多一行密钥库；
  // 立即同步之后云端有它的对象，中继的数据目录里扫不到值。值是用例自己造的测试串。
  const vault = await page.context().newPage();
  await vault.goto("/#vault");
  await expect(vault.locator(".atm-page-head .atm-sync-lamp")).toHaveText("同步中", {
    timeout: 15_000,
  });
  const marker = `e2e-vault-plain-${Date.now()}`;
  await vault.getByRole("button", { name: "新建密钥" }).first().click();
  await vault.getByRole("textbox", { name: "名称" }).fill("E2E_DESK_SECRET");
  await vault.getByLabel("值", { exact: true }).fill(marker);
  await vault.getByRole("button", { name: "保存" }).click();
  await expect(vault.getByText("已保存").first()).toBeVisible({ timeout: 15_000 });
  const row = vault.locator('[data-vault-item="E2E_DESK_SECRET"]');
  // 传上去之前不标「已同步」（评审 R1-5）：先是「待上传」或已经传完，绝不会是「仅本机」。
  await expect(row.locator(".atm-badge")).toHaveAttribute(
    "data-vault-state",
    /^(pending|synced)$/u,
    {
      timeout: 15_000,
    },
  );
  // 等后台轮询把它传上去（不再点「立即同步」：与轮询挤在同一秒里，18 个项目的请求会撞上中继的限流）。
  await expect
    .poll(
      async () => {
        const desk = (await (await api.get(`${apiUrl}/desk/status`)).json()) as {
          vault: { items: number; pending: number } | null;
        };
        return desk.vault?.pending;
      },
      { timeout: 30_000 },
    )
    .toBe(0);
  // pending 归零之后才是「已同步」。
  await expect(row.locator(".atm-badge")).toHaveText("已同步", { timeout: 15_000 });
  await expect(desk.locator("[data-desk-vault]")).toContainText("同步中 · 1", {
    timeout: 15_000,
  });
  const vaultDocs = relay!.db
    .prepare("SELECT data FROM documents WHERE key LIKE 'atm2/%/v/%'")
    .all() as Array<{ data: string }>;
  expect(vaultDocs.length).toBeGreaterThan(0);
  expect(vaultDocs.filter((doc) => plainForms(marker).some((f) => doc.data.includes(f)))).toEqual(
    [],
  );
  expect(scanFor(resolve("output", "e2e", "desk-relay"), marker), "relay data").toEqual([]);
  // 本机的数据根（库、日志、同步记账）同样扫不到；库文件本身必须读得到。
  const locked: string[] = [];
  expect(scanFor(resolve("output", "e2e", "data"), marker, locked), "host data").toEqual([]);
  expect(locked.filter((path) => /\.sqlite(-wal)?$/u.test(path))).toEqual([]);
  await shoot(vault.locator(".atm-vault-layout"), "vault-sync-panel-zh.png");
  await shoot(desk, "vault-sync-desk-zh.png", [codeBox.locator(".atm-pairing-code")]);
  const enVault = await english.newPage();
  await enVault.goto("/#vault");
  await expect(enVault.locator('[data-vault-item="E2E_DESK_SECRET"] .atm-badge')).toHaveText(
    "Synced",
    { timeout: 15_000 },
  );
  await shoot(enVault.locator(".atm-vault-layout"), "vault-sync-panel-en.png");
  // 显示：点了才出现，再点收起；页面重新加载后也不留着。复制：提示多久后清除（适配器不碰本机剪贴板）。
  await expect(vault.getByText(marker)).toHaveCount(0);
  await row.getByRole("button", { name: "显示 E2E_DESK_SECRET" }).click();
  await expect(row.locator(".atm-vault-value")).toHaveText(marker);
  await shoot(vault.locator(".atm-vault-layout"), "vault-reveal-zh.png");
  // 选不中：全选之后的选区里也没有它，Ctrl+C 带不走。
  await vault.keyboard.press("Control+A");
  const selected = await vault.evaluate(() => {
    const box = document.querySelector(".atm-vault-value")!;
    getSelection()!.selectAllChildren(box.closest("article")!);
    return getSelection()!.toString();
  });
  expect(selected).toContain("E2E_DESK_SECRET");
  expect(selected).not.toContain(marker);
  await vault.evaluate(() => getSelection()!.removeAllRanges());
  await row.getByRole("button", { name: "隐藏 E2E_DESK_SECRET" }).click();
  await expect(vault.getByText(marker)).toHaveCount(0);
  await row.getByRole("button", { name: "复制 E2E_DESK_SECRET" }).click();
  await expect(vault.getByText("已复制，30 秒后从剪贴板清除").first()).toBeVisible();
  // 显示、复制之后本机的数据根里照样没有值。
  const lockedAfter: string[] = [];
  expect(
    scanFor(resolve("output", "e2e", "data"), marker, lockedAfter),
    "host data after reveal",
  ).toEqual([]);
  expect(lockedAfter.filter((path) => /\.sqlite(-wal)?$/u.test(path))).toEqual([]);
  // 到时间自动遮回：把页面的时钟拨过去，不真等 30 秒。
  await vault.clock.install();
  await row.getByRole("button", { name: "显示 E2E_DESK_SECRET" }).click();
  await expect(row.locator(".atm-vault-value")).toHaveText(marker);
  await vault.clock.runFor(31_000);
  await expect(vault.getByText(marker)).toHaveCount(0);
  await vault.clock.resume();
  // 删除要二次确认。
  await row.getByRole("button", { name: "删除 E2E_DESK_SECRET" }).click();
  await vault
    .getByRole("alertdialog", { name: "删除密钥" })
    .getByRole("button", { name: "删除" })
    .click();
  await expect(vault.getByText("已删除").first()).toBeVisible({ timeout: 15_000 });
  await expect(row).toHaveCount(0);
  await vault.close();

  // 退出要二次确认。先取消，再确认；之后马上能重新开始。
  await desk.getByRole("button", { name: "退出同步" }).click();
  const confirm = page.getByRole("alertdialog", { name: "退出同步" });
  await expect(confirm).toContainText("以后可以重新连接");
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
  await openRelay(desk);
  await expect(desk.getByRole("button", { name: "开启同步" })).toBeEnabled();
  await expect(desk.locator(".atm-desk-pairing")).toHaveCount(0);

  // 收尾：手机同步的中继配置清掉，后面的用例从未配置开始。
  const cleared = await api.put(`${apiUrl}/sync/config`, { data: { token: "" } });
  expect(cleared.ok(), await cleared.text()).toBeTruthy();
  await api.dispose();
  await english.close();
});
