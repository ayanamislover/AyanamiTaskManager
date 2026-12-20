import { useEffect, useRef, useState } from "react";
import { useMutation } from "@tanstack/react-query";
import type { AyanamiClient, VaultItemView } from "@ayanami-task/client";
import { CopyIcon as Copy } from "@phosphor-icons/react/dist/icons/Copy";
import { EyeIcon as Eye } from "@phosphor-icons/react/dist/icons/Eye";
import { EyeSlashIcon as EyeSlash } from "@phosphor-icons/react/dist/icons/EyeSlash";
import { FolderMinusIcon as FolderMinus } from "@phosphor-icons/react/dist/icons/FolderMinus";
import { PencilSimpleIcon as Pencil } from "@phosphor-icons/react/dist/icons/PencilSimple";
import { PlusIcon as Plus } from "@phosphor-icons/react/dist/icons/Plus";
import { TrashIcon as Trash } from "@phosphor-icons/react/dist/icons/Trash";
import { useDialogs } from "../components/atm-dialogs.js";
import { AtmSelect } from "../components/atm-select.js";
import { Empty, MutationErrorAlert } from "../components/async-state.js";
import type { Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import {
  groupVaultItems,
  matchesVaultItem,
  PartialCheckbox,
  VAULT_GROUP_MAX,
} from "./vault-parts.js";

/** 显示出来的值与多少秒后遮回。 */
type Shown = { value: string; seconds: number };

/**
 * 左边分组、右边密钥。显示与复制直接调客户端，不经 react-query（响应会留在缓存里，评审 R1-4）。
 */
export function VaultItems({
  client,
  notify,
  items,
  syncing,
  group,
  onGroup,
  onCreate,
  onEdit,
  refresh,
}: {
  client: AyanamiClient;
  notify: Notify;
  items: VaultItemView[];
  syncing: boolean;
  group: string | null;
  onGroup: (group: string | null) => void;
  onCreate: () => void;
  onEdit: (item: VaultItemView) => void;
  refresh: () => Promise<void>;
}) {
  const t = useI18n().t.vault;
  const dialogs = useDialogs();
  const [query, setQuery] = useState("");
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const anchor = useRef<string | null>(null);
  const [useError, setUseError] = useState<unknown>(null);

  const groups = groupVaultItems(items);
  const named = groups.flatMap((g) => g.name ?? []);
  // 这一组的最后一个密钥刚移走：组没了，回到全部。
  const current = groups.some((g) => (g.name ?? "") === group) ? group : null;
  const inGroup = items.filter((item) => current === null || (item.group ?? "") === current);
  const shown = inGroup.filter((item) => matchesVaultItem(item, query));
  const chosen = shown.filter((item) => picked.has(item.id));

  const move = useMutation({
    mutationFn: ({ what, to }: { what: string[] | { group: string }; to: string }) =>
      Array.isArray(what)
        ? client.setVaultGroup(what, to)
        : client.renameVaultGroup(what.group, to),
    onSuccess: async (_, { to }) => {
      setPicked(new Set());
      await refresh();
      notify(to ? t.notify.moved(to) : t.notify.ungrouped);
    },
  });
  const remove = useMutation({
    mutationFn: (item: VaultItemView) => client.deleteVaultItem(item.id, item.version),
    onSuccess: async () => {
      await refresh();
      notify(t.notify.removed);
    },
  });
  /** 面板只显示一条错误：开始下一个操作就把上一个的收起来。还在路上的不碰：reset 会丢掉它之后的结果（评审 r2 R2-3）。 */
  const clearErrors = () => {
    setUseError(null);
    if (remove.isError) remove.reset();
    if (move.isError) move.reset();
  };
  /** 取值只经过这一次调用：响应直接交给那一行，不进任何缓存。 */
  const reveal = async (item: VaultItemView): Promise<Shown | null> => {
    clearErrors();
    try {
      const answer = await client.revealVaultItem(item.id);
      return "value" in answer ? { value: answer.value, seconds: answer.revealSeconds } : null;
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
  const askRemove = async (item: VaultItemView) => {
    clearErrors();
    const confirmed = await dialogs.confirm({
      title: t.confirmRemove.title,
      message: t.confirmRemove.message(item.name),
      confirmLabel: t.confirmRemove.confirm,
      tone: "danger",
    });
    if (confirmed) remove.mutate(item);
  };
  const askGroupName = (title: string, confirmLabel: string, initial = "") =>
    dialogs.prompt({
      title,
      label: t.groups.name,
      confirmLabel,
      initial,
      maxLength: VAULT_GROUP_MAX,
    });
  const moveTo = async (choice: string) => {
    clearErrors();
    if (!choice) return;
    const to =
      choice === "new" ? await askGroupName(t.groups.create, t.groups.moveHere) : choice.slice(1);
    if (to !== null) move.mutate({ what: chosen.map((item) => item.id), to });
  };
  const renameGroup = async (from: string) => {
    clearErrors();
    const to = await askGroupName(t.groups.rename(from), t.groups.renameConfirm, from);
    if (!to || to === from) return;
    move.mutate({ what: { group: from }, to });
    onGroup(to);
  };
  const dissolveGroup = async (name: string) => {
    clearErrors();
    const confirmed = await dialogs.confirm({
      title: t.groups.dissolve(name),
      message: t.groups.dissolveText(inGroup.length),
      confirmLabel: t.groups.dissolveConfirm,
    });
    if (confirmed) move.mutate({ what: { group: name }, to: "" });
  };
  /** 勾选；按住 Shift 时连同上一次勾选的那一行之间的一起。 */
  const pick = (item: VaultItemView, checked: boolean, range: boolean) => {
    const from = range ? shown.findIndex((i) => i.id === anchor.current) : -1;
    const to = shown.indexOf(item);
    const rows = from < 0 ? [item] : shown.slice(Math.min(from, to), Math.max(from, to) + 1);
    anchor.current = item.id;
    setPicked((before) => {
      const next = new Set(before);
      for (const row of rows) {
        if (checked) next.add(row.id);
        else next.delete(row.id);
      }
      return next;
    });
  };

  if (!items.length)
    return (
      <section className="atm-panel">
        <Empty
          title={t.items.empty}
          text={t.items.emptyText}
          action={
            <button type="button" className="atm-button primary" onClick={onCreate}>
              <Plus size={16} />
              {t.editor.create}
            </button>
          }
        />
      </section>
    );

  const rail: Array<{ key: string | null; name: string; count: number }> = [
    { key: null, name: t.groups.all, count: items.length },
    ...groups.map((g) => ({
      key: g.name ?? "",
      name: g.name ?? t.groups.none,
      count: g.items.length,
    })),
  ];
  const heading = current === null ? t.groups.all : current || t.groups.none;
  return (
    <div className="atm-vault-layout">
      <nav className="atm-panel atm-vault-groups" aria-label={t.groups.label}>
        {rail.map((entry) => (
          <button
            key={entry.key ?? "all:"}
            type="button"
            aria-current={current === entry.key ? "true" : undefined}
            onClick={() => onGroup(entry.key)}
          >
            <span title={entry.name}>{entry.name}</span>
            <span className="atm-key">{entry.count}</span>
          </button>
        ))}
      </nav>
      <section className="atm-panel" aria-labelledby="vault-items-title">
        <div className="atm-panel-head atm-vault-items-head">
          <div className="atm-vault-title">
            <PartialCheckbox
              checked={shown.length > 0 && chosen.length === shown.length}
              partial={chosen.length > 0 && chosen.length < shown.length}
              disabled={!shown.length}
              label={t.items.selectAll}
              onChange={(checked) =>
                setPicked(new Set(checked ? shown.map((item) => item.id) : []))
              }
            />
            <h2 id="vault-items-title">{heading}</h2>
            {current ? (
              <>
                <IconButton
                  label={t.groups.rename(current)}
                  onClick={() => void renameGroup(current)}
                >
                  <Pencil size={16} aria-hidden="true" />
                </IconButton>
                <IconButton
                  label={t.groups.dissolve(current)}
                  onClick={() => void dissolveGroup(current)}
                >
                  <FolderMinus size={16} aria-hidden="true" />
                </IconButton>
              </>
            ) : null}
          </div>
          {chosen.length ? (
            <div className="atm-vault-selection">
              <span aria-live="polite">{t.items.selected(chosen.length)}</span>
              <AtmSelect
                ariaLabel={t.groups.move}
                value=""
                options={[
                  { value: "", label: t.groups.move },
                  ...named.map((name) => ({ value: `=${name}`, label: name })),
                  ...(chosen.some((item) => item.group)
                    ? [{ value: "=", label: t.groups.none }]
                    : []),
                  { value: "new", label: t.groups.create },
                ]}
                onChange={(choice) => void moveTo(choice)}
              />
              <button type="button" className="atm-button" onClick={() => setPicked(new Set())}>
                {t.items.clear}
              </button>
            </div>
          ) : (
            <input
              className="atm-filter atm-vault-search"
              type="search"
              aria-label={t.items.search}
              placeholder={t.items.search}
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          )}
        </div>
        <MutationErrorAlert errors={[useError, move.error, remove.error]} />
        {shown.length ? (
          <div className="atm-list atm-vault-list">
            {shown.map((item) => (
              <VaultRow
                // 值在别处改过就换一行：旧值、还没回来的旧响应都不留。
                key={`${item.id}:${item.version}`}
                item={item}
                showGroup={current === null}
                syncing={syncing}
                busy={remove.isPending}
                picked={picked.has(item.id)}
                onPick={(checked, range) => pick(item, checked, range)}
                onReveal={() => reveal(item)}
                onCopy={() => copy(item)}
                onEdit={() => onEdit(item)}
                onRemove={() => void askRemove(item)}
              />
            ))}
          </div>
        ) : (
          <Empty title={t.items.noMatch} text="" />
        )}
      </section>
    </div>
  );
}

function IconButton({
  label,
  disabled = false,
  onClick,
  children,
}: {
  label: string;
  disabled?: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      className="atm-button atm-icon-button"
      type="button"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function VaultRow({
  item,
  showGroup,
  syncing,
  busy,
  picked,
  onPick,
  onReveal,
  onCopy,
  onEdit,
  onRemove,
}: {
  item: VaultItemView;
  showGroup: boolean;
  syncing: boolean;
  busy: boolean;
  picked: boolean;
  onPick: (checked: boolean, range: boolean) => void;
  onReveal: () => Promise<Shown | null>;
  onCopy: () => Promise<void>;
  onEdit: () => void;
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
  // 传上去之前不说「已同步」：这时换到另一台电脑还找不到它（评审 R1-5）。没开同步时不标，每一行都一样没有意义。
  const badge = !syncing
    ? null
    : item.state !== "SYNCED"
      ? { state: "local", tone: "", label: t.local }
      : item.pending
        ? { state: "pending", tone: "warning", label: t.pending }
        : { state: "synced", tone: "success", label: t.synced };
  const sub = [
    showGroup ? item.group : null,
    item.kind === "file" ? t.file : null,
    item.syncedFrom ? t.from(item.syncedFrom) : null,
  ].filter(Boolean);
  return (
    <article
      className="atm-row atm-vault-row"
      data-vault-item={item.name}
      data-picked={picked ? "true" : "false"}
    >
      {/* 按住 Shift 连选时，浏览器会顺手把经过的文字选上。 */}
      <label onMouseDown={(event) => event.shiftKey && event.preventDefault()}>
        <input
          type="checkbox"
          checked={picked}
          onChange={(event) =>
            onPick(event.target.checked, (event.nativeEvent as MouseEvent).shiftKey)
          }
        />
        <span>
          <span className="atm-row-title" title={item.name}>
            {item.name}
          </span>
          {sub.length ? <span className="atm-row-sub">{sub.join(" · ")}</span> : null}
        </span>
      </label>
      <div className="atm-vault-row-end">
        {badge ? (
          <span className={`atm-badge ${badge.tone}`} data-vault-state={badge.state}>
            {badge.label}
          </span>
        ) : null}
        {item.binary ? null : (
          <>
            <IconButton
              label={shown ? t.hide(item.name) : t.show(item.name)}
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
            </IconButton>
            <IconButton label={t.copy(item.name)} disabled={using} onClick={() => void use(onCopy)}>
              <Copy size={16} aria-hidden="true" />
            </IconButton>
          </>
        )}
        <IconButton label={t.edit(item.name)} onClick={onEdit}>
          <Pencil size={16} aria-hidden="true" />
        </IconButton>
        <IconButton label={t.remove(item.name)} disabled={busy} onClick={onRemove}>
          <Trash size={16} aria-hidden="true" />
        </IconButton>
      </div>
      {shown ? <pre className="atm-vault-value">{shown.value}</pre> : null}
    </article>
  );
}
