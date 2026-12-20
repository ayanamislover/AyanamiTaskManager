import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type {
  AyanamiClient,
  VaultItemView,
  VaultProjectAccess,
  VaultScope,
} from "@ayanami-task/client";
import { XIcon as X } from "@phosphor-icons/react/dist/icons/X";
import {
  Empty,
  LoadingRows,
  MutationErrorAlert,
  SectionLoadError,
} from "../components/async-state.js";
import { moveRovingFocus } from "../components/keyboard-interactions.js";
import type { PresenceRootProps } from "../components/presence.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { useI18n } from "../i18n/index.js";
import {
  groupVaultItems,
  InfoTip,
  matchesVaultItem,
  PartialCheckbox,
  VAULT_ITEMS_KEY,
} from "./vault-parts.js";

const SCOPES = ["ALL", "SELECTED"] as const;

type Changes = ReadonlyMap<string, boolean>;

/** 全部，或者在原来的选择上改了哪些分组、哪些条目（→ 勾没勾）。 */
export type VaultChoice = "ALL" | { groups: Changes; items: Changes };

/** 不是文本的放不进环境变量，Agent 用不了。 */
export function usableItems(items: readonly VaultItemView[]): VaultItemView[] {
  return items.filter((item) => !item.binary);
}

/**
 * 在原来的选择上套用改过的，没动过的原样留着：单独勾过的，后来进了已授权的分组也还在（评审 r1 R1-1）。
 * 新勾的分组在编辑途中没了能用的密钥就不算：界面上已经看不到它（评审 r1 R1-2）。
 */
export function applyVaultChoice(
  saved: Pick<VaultProjectAccess, "groups" | "itemIds"> | undefined,
  { groups, items }: Exclude<VaultChoice, "ALL">,
  usable: readonly VaultItemView[],
): { groups: string[]; itemIds: string[] } {
  const had = new Set(saved?.groups);
  const open = new Set([...had, ...groups.keys()].filter((g) => groups.get(g) ?? had.has(g)));
  const picked = new Set(saved?.itemIds);
  return {
    groups: [...open].filter((g) => had.has(g) || usable.some((item) => item.group === g)),
    itemIds: usable
      .filter((item) => items.get(item.id) ?? picked.has(item.id))
      .map((item) => item.id),
  };
}

/** 选这个项目能取用哪些密钥：全部，或按分组勾选。勾整组的，之后进组的也在内（ATM-D-811）。 */
export function VaultScopeModal({
  client,
  project,
  current,
  pending,
  error,
  close,
  onSave,
  ...presenceRootProps
}: {
  client: AyanamiClient;
  project: { code: string; name: string };
  /** 上次的范围；还没授权过时没有。 */
  current: VaultProjectAccess | undefined;
  pending: boolean;
  error: unknown;
  close: () => void;
  onSave: (choice: VaultChoice) => void;
} & PresenceRootProps) {
  const { t: all } = useI18n();
  const t = all.vault;
  const dialogRef = useDialogAccessibility(close, presenceRootProps["data-presence"] !== "closing");
  const items = useQuery({ queryKey: VAULT_ITEMS_KEY, queryFn: () => client.listVaultItems() });
  const [scope, setScope] = useState<VaultScope["scope"]>(current?.scope ?? "ALL");
  // 只记用户改过的，保存时套在服务端当时的选择上。
  const [changes, setChanges] = useState<Exclude<VaultChoice, "ALL">>({
    groups: new Map(),
    items: new Map(),
  });
  const [query, setQuery] = useState("");
  // 刷新失败时手里是旧的一份：不照着它授权（评审 r2 R2-3）。
  const known = items.error ? undefined : items.data;
  const usable = usableItems(known ?? []);
  const choice = applyVaultChoice(current, changes, usable);
  const isOpen = (group: string | null) => group !== null && choice.groups.includes(group);
  const single = new Set(choice.itemIds);
  const isPicked = (item: VaultItemView) => isOpen(item.group ?? null) || single.has(item.id);
  const picked = usable.filter(isPicked).length;
  const groups = groupVaultItems(usable.filter((item) => matchesVaultItem(item, query)));
  // 授权过、现在空着的分组也列出来：之后进组的照样会开放，要看得见、取消得了。
  for (const name of current?.groups ?? [])
    if (
      name.toLowerCase().includes(query.trim().toLowerCase()) &&
      !groups.some((g) => g.name === name)
    )
      groups.unshift({ name, items: [] });
  const membersOf = (group: string | null) =>
    usable.filter((item) => (item.group ?? null) === group);
  const change = (items: (readonly [string, boolean])[], group?: readonly [string, boolean]) =>
    setChanges((last) => ({
      groups: group ? new Map([...last.groups, group]) : last.groups,
      items: new Map([...last.items, ...items]),
    }));
  /** 勾的是分组本身，不受搜索影响，组里单独勾过的并进去；未分组的没有「整组」，只勾列出来的这些。 */
  const pickGroup = (group: string | null, listed: VaultItemView[], checked: boolean) =>
    group === null
      ? change(listed.map((item) => [item.id, checked]))
      : change(
          membersOf(group).map((item) => [item.id, false]),
          [group, checked],
        );
  /** 从整组里取消一个：改成单独勾着其余的。 */
  const pickItem = (item: VaultItemView, checked: boolean) => {
    const group = item.group ?? null;
    if (group !== null && isOpen(group))
      change(
        membersOf(group).map((other) => [other.id, other.id !== item.id]),
        [group, false],
      );
    else change([[item.id, checked]]);
  };
  return (
    <div {...presenceRootProps} className="atm-modal-backdrop">
      <section
        ref={dialogRef}
        className="atm-modal atm-vault-scope"
        role="dialog"
        aria-modal="true"
        aria-labelledby="vault-scope-title"
        tabIndex={-1}
      >
        <header className="atm-modal-head">
          <div className="atm-vault-title">
            <h2 id="vault-scope-title">{t.scope.title(project.name)}</h2>
            <InfoTip text={t.access.tip} />
          </div>
          <button
            type="button"
            className="atm-button atm-icon-button"
            onClick={close}
            aria-label={all.common.close}
          >
            <X size={17} />
          </button>
        </header>
        <div className="atm-modal-body atm-form">
          <div className="atm-vault-scope-bar">
            <div className="atm-tabs" role="radiogroup" aria-label={t.scope.aria}>
              {SCOPES.map((value, index) => (
                <button
                  key={value}
                  type="button"
                  role="radio"
                  aria-checked={scope === value}
                  tabIndex={scope === value ? 0 : -1}
                  onClick={() => setScope(value)}
                  onKeyDown={(event) =>
                    moveRovingFocus(event, {
                      selector: '[role="radio"]',
                      index,
                      count: SCOPES.length,
                      vertical: true,
                      onMove: (next) => setScope(SCOPES[next]!),
                    })
                  }
                >
                  {t.scope.choices[value]}
                </button>
              ))}
            </div>
            {scope === "SELECTED" && usable.length ? (
              <input
                className="atm-filter"
                type="search"
                aria-label={t.items.search}
                placeholder={t.items.search}
                value={query}
                onChange={(event) => setQuery(event.target.value)}
              />
            ) : null}
          </div>
          {known ? (
            scope === "ALL" ? (
              <p className="atm-dialog-message">{t.scope.allText(usable.length)}</p>
            ) : groups.length ? (
              <div className="atm-vault-picker">
                {groups.map((group) => {
                  const label = group.name ?? t.groups.none;
                  const open = isOpen(group.name);
                  const members = group.name === null ? group.items : membersOf(group.name);
                  const selected = members.filter(isPicked).length;
                  const whole = group.name === null ? selected === members.length : open;
                  return (
                    <section key={group.name ?? ""} aria-label={label}>
                      <label className="atm-vault-picker-head">
                        <PartialCheckbox
                          checked={whole}
                          partial={!whole && selected > 0}
                          label={t.scope.wholeGroup(label)}
                          onChange={(checked) => pickGroup(group.name, group.items, checked)}
                        />
                        <span>{label}</span>
                        <span className="atm-key">
                          {selected}/{members.length}
                        </span>
                        {open ? (
                          <span className="atm-vault-picker-later">{t.scope.later}</span>
                        ) : null}
                      </label>
                      <div className="atm-vault-picker-items">
                        {group.items.map((item) => (
                          <label key={item.id} data-picked={isPicked(item)}>
                            <input
                              type="checkbox"
                              checked={isPicked(item)}
                              onChange={(event) => pickItem(item, event.target.checked)}
                            />
                            <span title={item.name}>{item.name}</span>
                          </label>
                        ))}
                      </div>
                    </section>
                  );
                })}
              </div>
            ) : (
              <Empty title={usable.length ? t.items.noMatch : t.items.empty} text="" />
            )
          ) : items.error ? (
            <SectionLoadError message={t.loadFailed} onRetry={() => void items.refetch()} />
          ) : (
            <LoadingRows count={4} />
          )}
          <MutationErrorAlert errors={[error]} />
        </div>
        <footer className="atm-modal-foot">
          {scope === "SELECTED" ? (
            <span className="atm-vault-picked" aria-live="polite">
              {t.items.selected(picked)}
            </span>
          ) : null}
          <button type="button" className="atm-button" onClick={close}>
            {all.common.cancel}
          </button>
          <button
            type="button"
            className="atm-button primary"
            disabled={
              pending ||
              !known ||
              (scope === "SELECTED" && !choice.groups.length && !choice.itemIds.length)
            }
            onClick={() => onSave(scope === "ALL" ? scope : changes)}
          >
            {current?.enabled ? t.scope.save : t.scope.allow}
          </button>
        </footer>
      </section>
    </div>
  );
}
