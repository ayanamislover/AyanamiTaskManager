import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient, VaultItemView } from "@ayanami-task/client";
import { InfoIcon as Info } from "@phosphor-icons/react/dist/icons/Info";
import { TrashIcon as Trash } from "@phosphor-icons/react/dist/icons/Trash";
import { useDialogs } from "../components/atm-dialogs.js";
import { LoadingRows, MutationErrorAlert, SectionLoadError } from "../components/async-state.js";
import type { Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { featureUnavailable } from "./mobile-sync-support.js";

export const VAULT_QUERY_KEY = ["vault"] as const;
/** 开着同步时，另一台电脑传来的条目要能自己出现：与「多台电脑」的状态同一个节奏。 */
const VAULT_REFRESH_MS = 5_000;

/**
 * 设置页「密钥库」的最小界面（ATM-D-797）：新建、列表、删除。值只在新建的请求里，列表与任何响应都不回值。
 * 开着多台电脑同步时，条目标「已同步」，另一台电脑传来的写上来自哪台电脑。补充说明在 info 图标的悬停提示里。
 */
export function VaultPanel({ client, notify }: { client: AyanamiClient; notify: Notify }) {
  const i18n = useI18n();
  const t = i18n.t.vault;
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const status = useQuery({
    queryKey: [...VAULT_QUERY_KEY, "status"],
    queryFn: () => client.getVaultStatus(),
    refetchInterval: (query) => (featureUnavailable(query.state.error) ? false : VAULT_REFRESH_MS),
  });
  const ready = status.data?.states.includes("VAULT_OK") ?? false;
  const syncing = status.data?.states.includes("VAULT_SYNC_ON") ?? false;
  const items = useQuery({
    queryKey: [...VAULT_QUERY_KEY, "items"],
    queryFn: () => client.listVaultItems(),
    enabled: ready,
    refetchInterval: VAULT_REFRESH_MS,
  });
  const refresh = () => queryClient.invalidateQueries({ queryKey: VAULT_QUERY_KEY });
  const create = useMutation({
    mutationFn: (input: { name: string; value: string }) =>
      client.createVaultItem({ name: input.name, kind: "env", value: input.value }),
    onSuccess: async () => {
      await refresh();
      notify(t.notify.created);
    },
  });
  const remove = useMutation({
    mutationFn: (item: VaultItemView) => client.deleteVaultItem(item.id, item.version),
    onSuccess: async () => {
      await refresh();
      notify(t.notify.removed);
    },
  });
  const askRemove = async (item: VaultItemView) => {
    const confirmed = await dialogs.confirm({
      title: t.confirmRemove.title,
      message: t.confirmRemove.message(item.name),
      confirmLabel: t.confirmRemove.confirm,
      tone: "danger",
    });
    if (confirmed) remove.mutate(item);
  };

  return (
    <section className="atm-panel atm-settings-vault" aria-labelledby="vault-panel-title">
      <div className="atm-panel-head">
        <h2 id="vault-panel-title">{t.title}</h2>
        {syncing ? (
          <span className="atm-service-status is-inline atm-sync-lamp" data-state="ok">
            {t.syncing}
          </span>
        ) : null}
      </div>
      <div className="atm-panel-body">
        {status.data && !ready ? (
          <p className="atm-sync-note" data-tone="warning">
            {t.unavailable}
            <InfoTip text={t.unavailableTip} />
          </p>
        ) : status.data ? (
          <div className="atm-form">
            <div className="atm-sync-layout">
              <CreateForm
                pending={create.isPending}
                onCreate={(name, value) =>
                  create.mutateAsync({ name, value }).then(
                    () => true,
                    () => false,
                  )
                }
              />
              <div className="atm-sync-devices">
                <div className="atm-sync-subhead">
                  <h3>{t.items.title}</h3>
                  <span className="atm-badge">{items.data?.length ?? 0}</span>
                </div>
                {items.data ? (
                  items.data.length ? (
                    <div className="atm-list atm-scroll-list">
                      {items.data.map((item) => (
                        <VaultRow
                          key={item.id}
                          item={item}
                          syncing={syncing}
                          busy={remove.isPending}
                          onRemove={() => void askRemove(item)}
                        />
                      ))}
                    </div>
                  ) : (
                    <p className="atm-row-sub atm-sync-empty">{t.items.empty}</p>
                  )
                ) : items.error ? (
                  <SectionLoadError message={t.loadFailed} onRetry={() => void items.refetch()} />
                ) : (
                  <LoadingRows count={2} />
                )}
              </div>
            </div>
            <MutationErrorAlert errors={[create.error, remove.error]} />
          </div>
        ) : status.error && featureUnavailable(status.error) ? (
          <p className="atm-sync-note">{t.hostWithout}</p>
        ) : status.error && !status.isFetching ? (
          <SectionLoadError message={t.loadFailed} onRetry={() => void status.refetch()} />
        ) : (
          <LoadingRows count={2} />
        )}
      </div>
    </section>
  );
}

function InfoTip({ text }: { text: string }) {
  return (
    <span className="atm-info-tip" role="img" aria-label={text} title={text}>
      <Info size={15} aria-hidden="true" />
    </span>
  );
}

function CreateForm({
  pending,
  onCreate,
}: {
  pending: boolean;
  /** 保存成功时为 true：表单这时才清空（失败时留着，改了再存）。 */
  onCreate: (name: string, value: string) => Promise<boolean>;
}) {
  const t = useI18n().t.vault.create;
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [missing, setMissing] = useState(false);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!name.trim() || !value) {
      setMissing(true);
      return;
    }
    void onCreate(name.trim(), value).then((saved) => {
      if (!saved) return;
      setValue("");
      setName("");
    });
  };
  return (
    <form className="atm-form" noValidate onSubmit={submit}>
      <div className="atm-sync-subhead">
        <h3>{t.title}</h3>
        <InfoTip text={t.tip} />
      </div>
      <div className="atm-field">
        <label htmlFor="vault-item-name">{t.name}</label>
        <input
          id="vault-item-name"
          autoComplete="off"
          spellCheck={false}
          placeholder={t.namePlaceholder}
          value={name}
          onChange={(event) => {
            setName(event.target.value);
            setMissing(false);
          }}
        />
      </div>
      <div className="atm-field">
        <label htmlFor="vault-item-value">{t.value}</label>
        <input
          id="vault-item-value"
          type="password"
          autoComplete="off"
          spellCheck={false}
          value={value}
          onChange={(event) => {
            setValue(event.target.value);
            setMissing(false);
          }}
        />
      </div>
      {missing ? (
        <div className="atm-inline-error" role="alert">
          {t.missing}
        </div>
      ) : null}
      <div className="atm-sync-form-actions">
        <button className="atm-button primary" type="submit" disabled={pending}>
          {pending ? t.saving : t.save}
        </button>
      </div>
    </form>
  );
}

function VaultRow({
  item,
  syncing,
  busy,
  onRemove,
}: {
  item: VaultItemView;
  syncing: boolean;
  busy: boolean;
  onRemove: () => void;
}) {
  const t = useI18n().t.vault.items;
  const synced = syncing && item.state === "SYNCED";
  return (
    <article className="atm-row" data-vault-item={item.name}>
      <div>
        <div className="atm-row-title" title={item.name}>
          {item.name}
        </div>
        <div className="atm-row-sub">
          {item.syncedFrom ? t.from(item.syncedFrom) : t.kind[item.kind]}
        </div>
      </div>
      <div className="atm-vault-row-end">
        <span className={`atm-badge ${synced ? "success" : ""}`}>
          {synced ? t.synced : t.local}
        </span>
        <button
          className="atm-button atm-icon-button"
          type="button"
          aria-label={t.remove(item.name)}
          title={t.remove(item.name)}
          disabled={busy}
          onClick={onRemove}
        >
          <Trash size={16} aria-hidden="true" />
        </button>
      </div>
    </article>
  );
}
