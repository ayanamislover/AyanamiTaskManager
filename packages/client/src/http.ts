import {
  AtmError,
  isAtmErrorCode,
  type AtmBaseErrorDetails,
  type AtmErrorCode,
} from "@ayanami-task/errors";

export type ClientRequest = <T>(method: string, path: string, body?: unknown) => Promise<T>;

export class AyanamiClientError extends AtmError<AtmErrorCode> {
  readonly status: number;
  readonly requestId: string | null;
  /**
   * 服务端信封里原样的码（ADR-018 第 3 节）：认不认识都保留。`code` 仍只取 `AtmErrorCode`（2.x 的策略表），
   * 不认识的落成 `INVALID_RESPONSE`；界面按 `rawCode` 取文字。
   */
  readonly rawCode: string;
  /** 通用码的子码，只在界面信封里有（`error.reason`）。 */
  readonly reason: string | null;

  constructor(input: {
    code: AtmErrorCode;
    message: string;
    status: number;
    requestId?: string | null;
    details?: AtmBaseErrorDetails | null;
    retryable?: boolean;
    rawCode?: string;
    reason?: string | null;
  }) {
    super(input.code, {
      message: input.message,
      httpStatus: input.status,
      ...(input.details === undefined ? {} : { details: input.details }),
      ...(input.retryable === undefined ? {} : { retryable: input.retryable }),
    });
    this.name = "AyanamiClientError";
    this.status = input.status;
    this.requestId = input.requestId ?? null;
    this.rawCode = input.rawCode ?? input.code;
    this.reason = input.reason ?? null;
  }
}

export function queryString(values: Record<string, unknown>): string {
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(values)) {
    if (value === undefined || value === null || value === "") continue;
    query.set(key, String(value));
  }
  const encoded = query.toString();
  return encoded ? `?${encoded}` : "";
}

export async function requestJson<T>(input: {
  endpoint: string;
  token: string;
  fetchImpl: typeof fetch;
  method: string;
  path: string;
  body?: unknown;
}): Promise<T> {
  let response: Response;
  try {
    response = await input.fetchImpl(`${input.endpoint}${input.path}`, {
      method: input.method,
      headers: {
        authorization: `Bearer ${input.token}`,
        accept: "application/json",
        ...(input.body === undefined ? {} : { "content-type": "application/json" }),
      },
      ...(input.body === undefined ? {} : { body: JSON.stringify(input.body) }),
    });
  } catch (error) {
    // 宿主桥拒绝的调用自带码（SERVICE_BUSY、ATM_BRIDGE_FAILED……），原样交给界面按码渲染。
    if (typeof (error as { code?: unknown } | null)?.code === "string") throw error;
    // 连不上（fetch 本身失败、没有应答）：给一个界面专有码（ADR-018 第 3 节），不再是没有码的 TypeError。
    throw new AyanamiClientError({
      code: "INVALID_RESPONSE",
      rawCode: "NETWORK_ERROR",
      message: "无法连接 ATM 服务，请确认 ATM 正在运行后再试",
      status: 0,
      retryable: true,
    });
  }
  const text = await response.text();
  let payload: any = null;
  if (text) {
    try {
      payload = JSON.parse(text);
    } catch {
      throw new AyanamiClientError({
        code: "INVALID_RESPONSE",
        message: `服务返回了非 JSON 响应（HTTP ${response.status}）`,
        status: response.status,
        reason: "NON_JSON_RESPONSE",
      });
    }
  }
  if (!response.ok) {
    const rawCode = payload?.error?.code;
    throw new AyanamiClientError({
      code: isAtmErrorCode(rawCode) ? rawCode : "INVALID_RESPONSE",
      ...(typeof rawCode === "string" && rawCode ? { rawCode } : {}),
      ...(typeof payload?.error?.reason === "string" ? { reason: payload.error.reason } : {}),
      message: payload?.error?.message ?? `请求失败（HTTP ${response.status}）`,
      status: response.status,
      requestId: payload?.request_id ?? response.headers.get("x-request-id"),
      ...(payload?.error?.details && typeof payload.error.details === "object"
        ? { details: payload.error.details as AtmBaseErrorDetails }
        : {}),
      ...(typeof payload?.error?.retryable === "boolean"
        ? { retryable: payload.error.retryable }
        : {}),
    });
  }
  return payload as T;
}
