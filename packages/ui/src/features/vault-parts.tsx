import { useEffect, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import type { AyanamiClient, VaultItemView } from "@ayanami-task/client";
import { InfoIcon as Info } from "@phosphor-icons/react/dist/icons/Info";
import { isMac } from "../hooks/platform.js";

export const VAULT_QUERY_KEY = ["vault"] as const;
export const VAULT_STATUS_KEY = [...VAULT_QUERY_KEY, "status"] as const;
export const VAULT_ITEMS_KEY = [...VAULT_QUERY_KEY, "items"] as const;
export const VAULT_ACCESS_KEY = [...VAULT_QUERY_KEY, "access"] as const;

/** 宿主没接密钥库（Mac）。钥匙坏了之类的不可用是别的原因。 */
export const VAULT_NOT_CONFIGURED = "VAULT_NOT_CONFIGURED";

/** 宿主有没有密钥库：没有就哪里都不提。不会变，读一次就够；还没读到时按平台猜，免得界面跳一下。 */
export function useHasVault(client: AyanamiClient): boolean {
  const status = useQuery({
    queryKey: VAULT_STATUS_KEY,
    queryFn: () => client.getVaultStatus(),
    staleTime: Infinity,
    refetchInterval: false,
  });
  return status.data ? status.data.reason !== VAULT_NOT_CONFIGURED : !isMac();
}

/** 开着同步时，另一台电脑传来的密钥要能自己出现：与「多台电脑」的状态同一个节奏。 */
export const VAULT_REFRESH_MS = 5_000;

/** 与服务里的上限一致（`GROUP_MAX`）。 */
export const VAULT_GROUP_MAX = 40;

/** 标题旁的补充说明：info 图标加悬停提示。 */
export function InfoTip({ text }: { text: string }) {
  return (
    <span className="atm-info-tip" role="img" aria-label={text} title={text}>
      <Info size={15} aria-hidden="true" />
    </span>
  );
}

export function Switch({
  checked,
  label,
  disabled = false,
  onChange,
}: {
  checked: boolean;
  label: string;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      className="atm-switch"
      aria-checked={checked}
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    >
      <span aria-hidden="true" />
    </button>
  );
}

/** 带「选了一部分」状态的勾选框：HTML 里没有对应的属性，只能在元素上设。 */
export function PartialCheckbox({
  checked,
  partial,
  disabled = false,
  label,
  onChange,
}: {
  checked: boolean;
  /** 没全选上，但选了一些。 */
  partial: boolean;
  disabled?: boolean;
  label: string;
  onChange: (checked: boolean) => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = partial;
  }, [partial]);
  return (
    <input
      ref={ref}
      type="checkbox"
      aria-label={label}
      checked={checked}
      disabled={disabled}
      onChange={() => onChange(!checked)}
    />
  );
}

export type VaultGroup = { name: string | null; items: VaultItemView[] };

/** 按分组归拢：分组按名字排，未分组的在最后；没有密钥的分组不存在。 */
export function groupVaultItems(items: readonly VaultItemView[]): VaultGroup[] {
  const groups = new Map<string | null, VaultItemView[]>();
  for (const item of items) {
    const group = item.group ?? null;
    groups.set(group, [...(groups.get(group) ?? []), item]);
  }
  return [...groups]
    .map(([name, members]) => ({ name, items: members }))
    .sort((a, b) =>
      a.name === null ? 1 : b.name === null ? -1 : a.name.localeCompare(b.name, "zh-CN"),
    );
}

/** 按名字或分组搜，不分大小写。 */
export function matchesVaultItem(item: VaultItemView, query: string): boolean {
  const wanted = query.trim().toLowerCase();
  return !wanted || `${item.name}\n${item.group ?? ""}`.toLowerCase().includes(wanted);
}
