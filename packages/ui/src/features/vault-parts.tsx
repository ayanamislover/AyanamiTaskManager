import { useEffect, useRef } from "react";
import type { VaultItemView } from "@ayanami-task/client";
import { InfoIcon as Info } from "@phosphor-icons/react/dist/icons/Info";

export const VAULT_QUERY_KEY = ["vault"] as const;
export const VAULT_ITEMS_KEY = [...VAULT_QUERY_KEY, "items"] as const;
export const VAULT_ACCESS_KEY = [...VAULT_QUERY_KEY, "access"] as const;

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
  selected,
  total,
  label,
  onChange,
}: {
  selected: number;
  total: number;
  label: string;
  onChange: (checked: boolean) => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  const partial = selected > 0 && selected < total;
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = partial;
  }, [partial]);
  return (
    <input
      ref={ref}
      type="checkbox"
      aria-label={label}
      checked={total > 0 && selected === total}
      disabled={!total}
      onChange={() => onChange(selected < total)}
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
