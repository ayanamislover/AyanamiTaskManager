import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient, DeskSkipped, DeskStatus } from "@ayanami-task/client";
import { InfoIcon as Info } from "@phosphor-icons/react/dist/icons/Info";
import { useDialogs } from "../components/atm-dialogs.js";
import { LoadingRows, MutationErrorAlert, SectionLoadError } from "../components/async-state.js";
import type { DesktopBridge, Notify } from "../contracts.js";
import { useI18n, type I18n } from "../i18n/index.js";
import {
  DESK_STATUS_QUERY_KEY,
  DESK_STATUS_REFRESH_MS,
  deskCloudNearFull,
  deskLamp,
  deskLeftBefore,
  deskPending,
  deskProjectState,
  deskQuotaFull,
  deskRoundLabel,
  deskRoundProblem,
  deskSkippedLabel,
} from "./desk-sync-support.js";
import {
  copyToClipboard,
  featureUnavailable,
  formatCountdown,
  PAIRING_VISIBLE_MS,
  relativeTime,
} from "./mobile-sync-support.js";

/** 屏幕上的配对码：只在这个面板自己的 state 里，不进 react-query 缓存、不写日志，2 分钟后丢掉。 */
type ShownCode = { code: string; shownAt: number };

/** 一个按钮的操作：在跑的是哪一个、最近一次的错误。不用 useMutation：开启与取配对码的应答里有配对码。 */
function useActions() {
  const [pending, setPending] = useState<string | null>(null);
  const [error, setError] = useState<unknown>(null);
  const run = async (name: string, act: () => Promise<void>) => {
    setPending(name);
    setError(null);
    try {
      await act();
    } catch (caught) {
      setError(caught);
    } finally {
      setPending(null);
    }
  };
  return { pending, error, run };
}

/**
 * 设置页「多台电脑」：同一个人在自己的两台电脑之间接力（ADR-019 WI-11 最小，ATM-D-796）。
 * 未开启时是「开启同步」与「加入」；开启后是本机、最近同步、等待中的修改与同步中的项目。
 * 出站整体暂停（ATM-D-794）、密钥缺失、云端已满各有一条提示。补充说明都在 info 图标的悬停提示里。
 */
export function DeskSyncPanel({
  client,
  desktop,
  notify,
}: {
  client: AyanamiClient;
  desktop?: DesktopBridge;
  notify: Notify;
}) {
  const status = useQuery({
    queryKey: DESK_STATUS_QUERY_KEY,
    queryFn: () => client.getDeskStatus(),
    refetchInterval: (query) =>
      featureUnavailable(query.state.error) ? false : DESK_STATUS_REFRESH_MS,
  });
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const i18n = useI18n();
  const t = i18n.t.deskSync;
  const actions = useActions();
  const [shown, setShown] = useState<ShownCode | null>(null);
  const [skipped, setSkipped] = useState<DeskSkipped[] | null>(null);
  const refresh = () => queryClient.invalidateQueries({ queryKey: DESK_STATUS_QUERY_KEY });
  const show = (code: string) => setShown({ code, shownAt: Date.now() });
  const hide = useCallback(() => setShown(null), []);

  const enable = () =>
    actions.run("enable", async () => {
      const on = await client.enableDesk();
      show(on.pairingCode);
      await refresh();
      notify(t.notify.enabled);
    });
  const join = (code: string) =>
    actions.run("join", async () => {
      const joined = await client.joinDesk(code);
      setSkipped(joined.skipped.length ? joined.skipped : null);
      await refresh();
      notify(t.notify.joined);
    });
  const pairing = () =>
    actions.run("pairing", async () => show((await client.createDeskPairing()).pairingCode));
  const syncNow = () =>
    actions.run("sync", async () => {
      await client.syncDeskNow();
      await refresh();
      notify(t.notify.synced);
    });
  const resume = () =>
    actions.run("resume", async () => {
      await client.resumeDesk();
      await refresh();
      notify(t.notify.resumed);
    });
  const leave = async () => {
    const confirmed = await dialogs.confirm({
      title: t.confirmLeave.title,
      message: t.confirmLeave.message,
      confirmLabel: t.confirmLeave.confirm,
      tone: "danger",
    });
    if (!confirmed) return;
    await actions.run("leave", async () => {
      await client.leaveDesk();
      setShown(null);
      setSkipped(null);
      await refresh();
      notify(t.notify.left);
    });
  };
  const copy = async (code: string) => {
    try {
      await copyToClipboard(desktop, code);
      notify(t.pairing.copied);
    } catch (error) {
      notify(t.copyFailed(i18n.errorText(error)));
    }
  };

  const data = status.data;
  const lamp = data ? deskLamp(data, i18n) : null;
  return (
    <section className="atm-panel atm-settings-desk" aria-labelledby="desk-panel-title">
      <div className="atm-panel-head">
        <h2 id="desk-panel-title">{t.title}</h2>
        {lamp ? (
          <span className="atm-service-status is-inline atm-sync-lamp" data-state={lamp.state}>
            {lamp.label}
          </span>
        ) : null}
      </div>
      <div className="atm-panel-body">
        {data ? (
          <div className="atm-form">
            {data.paused ? (
              <DeskNotice text={t.paused} tip={t.pausedTip} tone="warning">
                <button
                  className="atm-button"
                  type="button"
                  disabled={actions.pending !== null}
                  onClick={() => void resume()}
                >
                  {actions.pending === "resume" ? t.actions.resuming : t.actions.resume}
                </button>
              </DeskNotice>
            ) : null}
            {data.problem ? (
              <DeskNotice text={t.credentialsMissing} tip={t.credentialsMissingTip} tone="danger">
                <button
                  className="atm-button danger"
                  type="button"
                  disabled={actions.pending !== null}
                  onClick={() => void leave()}
                >
                  {t.actions.leave}
                </button>
              </DeskNotice>
            ) : data.enabled ? (
              <DeskEnabledView
                status={data}
                pending={actions.pending}
                skipped={skipped}
                pairingCode={
                  shown ? (
                    <PairingCode
                      shown={shown}
                      busy={actions.pending !== null}
                      onCopy={(code) => void copy(code)}
                      onRegenerate={() => void pairing()}
                      onHide={hide}
                    />
                  ) : null
                }
                onPairing={() => void pairing()}
                onSync={() => void syncNow()}
                onLeave={() => void leave()}
              />
            ) : (
              <DeskSetupView
                status={data}
                pending={actions.pending}
                onEnable={() => void enable()}
                onJoin={(code) => void join(code)}
              />
            )}
            <MutationErrorAlert error={actions.error} />
          </div>
        ) : status.error && featureUnavailable(status.error) ? (
          <p className="atm-sync-note">{t.hostWithout}</p>
        ) : status.error && !status.isFetching ? (
          <SectionLoadError message={t.loadFailed} onRetry={() => void status.refetch()} />
        ) : (
          <LoadingRows count={3} />
        )}
      </div>
    </section>
  );
}

/** 标题或提示条旁的 info 图标：悬停看补充说明（沿用设置页语言选择的写法）。 */
function InfoTip({ text }: { text: string }) {
  return (
    <span className="atm-info-tip" role="img" aria-label={text} title={text}>
      <Info size={15} aria-hidden="true" />
    </span>
  );
}

/** 一句话的提示条，右边一个操作（沿用「Claude Code 未登录」那条的排法）。 */
function DeskNotice({
  text,
  tip,
  tone,
  children,
}: {
  text: string;
  tip: string;
  tone: "warning" | "danger";
  children?: ReactNode;
}) {
  return (
    <div className="atm-sync-note atm-desk-notice" data-tone={tone} role="status">
      <span className="atm-desk-notice-copy">
        {text}
        <InfoTip text={tip} />
      </span>
      {children}
    </div>
  );
}

function DeskSetupView({
  status,
  pending,
  onEnable,
  onJoin,
}: {
  status: DeskStatus;
  pending: string | null;
  onEnable: () => void;
  onJoin: (code: string) => void;
}) {
  const t = useI18n().t.deskSync;
  const [code, setCode] = useState("");
  const [missing, setMissing] = useState(false);
  const left = deskLeftBefore(status);
  const busy = pending !== null || left;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!code.trim()) {
      setMissing(true);
      return;
    }
    onJoin(code.trim());
  };
  return (
    <div className="atm-sync-layout">
      {left ? (
        <p className="atm-sync-note atm-desk-wide" data-tone="warning">
          {t.setup.left}
        </p>
      ) : null}
      <div className="atm-form atm-desk-setup">
        <div className="atm-sync-subhead">
          <h3>{t.setup.enableTitle}</h3>
          <InfoTip text={t.setup.enableTip} />
        </div>
        {status.relayReady || left ? null : (
          <p className="atm-sync-note" data-tone="info">
            {t.setup.relayMissing}
          </p>
        )}
        <div className="atm-sync-form-actions">
          <button
            className="atm-button primary"
            type="button"
            disabled={busy || !status.relayReady}
            onClick={onEnable}
          >
            {pending === "enable" ? t.actions.enabling : t.actions.enable}
          </button>
        </div>
      </div>
      <form className="atm-form atm-desk-setup" noValidate onSubmit={submit}>
        <div className="atm-sync-subhead">
          <h3>{t.setup.joinTitle}</h3>
          <InfoTip text={t.setup.joinTip} />
        </div>
        <div className="atm-field">
          <label htmlFor="desk-pairing-code">{t.setup.codeLabel}</label>
          <input
            id="desk-pairing-code"
            autoComplete="off"
            spellCheck={false}
            placeholder={t.setup.codePlaceholder}
            value={code}
            disabled={left}
            onChange={(event) => {
              setCode(event.target.value);
              setMissing(false);
            }}
          />
        </div>
        {missing ? (
          <div className="atm-inline-error" role="alert">
            {t.setup.codeMissing}
          </div>
        ) : null}
        <div className="atm-sync-form-actions">
          <button className="atm-button" type="submit" disabled={busy}>
            {pending === "join" ? t.actions.joining : t.actions.join}
          </button>
        </div>
      </form>
    </div>
  );
}

function DeskEnabledView({
  status,
  pending,
  skipped,
  pairingCode,
  onPairing,
  onSync,
  onLeave,
}: {
  status: DeskStatus;
  pending: string | null;
  skipped: DeskSkipped[] | null;
  pairingCode: ReactNode;
  onPairing: () => void;
  onSync: () => void;
  onLeave: () => void;
}) {
  const i18n = useI18n();
  const t = i18n.t.deskSync;
  const problem = deskRoundProblem(status.last, i18n);
  const cloudNearFull = deskCloudNearFull(status);
  const busy = pending !== null;
  const projects = status.projects.filter((p) => p.state === "ACTIVE" && p.code);
  // 密钥库随同步一起走（ATM-D-797）：宿主有密钥库时多一行，计数是已同步的条目。
  const vault = status.vault ?? null;
  return (
    <div className="atm-sync-layout">
      <div className="atm-form">
        {deskQuotaFull(status.last) ? (
          <DeskNotice text={t.quotaFull} tip={t.quotaFullTip} tone="warning" />
        ) : cloudNearFull !== null ? (
          <DeskNotice
            text={
              // 到了上限：已有的还能改，新建的传不上去（评审 sync-tail R2-4）。
              cloudNearFull >= 1 ? t.cloudAtLimit : t.cloudNearFull(Math.floor(cloudNearFull * 100))
            }
            tip={t.cloudNearFullTip}
            tone="warning"
          />
        ) : null}
        {problem ? (
          <div className="atm-inline-error" role="alert">
            {problem}
          </div>
        ) : null}
        {skipped ? <SkippedNote skipped={skipped} i18n={i18n} /> : null}
        <dl className="atm-sync-facts">
          <div>
            <dt>{t.facts.machine}</dt>
            <dd title={status.site === null ? undefined : t.site(status.site)}>{status.name}</dd>
          </div>
          <div>
            <dt>{t.facts.lastSync}</dt>
            <dd>{relativeTime(status.lastAt, i18n)}</dd>
          </div>
          <div>
            <dt>{t.facts.result}</dt>
            <dd>{deskRoundLabel(status.last, i18n)}</dd>
          </div>
          <div>
            <dt className="atm-desk-fact-tip">
              {t.facts.pending}
              <InfoTip text={t.pendingTip} />
            </dt>
            <dd>{deskPending(status)}</dd>
          </div>
        </dl>
        {pairingCode}
        <div className="atm-sync-form-actions">
          {/* 配对码已经在屏幕上时，「重新获取」就在它旁边。 */}
          {pairingCode ? null : (
            <button className="atm-button" type="button" disabled={busy} onClick={onPairing}>
              {t.actions.pairing}
            </button>
          )}
          <button className="atm-button danger" type="button" disabled={busy} onClick={onLeave}>
            {t.actions.leave}
          </button>
          <button className="atm-button primary" type="button" disabled={busy} onClick={onSync}>
            {pending === "sync" ? t.actions.syncing : t.actions.syncNow}
          </button>
        </div>
      </div>
      <div className="atm-sync-devices">
        <div className="atm-sync-subhead">
          <h3>{t.projects.title}</h3>
          <span className="atm-badge">{projects.length}</span>
        </div>
        {projects.length || vault ? (
          <div className="atm-list atm-scroll-list">
            {projects.map((project) => (
              <article className="atm-row" key={project.code}>
                <div className="atm-row-title">{project.code}</div>
                <span className="atm-badge success">{deskProjectState(project.state, i18n)}</span>
              </article>
            ))}
            {vault ? (
              <article className="atm-row" data-desk-vault="">
                <div className="atm-row-title">{t.projects.vault}</div>
                <span className="atm-badge success">{t.projects.vaultState(vault.items)}</span>
              </article>
            ) : null}
          </div>
        ) : (
          <p className="atm-row-sub atm-sync-empty">{t.projects.empty}</p>
        )}
      </div>
    </div>
  );
}

/** 加入时只留在本机的项目：一句话加列表。 */
export function SkippedNote({ skipped, i18n }: { skipped: DeskSkipped[]; i18n: I18n }) {
  return (
    <div className="atm-sync-note atm-desk-skipped" data-tone="info" role="status">
      <p>{i18n.t.deskSync.skipped.title}</p>
      <ul>
        {skipped.map((item) => {
          const label = deskSkippedLabel(item, i18n);
          return (
            <li key={`${item.code}:${item.reason}`}>
              <strong>{label.name}</strong> · {label.reason}
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** 配对码：复制、重新获取、2 分钟后自动隐藏（与「添加手机」一致）。 */
function PairingCode({
  shown,
  busy,
  onCopy,
  onRegenerate,
  onHide,
}: {
  shown: ShownCode;
  busy: boolean;
  onCopy: (code: string) => void;
  onRegenerate: () => void;
  onHide: () => void;
}) {
  const t = useI18n().t.deskSync.pairing;
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    setNow(Date.now());
    const timer = window.setInterval(() => {
      const current = Date.now();
      if (current - shown.shownAt >= PAIRING_VISIBLE_MS) onHide();
      else setNow(current);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [shown, onHide]);
  return (
    <div className="atm-desk-pairing" role="group" aria-labelledby="desk-pairing-label">
      <div className="atm-sync-subhead">
        <h3 id="desk-pairing-label">{t.label}</h3>
        <InfoTip text={t.tip} />
      </div>
      <div className="atm-pairing-code">
        <code>{shown.code}</code>
      </div>
      <div className="atm-pairing-meta">
        <span className="atm-row-sub">
          {t.countdown(formatCountdown(PAIRING_VISIBLE_MS - (now - shown.shownAt)))}
        </span>
        <div className="atm-sync-form-actions">
          <button className="atm-button" type="button" disabled={busy} onClick={onRegenerate}>
            {t.regenerate}
          </button>
          <button className="atm-button" type="button" onClick={() => onCopy(shown.code)}>
            {t.copy}
          </button>
        </div>
      </div>
    </div>
  );
}
