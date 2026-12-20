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

/** 全部，或者在原来的选择上改了哪些（条目 ID → 勾没勾）。 */
export type VaultChoice = "ALL" | ReadonlyMap<string, boolean>;

/** 不是文本的放不进环境变量，Agent 用不了。 */
export function usableItems(items: readonly VaultItemView[]): VaultItemView[] {
  return items.filter((item) => !item.binary);
}

/** 选这个项目能取用哪些密钥：全部，或按分组勾选。 */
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
  const [changes, setChanges] = useState<ReadonlyMap<string, boolean>>(new Map());
  const before = new Set(current?.itemIds);
  const isPicked = (id: string) => changes.get(id) ?? before.has(id);
  const [query, setQuery] = useState("");
  // 刷新失败时手里是旧的一份：不照着它授权（评审 r2 R2-3）。
  const known = items.error ? undefined : items.data;
  const usable = usableItems(known ?? []);
  const chosen = usable.filter((item) => isPicked(item.id)).map((item) => item.id);
  const groups = groupVaultItems(usable.filter((item) => matchesVaultItem(item, query)));
  const pick = (ids: string[], checked: boolean) =>
    setChanges((last) => new Map([...last, ...ids.map((id) => [id, checked] as const)]));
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
                  const ids = group.items.map((item) => item.id);
                  const selected = ids.filter(isPicked).length;
                  return (
                    <section key={group.name ?? ""} aria-label={label}>
                      <label className="atm-vault-picker-head">
                        <PartialCheckbox
                          selected={selected}
                          total={ids.length}
                          label={t.scope.wholeGroup(label)}
                          onChange={(checked) => pick(ids, checked)}
                        />
                        <span>{label}</span>
                        <span className="atm-key">
                          {selected}/{ids.length}
                        </span>
                      </label>
                      <div className="atm-vault-picker-items">
                        {group.items.map((item) => (
                          <label key={item.id} data-picked={isPicked(item.id)}>
                            <input
                              type="checkbox"
                              checked={isPicked(item.id)}
                              onChange={(event) => pick([item.id], event.target.checked)}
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
              {t.items.selected(chosen.length)}
            </span>
          ) : null}
          <button type="button" className="atm-button" onClick={close}>
            {all.common.cancel}
          </button>
          <button
            type="button"
            className="atm-button primary"
            disabled={pending || !known || (scope === "SELECTED" && !chosen.length)}
            onClick={() => onSave(scope === "ALL" ? scope : changes)}
          >
            {current?.enabled ? t.scope.save : t.scope.allow}
          </button>
        </footer>
      </section>
    </div>
  );
}
