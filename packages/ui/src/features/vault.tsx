import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient, VaultItemView } from "@ayanami-task/client";
import { PlusIcon as Plus } from "@phosphor-icons/react/dist/icons/Plus";
import { LoadingRows, PageHead, SectionLoadError } from "../components/async-state.js";
import { moveRovingFocus } from "../components/keyboard-interactions.js";
import { Presence } from "../components/presence.js";
import type { Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { featureUnavailable } from "./mobile-sync-support.js";
import { VaultAccessPanel } from "./vault-access.js";
import { VaultEditor } from "./vault-editor.js";
import { VaultItems } from "./vault-items.js";
import {
  groupVaultItems,
  InfoTip,
  VAULT_ITEMS_KEY,
  VAULT_NOT_CONFIGURED,
  VAULT_QUERY_KEY,
  VAULT_REFRESH_MS,
  VAULT_STATUS_KEY,
} from "./vault-parts.js";

const TABS = ["items", "access"] as const;

/** 「密钥库」页（ATM-D-797、ATM-D-810）：密钥与分组，以及哪些项目能取用。 */
export function VaultPage({ client, notify }: { client: AyanamiClient; notify: Notify }) {
  const t = useI18n().t.vault;
  const queryClient = useQueryClient();
  const status = useQuery({
    queryKey: VAULT_STATUS_KEY,
    queryFn: () => client.getVaultStatus(),
    refetchInterval: (query) => (featureUnavailable(query.state.error) ? false : VAULT_REFRESH_MS),
  });
  const ready = status.data?.states.includes("VAULT_OK") ?? false;
  const syncing = status.data?.states.includes("VAULT_SYNC_ON") ?? false;
  const items = useQuery({
    queryKey: VAULT_ITEMS_KEY,
    queryFn: () => client.listVaultItems(),
    enabled: ready,
    refetchInterval: VAULT_REFRESH_MS,
  });
  const [tab, setTab] = useState<(typeof TABS)[number]>("items");
  /** 看哪一组：null 是全部，空字符串是未分组。 */
  const [group, setGroup] = useState<string | null>(null);
  const [editing, setEditing] = useState<"new" | VaultItemView | null>(null);
  const refresh = () => queryClient.invalidateQueries({ queryKey: VAULT_QUERY_KEY });
  const groups = groupVaultItems(items.data ?? []).flatMap((g) => g.name ?? []);

  return (
    <>
      <PageHead
        title={t.title}
        actions={
          <>
            {syncing ? (
              <span className="atm-service-status is-inline atm-sync-lamp" data-state="ok">
                {t.syncing}
              </span>
            ) : null}
            <button
              type="button"
              className="atm-button primary"
              disabled={!ready}
              onClick={() => setEditing("new")}
            >
              <Plus size={16} />
              {t.editor.create}
            </button>
          </>
        }
      />
      {ready ? (
        <>
          <div className="atm-toolbar">
            <div className="atm-tabs" role="tablist" aria-label={t.title}>
              {TABS.map((value, index) => (
                <button
                  key={value}
                  type="button"
                  id={`vault-tab-${value}`}
                  role="tab"
                  aria-selected={tab === value}
                  aria-controls="vault-tab-panel"
                  tabIndex={tab === value ? 0 : -1}
                  onClick={() => setTab(value)}
                  onKeyDown={(event) =>
                    moveRovingFocus(event, {
                      selector: '[role="tab"]',
                      index,
                      count: TABS.length,
                      onMove: (next) => setTab(TABS[next]!),
                    })
                  }
                >
                  {t.tabs[value]}
                </button>
              ))}
            </div>
          </div>
          <div id="vault-tab-panel" role="tabpanel" aria-labelledby={`vault-tab-${tab}`}>
            {tab === "access" ? (
              <VaultAccessPanel client={client} notify={notify} />
            ) : items.data ? (
              <VaultItems
                client={client}
                notify={notify}
                items={items.data}
                syncing={syncing}
                group={group}
                onGroup={setGroup}
                onCreate={() => setEditing("new")}
                onEdit={setEditing}
                refresh={refresh}
              />
            ) : items.error ? (
              <SectionLoadError message={t.loadFailed} onRetry={() => void items.refetch()} />
            ) : (
              <LoadingRows count={6} />
            )}
          </div>
        </>
      ) : status.data && status.data.reason !== VAULT_NOT_CONFIGURED ? (
        <section className="atm-panel atm-panel-body">
          <p className="atm-sync-note" data-tone="warning">
            {t.unavailable}
            <InfoTip text={t.unavailableTip} />
          </p>
        </section>
      ) : status.data || featureUnavailable(status.error) ? (
        <section className="atm-panel atm-panel-body">
          <p className="atm-sync-note">{t.hostWithout}</p>
        </section>
      ) : status.error && !status.isFetching ? (
        <SectionLoadError message={t.loadFailed} onRetry={() => void status.refetch()} />
      ) : (
        <LoadingRows count={6} />
      )}
      <Presence present={Boolean(editing)} inertWhenClosing>
        {editing ? (
          <VaultEditor
            key={editing === "new" ? "new" : editing.id}
            client={client}
            item={editing === "new" ? undefined : editing}
            groups={groups}
            initialGroup={group !== null && groups.includes(group) ? group : ""}
            close={() => setEditing(null)}
            onSaved={() => {
              setEditing(null);
              notify(t.notify.saved);
              void refresh();
            }}
          />
        ) : null}
      </Presence>
    </>
  );
}
