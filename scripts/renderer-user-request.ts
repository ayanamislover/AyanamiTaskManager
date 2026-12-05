import type { Page } from "@playwright/test";

/** `ms`：成功那一次请求的耗时（不含 SERVICE_BUSY 重试前的等待）。 */
export type RendererResponse<T> = { status: number; body: T; ms: number };

/**
 * 以用户身份调用已打包应用的 REST（ATM-T-0503 / 0509）。
 *
 * runtime/daemon.json 里只有 Agent 凭证，用户专属路由（`/ui/*`、备份、知识写入……）对它返回 403。
 * 界面走的是 renderer → preload 的 runtimeRequest → 主进程代为注入内存里的用户凭证；
 * 验收脚本也走这一条，用户凭证始终不离开主进程，脚本拿不到、也不需要它。
 */
export async function rendererRequest<T = any>(
  page: Page,
  method: string,
  path: string,
  body?: unknown,
): Promise<RendererResponse<T>> {
  await page.waitForFunction(
    () => typeof (window as any).ayanamiDesktop?.runtimeRequest === "function",
    undefined,
    { timeout: 30_000 },
  );
  // 宿主的界面在途名额满了就回 SERVICE_BUSY、不排队（host app.rs `take_ui_slot`）。窗口刚打开时页面自己
  // 会并发拉一批数据，脚本的请求撞上就被拒（3.1.1、3.2.0 发版的 budget 阶段各踩一次）。忙就退避重试，
  // 别的错误照常抛。`ms` 只算成功的那一次，计时类测量用它，不把排队等名额的时间算进去。
  const deadline = Date.now() + BUSY_RETRY_MS;
  for (let wait = 100; ; wait = Math.min(wait * 2, 1_000)) {
    const started = performance.now();
    const output = (await page.evaluate(
      async ({ method: verb, path: target, body: payload }) => {
        try {
          return await (window as any).ayanamiDesktop.runtimeRequest({
            method: verb,
            path: target,
            ...(payload === undefined
              ? {}
              : { headers: { "content-type": "application/json" }, body: payload }),
          });
        } catch (error) {
          if ((error as { code?: unknown })?.code === "SERVICE_BUSY") return { busy: true };
          throw error;
        }
      },
      { method, path, body: body === undefined ? undefined : JSON.stringify(body) },
    )) as { status: number; body: string; busy?: true };
    const ms = Math.round(performance.now() - started);
    if (output.busy) {
      if (Date.now() + wait > deadline)
        throw new Error(`${method} ${path}：宿主一直回 SERVICE_BUSY（${BUSY_RETRY_MS} ms）`);
      await new Promise((done) => setTimeout(done, wait));
      continue;
    }
    return {
      status: output.status,
      body: output.body ? (JSON.parse(output.body) as T) : (null as T),
      ms,
    };
  }
}

/** SERVICE_BUSY 时最多重试这么久。 */
const BUSY_RETRY_MS = 30_000;

/** 验收脚本搭数据用：非 2xx 直接抛错，带上响应片段便于定位。 */
export async function rendererPost<T = any>(page: Page, path: string, body: unknown): Promise<T> {
  const response = await rendererRequest<T>(page, "POST", path, body);
  if (response.status < 200 || response.status >= 300)
    throw new Error(
      `${path} 以用户身份写入失败：${response.status} ${JSON.stringify(response.body).slice(0, 500)}`,
    );
  return response.body;
}
