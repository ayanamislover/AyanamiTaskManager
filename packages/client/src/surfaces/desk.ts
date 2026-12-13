import type { ClientRequest } from "../http.js";

/**
 * 多台电脑同步（ADR-019 WI-11 最小）：同一个人在自己的几台电脑之间接力。全部是 USER_ONLY 的界面路由。
 * 状态**不含任何密钥**；配对码只从 `enableDesk` / `createDeskPairing` 的响应里拿，调用方不要缓存、不要落日志。
 */

/** 最近一轮同步的结果。失败时 `code` 是 `DESK_*` 或协议层的码，`error` 是服务端的本地文案。 */
export type DeskRound =
  | {
      ok: true;
      uploaded: number;
      received: number;
      applied: number;
      staged: number;
      failed: number;
      paused: boolean;
    }
  | { ok: false; code: string; error: string };

export type DeskStatus = {
  /** 本机在空间里，且密钥在。 */
  enabled: boolean;
  /** 在空间里却开不了（例如 `DESK_CREDENTIALS_MISSING`）。 */
  problem: { code: string; message: string } | null;
  /** 本机在名册里的名字。 */
  name: string;
  /** 「手机同步」已保存中继地址与 token：开启同步复用它。 */
  relayReady: boolean;
  spaceId: string | null;
  /** 本机在空间里的机器号。 */
  site: number | null;
  /** `ACTIVE`；退出过是 `PAUSED`（暂时不能重新加入）；从未加入是 null。 */
  state: string | null;
  projects: Array<{ code: string; state: string }>;
  /** 还没传上去的修改。 */
  pendingUpload: number;
  /** 收到了、还没能用上的修改（含编号相撞）。 */
  staged: number;
  /** 出站整体暂停（库被外部修改过）。 */
  paused: boolean;
  polling: boolean;
  last: DeskRound | null;
  lastAt: string | null;
};

export type DeskPairing = { pairingCode: string; spaceId: string; expiresAt: string };

/** 加入时只留在本机的项目：`code` 为空串是知识库。 */
export type DeskSkipped = {
  code: string;
  reason: "SAME_ID_LOCAL" | "SAME_CODE_OTHER_ID" | "KB_NOT_EMPTY" | string;
};

export type DeskJoinResult = {
  spaceId: string;
  site: number;
  projects: string[];
  skipped: DeskSkipped[];
  round: DeskRound;
};

/**
 * 「继续同步」：暂停期间没发出去的本机内容不发出去。`restored` 个单元按同步版本恢复，其中 `conflicts` 个的本机内容
 * 与同步版本不同，存进了本机冲突记录（可找回）。
 */
export type DeskResumeResult = {
  restored: number;
  conflicts: number;
  paused: boolean;
  round: DeskRound | null;
};

export function createDeskSurface(request: ClientRequest) {
  return {
    getDeskStatus: () => request<DeskStatus>("GET", "/api/v1/desk/status"),
    enableDesk: () =>
      request<DeskPairing & { projects: string[]; round: DeskRound }>(
        "POST",
        "/api/v1/desk/enable",
        {},
      ),
    joinDesk: (code: string) => request<DeskJoinResult>("POST", "/api/v1/desk/join", { code }),
    leaveDesk: () => request<{ left: true }>("POST", "/api/v1/desk/leave", {}),
    syncDeskNow: () => request<DeskRound>("POST", "/api/v1/desk/sync", {}),
    createDeskPairing: () => request<DeskPairing>("POST", "/api/v1/desk/pairing", {}),
    resumeDesk: () => request<DeskResumeResult>("POST", "/api/v1/desk/resume", {}),
  };
}
