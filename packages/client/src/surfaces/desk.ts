import type { ClientRequest } from "../http.js";

/**
 * 多台电脑同步（ADR-019 WI-11 最小）：同一个人在自己的几台电脑之间接力。全部是 USER_ONLY 的界面路由。
 * 状态**不含任何密钥**；配对码只从 `enableDesk` / `createDeskPairing`、主机的码只从 `hostDesk` 的响应里拿，调用方不要
 * 缓存、不要落日志。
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
  /** `ACTIVE`；退出过是 `PAUSED`（可以再开启、再连）；从未加入是 null。 */
  state: string | null;
  projects: Array<{ code: string; state: string }>;
  /** 另一台有、这台没接上的（主机是在后台自动加入的，没有别处可看）。旧宿主没有这个字段。 */
  skipped?: DeskSkipped[];
  /** 还没传上去的修改。 */
  pendingUpload: number;
  /** 收到了、还没能用上的修改（含编号相撞）。 */
  staged: number;
  /** 出站整体暂停（库被外部修改过）。 */
  paused: boolean;
  polling: boolean;
  last: DeskRound | null;
  lastAt: string | null;
  /**
   * 本机最近读到的云端用量（几分钟读一次）；还没读到是 null。上限只有中继给出时才有（atm-relay 有、AyanamiCloud
   * 没有）。旧宿主没有这个字段。
   */
  cloud?: {
    documents: number;
    bytes: number;
    maxDocuments: number | null;
    maxBytes: number | null;
  } | null;
  /**
   * 密钥库随同步一起走（ATM-D-797）：已同步的条目数与还没传上去的条目数。宿主没有密钥库、或密钥库不可用时是
   * null；旧宿主没有这个字段。
   */
  vault?: { items: number; pending: number } | null;
  /** 怎么连着的：局域网直连（ADR-021）或自建中继；没开是 null。当主机、还没人连过来时已经是 `lan`。 */
  link: "lan" | "relay" | null;
  /** 本机是局域网主机。`hosting && !enabled` 就是在等另一台连过来。 */
  hosting: boolean;
  /** 主机：要在另一台上输入的地址（电脑名在前，端口不是默认的 8790 时带着）。不是主机时是空的。 */
  addresses: string[];
  port: number | null;
  /** 连着局域网主机时，它的地址。 */
  address: string | null;
  /**
   * 别的电脑。`lastSeen`（ISO）：主机看对方上次来的时间，连着主机的看上次同步成功的时间；经中继的不知道，是 null。
   */
  peers: Array<{ site: number; name: string; lastSeen: string | null }>;
};

/** 主机上要抄到另一台的两样：地址（任选一个）与 20 位码。 */
export type DeskHosting = { code: string; addresses: string[]; port: number };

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
 * 「继续同步」：暂停期间积下的 `republished` 个本机修改按当前内容作为新修改发出。与另一台电脑重叠的修改按较新的为准，
 * 另一版进冲突记录（同步的合并规则，ATM-D-796）。
 */
export type DeskResumeResult = {
  republished: number;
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
    /** 让另一台电脑连到这台。已经开着时返回同一份；停止用 `leaveDesk`。 */
    hostDesk: () => request<DeskHosting>("POST", "/api/v1/desk/host", {}),
    /** 按主机上显示的地址与码连过去；本机现有的项目随之发布。 */
    connectDesk: (address: string, code: string) =>
      request<DeskJoinResult & { address: string }>("POST", "/api/v1/desk/connect", {
        address,
        code,
      }),
    /** 主机的地址变了：连得上才生效。 */
    setDeskAddress: (address: string) =>
      request<{ address: string; round: DeskRound }>("POST", "/api/v1/desk/address", { address }),
    resumeDesk: () => request<DeskResumeResult>("POST", "/api/v1/desk/resume", {}),
  };
}
