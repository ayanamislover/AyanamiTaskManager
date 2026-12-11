import { queryString, type ClientRequest } from "../http.js";

/**
 * 加密密钥库的用户路由（docs/secrets-vault.md §8.3；只经 ui-bridge 的 User，Agent 凭证一律 403）。
 * 值只出现在 `createVaultItem` / `updateVaultItem` 的请求里，任何响应都不回值；调用方不要缓存、不要落日志。
 */

export type VaultItemKind = "env" | "file";

/** §7.3 的状态码（阶段 A 只有其中几个）。 */
export type VaultStatusCode =
  | "VAULT_OK"
  | "VAULT_UNAVAILABLE"
  | "VAULT_GUARD_OFF"
  | "VAULT_GUARD_PARTIAL"
  | "VAULT_RUN_DIRS_LEFT"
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
};

/** `value` 是 UTF-8 文本；二进制的 file 值用 `valueBase64`（base64url，不带补位）。两者只给一个。 */
export type VaultItemValue = { value: string } | { valueBase64: string };

export type VaultItemCreate = VaultItemValue & {
  name: string;
  kind: VaultItemKind;
  note?: string;
};

export type VaultItemPatch = { version: number; name?: string; note?: string } & (
  | VaultItemValue
  | Record<never, never>
);

export type VaultHistoryEntry = {
  historyId: string;
  reason: "OVERWRITTEN" | "DELETED" | (string & {});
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

export function createVaultSurface(request: ClientRequest) {
  return {
    getVaultStatus: () => request<VaultStatus>("GET", "/api/v1/vault/status"),
    listVaultItems: () => request<VaultItemView[]>("GET", "/api/v1/vault/items"),
    createVaultItem: (item: VaultItemCreate) =>
      request<VaultWritten>("POST", "/api/v1/vault/items", item),
    updateVaultItem: (id: string, patch: VaultItemPatch) =>
      request<{ version: number }>("PATCH", `/api/v1/vault/items/${encodeURIComponent(id)}`, patch),
    deleteVaultItem: (id: string, version: number) =>
      request<Record<string, never>>(
        "DELETE",
        `/api/v1/vault/items/${encodeURIComponent(id)}${queryString({ version })}`,
      ),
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
