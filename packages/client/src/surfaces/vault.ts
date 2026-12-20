import { queryString, type ClientRequest } from "../http.js";

/**
 * 加密密钥库的用户路由（docs/secrets-vault.md §8.3；只经 ui-bridge 的 User，Agent 凭证一律 403）。
 * 值只出现在 `createVaultItem` / `updateVaultItem` 的请求与 `revealVaultItem` 的响应里；调用方不要缓存、不要落日志。
 */

export type VaultItemKind = "env" | "file";

/** §7.3 的状态码（阶段 A 只有其中几个）。 */
export type VaultStatusCode =
  | "VAULT_OK"
  | "VAULT_UNAVAILABLE"
  | "VAULT_GUARD_OFF"
  | "VAULT_GUARD_PARTIAL"
  | "VAULT_RUN_DIRS_LEFT"
  /** 本机在多台电脑同步里：密钥库整体在同步（ATM-D-797）。 */
  | "VAULT_SYNC_ON"
  | (string & {});

export type VaultStatus = {
  states: VaultStatusCode[];
  /** 不可用时的原因（`VAULT_DPAPI_UNAVAILABLE`、`VAULT_KEYRING_UNSEALABLE`……），可用时为 null。 */
  reason: string | null;
  items: number;
  historyRows: number;
  lkVer: number | null;
};

export type VaultItemView = {
  id: string;
  name: string;
  kind: VaultItemKind;
  size: number;
  binary: boolean;
  state: "LOCAL" | "SYNCED" | "DETACHED";
  version: number;
  updatedAt: string;
  lastUsedAt: string | null;
  /** 这一版来自另一台电脑时是那台电脑的名字；本机写的、或只在本机的为 null。 */
  syncedFrom: string | null;
  /** 这一版还没传上去（开着同步、本机刚写、还在等上传）。旧宿主不给。 */
  pending?: boolean;
  /** 分组名；没分组的为 null。分组只方便挑选，不决定哪些项目能取用。 */
  group: string | null;
};

/**
 * 值：`value` 是 UTF-8 文本，`valueBase64` 是任意字节的 base64url（不带补位）。两者只给一个。
 * 线上一律发 `valueBase64`（docs/secrets-vault.md §8.3 的契约细化）：base64url 没有需要 JSON 转义的字符，宿主可以
 * 借用请求体解析，不经解析器的临时缓冲；文本值在这里先按 UTF-8 编好。
 */
export type VaultItemValue = { value: string } | { valueBase64: string };

export type VaultItemCreate = VaultItemValue & {
  name: string;
  kind: VaultItemKind;
  note?: string;
  group?: string;
};

export type VaultItemPatch = { version: number; name?: string; note?: string; group?: string } & (
  | VaultItemValue
  | Record<never, never>
);

export type VaultHistoryEntry = {
  historyId: string;
  /** `RECONCILE`：同步时本机还没传上去的那一版被另一台电脑较新的版本盖掉（冲突记录）。 */
  reason: "OVERWRITTEN" | "DELETED" | "RECONCILE" | (string & {});
  vrev: string | null;
  sourceSite: number | null;
  createdAt: string;
};

export type VaultDeletedItem = {
  itemId: string;
  name: string;
  kind: VaultItemKind;
  lastReason: string;
  lastAt: string;
  tomb: boolean;
};

export type VaultAuditEntry = {
  id: string;
  at: string;
  principal: "USER" | "AGENT" | "SYSTEM";
  agentId: string | null;
  sessionId: string | null;
  action: string;
  itemIds: string[];
  grantId: string | null;
  grantDigest: string | null;
  runId: string | null;
  extraArgs: number | null;
  result: string;
};

export type VaultAuditPage = { entries: VaultAuditEntry[]; next: string | null };
export type VaultWritten = { id: string; version: number };

/** 历史恢复的前置条件：当前有这个条目时给它的 version，没有时给 `{ absent: true }`。 */
export type VaultRestoreWhen = { version: number } | { absent: true };

/** 不带补位的 base64url。 */
function toBase64Url(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary).replace(/\+/gu, "-").replace(/\//gu, "_").replace(/=+$/u, "");
}

/**
 * 线上的写法：`value` 换成 `valueBase64`，其余字段原样。编码用的字节缓冲是这里自己建的可变内存，用完清零
 * （评审 r2 P1-02）；JS 字符串本身不可变、无法原地擦除，那是 WebView/JS 引擎的平台限制。
 */
function onTheWire<T extends object>(input: T): Omit<T, "value"> & { valueBase64?: string } {
  if (!("value" in input) || typeof input.value !== "string") return input;
  const { value, ...rest } = input as T & { value: string };
  const bytes = new TextEncoder().encode(value);
  try {
    return { ...rest, valueBase64: toBase64Url(bytes) };
  } finally {
    bytes.fill(0);
  }
}

/** 「显示」的响应：文本给 `value`，不是 UTF-8 的给 `valueBase64`。`revealSeconds` 之后界面要遮回。 */
export type VaultRevealed = VaultItemValue & { revealSeconds: number };

/** 能取用哪些：全部文本条目（以后新加的也在内），或者只有选中的分组（之后进组的也在内）与条目（ATM-D-811）。 */
export type VaultScope =
  | { scope: "ALL" }
  | { scope: "SELECTED"; itemIds: string[]; groups: string[] };

/** 授权过的项目（ATM-D-805）；`enabled` 为 false 的已经关掉，范围还记着。 */
export type VaultProjectAccess = {
  projectId: string;
  code: string;
  name: string;
  grantedAt: string;
  enabled: boolean;
  scope: VaultScope["scope"];
  itemIds: string[];
  groups: string[];
};

export function createVaultSurface(request: ClientRequest) {
  return {
    getVaultStatus: () => request<VaultStatus>("GET", "/api/v1/vault/status"),
    listVaultItems: () => request<VaultItemView[]>("GET", "/api/v1/vault/items"),
    createVaultItem: (item: VaultItemCreate) =>
      request<VaultWritten>("POST", "/api/v1/vault/items", onTheWire(item)),
    updateVaultItem: (id: string, patch: VaultItemPatch) =>
      request<{ version: number }>(
        "PATCH",
        `/api/v1/vault/items/${encodeURIComponent(id)}`,
        onTheWire(patch),
      ),
    deleteVaultItem: (id: string, version: number) =>
      request<Record<string, never>>(
        "DELETE",
        `/api/v1/vault/items/${encodeURIComponent(id)}${queryString({ version })}`,
      ),
    /** 先记使用记录再给值；直接调用，不经 react-query（它会把响应留在缓存里）。 */
    revealVaultItem: (id: string) =>
      request<VaultRevealed>("POST", `/api/v1/vault/items/${encodeURIComponent(id)}/reveal`),
    /** 宿主把值放进剪贴板，响应里没有值；`clearAfterSeconds` 之后宿主清掉。 */
    copyVaultItem: (id: string) =>
      request<{ clearAfterSeconds: number }>(
        "POST",
        `/api/v1/vault/items/${encodeURIComponent(id)}/copy`,
      ),
    listVaultAccess: () => request<VaultProjectAccess[]>("GET", "/api/v1/vault/access"),
    /** `allow` 为 true 又不写范围时，沿用上次的（第一次是全部）。 */
    setVaultAccess: (code: string, allow: boolean, scope?: VaultScope) =>
      request<Record<string, never>>("PUT", `/api/v1/vault/access/${encodeURIComponent(code)}`, {
        allow,
        ...scope,
      }),
    /** 把条目移到一个分组（空字符串是移出分组）。 */
    setVaultGroup: (itemIds: string[], group: string) =>
      request<{ moved: number }>("PUT", "/api/v1/vault/groups", { itemIds, group }),
    /** 整组改名（空字符串是解散）：授权过它的项目照旧能用里面的条目。 */
    renameVaultGroup: (from: string, group: string) =>
      request<{ moved: number }>("PUT", "/api/v1/vault/groups", { from, group }),
    listVaultItemHistory: (id: string) =>
      request<VaultHistoryEntry[]>("GET", `/api/v1/vault/items/${encodeURIComponent(id)}/history`),
    listDeletedVaultItems: () =>
      request<VaultDeletedItem[]>("GET", `/api/v1/vault/history${queryString({ deleted: 1 })}`),
    restoreVaultHistory: (id: string, historyId: string, when: VaultRestoreWhen) =>
      request<VaultWritten>(
        "POST",
        `/api/v1/vault/items/${encodeURIComponent(id)}/history/${encodeURIComponent(historyId)}/restore`,
        when,
      ),
    listVaultAudit: (cursor?: string) =>
      request<VaultAuditPage>("GET", `/api/v1/vault/audit${queryString({ cursor })}`),
    rotateVaultKey: () => request<{ lkVer: number }>("POST", "/api/v1/vault/lk/rotate", {}),
  };
}
