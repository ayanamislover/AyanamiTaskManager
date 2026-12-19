import { useEffect, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient, VaultItemView } from "@ayanami-task/client";
import { CopyIcon as Copy } from "@phosphor-icons/react/dist/icons/Copy";
import { EyeIcon as Eye } from "@phosphor-icons/react/dist/icons/Eye";
import { EyeSlashIcon as EyeSlash } from "@phosphor-icons/react/dist/icons/EyeSlash";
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
 * 设置页「密钥库」的最小界面（ATM-D-797）：新建、列表、显示、复制、删除。值只在新建的请求与「显示」的响应里。
 * 开着多台电脑同步时，条目传上去之后标「已同步」（还没传上去时标「待上传」），另一台电脑传来的写上来自哪台电脑。
 * 补充说明在 info 图标的悬停提示里。
 *
 * 新建、显示、复制直接调客户端，提交中与错误放在面板自己的 state 里：不经 react-query 的 mutation——它会把请求参数与响应（含值）
 * 留在 mutation 缓存里好几分钟（评审 R1-4）。react-query 只管不含值的状态与列表。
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
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<unknown>(null);
  /**
   * 值只经过这一次调用，不进任何缓存。保存成功后先清空这次提交的表单（`saved`），再放开按钮、刷新列表：
   * 刷新还没完成时用户已经在填下一条，旧请求的回调也不会动它（评审 R2-5）。失败时表单留着，改了再存。
   */
  const create = async (name: string, value: string, saved: () => void): Promise<void> => {
    setCreating(true);
    setCreateError(null);
    try {
      await client.createVaultItem({ name, kind: "env", value });
    } catch (error) {
      setCreateError(error);
      setCreating(false);
      return;
    }
    saved();
    setCreating(false);
    notify(t.notify.created);
    await refresh();
  };
  const [useError, setUseError] = useState<unknown>(null);
  /** 面板只显示一条错误：开始下一个操作就把上一个的收起来，免得挡住新的。 */
  const clearErrors = () => {
    setCreateError(null);
    setUseError(null);
    // 删除还在路上时不碰它：reset 会丢掉它的进行中状态与之后的结果（评审 r2 R2-3）。
    if (remove.isError) remove.reset();
  };
  /** 取值只经过这一次调用：响应直接交给那一行，不进任何缓存。 */
  const reveal = async (item: VaultItemView): Promise<Shown | null> => {
    clearErrors();
    try {
      const shown = await client.revealVaultItem(item.id);
      return "value" in shown ? { value: shown.value, seconds: shown.revealSeconds } : null;
    } catch (error) {
      setUseError(error);
      return null;
    }
  };
  const copy = async (item: VaultItemView): Promise<void> => {
    clearErrors();
    try {
      const { clearAfterSeconds } = await client.copyVaultItem(item.id);
      notify(t.notify.copied(clearAfterSeconds));
    } catch (error) {
      setUseError(error);
    }
  };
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
              <CreateForm pending={creating} onCreate={create} />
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
                          // 值在别处改过就换一行：旧值、还没回来的旧响应都不留。
                          key={`${item.id}:${item.version}`}
                          item={item}
                          syncing={syncing}
                          busy={remove.isPending}
                          onReveal={() => reveal(item)}
                          onCopy={() => copy(item)}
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
            <MutationErrorAlert errors={[createError, useError, remove.error]} />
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

/** 字段还是提交时的内容就清空，之后又改过就留着。 */
export function clearIfSubmitted(current: string, submitted: string): string {
  return current === submitted ? "" : current;
}

function CreateForm({
  pending,
  onCreate,
}: {
  pending: boolean;
  /** 保存成功时先调 `saved`（清空这次提交的内容），失败时不调。 */
  onCreate: (name: string, value: string, saved: () => void) => Promise<void>;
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
    const submitted = { name, value };
    // 只清空这次提交的内容：请求在路上时又改过的字段保持原样。
    void onCreate(name.trim(), value, () => {
      setValue((current) => clearIfSubmitted(current, submitted.value));
      setName((current) => clearIfSubmitted(current, submitted.name));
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

/** 显示出来的值与多少秒后遮回。 */
type Shown = { value: string; seconds: number };

function VaultRow({
  item,
  syncing,
  busy,
  onReveal,
  onCopy,
  onRemove,
}: {
  item: VaultItemView;
  syncing: boolean;
  busy: boolean;
  onReveal: () => Promise<Shown | null>;
  onCopy: () => Promise<void>;
  onRemove: () => void;
}) {
  const t = useI18n().t.vault.items;
  const [shown, setShown] = useState<Shown | null>(null);
  const [using, setUsing] = useState(false);
  // 到时间自动遮回。
  useEffect(() => {
    if (!shown) return;
    const timer = window.setTimeout(() => setShown(null), shown.seconds * 1000);
    return () => window.clearTimeout(timer);
  }, [shown]);
  const use = async (work: () => Promise<void>) => {
    setUsing(true);
    await work();
    setUsing(false);
  };
  const inSync = syncing && item.state === "SYNCED";
  // 传上去之前不说「已同步」：这时换到另一台电脑还找不到它（评审 R1-5）。
  const badge = !inSync
    ? { state: "local", tone: "", label: t.local }
    : item.pending
      ? { state: "pending", tone: "warning", label: t.pending }
      : { state: "synced", tone: "success", label: t.synced };
  return (
    <article className="atm-row" data-vault-item={item.name}>
      <div>
        <div className="atm-row-title" title={item.name}>
          {item.name}
        </div>
        <div className="atm-row-sub">
          {item.syncedFrom ? t.from(item.syncedFrom) : t.kind[item.kind]}
        </div>
        {shown ? <pre className="atm-vault-value">{shown.value}</pre> : null}
      </div>
      <div className="atm-vault-row-end">
        <span className={`atm-badge ${badge.tone}`} data-vault-state={badge.state}>
          {badge.label}
        </span>
        {item.binary ? null : (
          <>
            <button
              className="atm-button atm-icon-button"
              type="button"
              aria-label={shown ? t.hide(item.name) : t.show(item.name)}
              title={shown ? t.hide(item.name) : t.show(item.name)}
              disabled={using}
              onClick={() =>
                shown ? setShown(null) : void use(async () => setShown(await onReveal()))
              }
            >
              {shown ? (
                <EyeSlash size={16} aria-hidden="true" />
              ) : (
                <Eye size={16} aria-hidden="true" />
              )}
            </button>
            <button
              className="atm-button atm-icon-button"
              type="button"
              aria-label={t.copy(item.name)}
              title={t.copy(item.name)}
              disabled={using}
              onClick={() => void use(onCopy)}
            >
              <Copy size={16} aria-hidden="true" />
            </button>
          </>
        )}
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
