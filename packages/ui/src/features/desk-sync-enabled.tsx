import { useEffect, useState, type ReactNode } from "react";
import type { DeskSkipped, DeskStatus } from "@ayanami-task/client";
import { useI18n, type I18n } from "../i18n/index.js";
import {
  deskCloudNearFull,
  deskDelivery,
  deskPeerNames,
  deskPendingUpload,
  deskProjectState,
  deskQuotaFull,
  deskRoundLabel,
  deskRoundProblem,
  deskSkippedLabel,
} from "./desk-sync-support.js";
import { formatCountdown, PAIRING_VISIBLE_MS, relativeTime } from "./mobile-sync-support.js";
import { InfoTip } from "./vault-parts.js";

/** 一句话的提示条，右边一个操作（沿用「Claude Code 未登录」那条的排法）。 */
export function DeskNotice({
  text,
  tip,
  tone,
  children,
}: {
  text: string;
  tip?: string;
  tone?: "warning" | "danger" | "success" | "info";
  children?: ReactNode;
}) {
  return (
    <div className="atm-sync-note atm-desk-notice" data-tone={tone} role="status">
      <span className="atm-desk-notice-copy">
        {text}
        {tip ? <InfoTip text={tip} /> : null}
      </span>
      {children}
    </div>
  );
}

/** 现在能不能关这台电脑：都到了、正在传、等对方回来。 */
function DeliveryNote({ status }: { status: DeskStatus }) {
  const i18n = useI18n();
  const t = i18n.t.deskSync;
  const delivery = deskDelivery(status);
  if (!delivery) return null;
  const name = deskPeerNames(status, i18n) || t.otherComputer;
  const count = deskPendingUpload(status);
  if (delivery === "away") {
    return <DeskNotice text={t.delivery.away(name)} tip={t.delivery.awayTip} />;
  }
  if (delivery === "waiting") {
    return <DeskNotice text={t.delivery.waiting(name, count)} tip={t.delivery.awayTip} />;
  }
  const relay = status.link === "relay";
  return delivery === "delivered" ? (
    <DeskNotice tone="success" text={relay ? t.delivery.uploaded : t.delivery.delivered(name)} />
  ) : (
    <DeskNotice
      tone="info"
      text={relay ? t.delivery.uploading(count) : t.delivery.sending(name, count)}
    />
  );
}

function Fact({
  label,
  tip,
  title,
  children,
}: {
  label: string;
  tip?: string;
  title?: string | undefined;
  children: ReactNode;
}) {
  return (
    <div>
      {tip ? (
        <dt className="atm-desk-fact-tip">
          {label}
          <InfoTip text={tip} />
        </dt>
      ) : (
        <dt>{label}</dt>
      )}
      <dd title={title}>{children}</dd>
    </div>
  );
}

export function DeskEnabledView({
  status,
  stale,
  pending,
  skipped,
  code,
  onPairing,
  onAddress,
  onHostCode,
  hostCodeShown,
  onSync,
  onLeave,
}: {
  status: DeskStatus;
  /** 最近一次没读到，`status` 是之前的。 */
  stale: boolean;
  pending: string | null;
  skipped: DeskSkipped[] | null;
  /** 屏幕上的码：中继的配对码，或主机的地址与码。 */
  code: ReactNode;
  onPairing: () => void;
  onAddress: () => void;
  onHostCode: () => void;
  hostCodeShown: boolean;
  onSync: () => void;
  onLeave: () => void;
}) {
  const i18n = useI18n();
  const t = i18n.t.deskSync;
  const problem = deskRoundProblem(status, i18n);
  const cloudNearFull = deskCloudNearFull(status);
  const busy = pending !== null;
  const projects = status.projects.filter((p) => p.state === "ACTIVE" && p.code);
  // 密钥库随同步一起走（ATM-D-797）：宿主有密钥库时多一行，计数是已同步的条目。
  const vault = status.vault ?? null;
  const names = deskPeerNames(status, i18n);
  const lan = status.link === "lan";
  const seen =
    status.peers
      .flatMap((peer) => peer.lastSeen ?? [])
      .sort()
      .at(-1) ?? null;
  return (
    <div className="atm-sync-layout">
      <div className="atm-form">
        {deskQuotaFull(status) ? (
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
        {stale ? null : <DeliveryNote status={status} />}
        <dl className="atm-sync-facts">
          <Fact
            label={t.facts.machine}
            title={status.site === null ? undefined : t.site(status.site)}
          >
            {status.name}
          </Fact>
          <Fact label={t.facts.peer} title={names || undefined}>
            {names || t.facts.noPeer}
          </Fact>
          <Fact label={t.facts.link} title={status.address ?? undefined}>
            {!lan ? t.link.relay : status.address ? t.link.lan(status.address) : t.link.host}
          </Fact>
          {lan ? (
            <Fact label={t.facts.lastSeen}>
              {seen ? relativeTime(seen, i18n) : t.facts.notSeen}
            </Fact>
          ) : (
            <Fact label={t.facts.lastSync} title={deskRoundLabel(status.last, i18n)}>
              {relativeTime(status.lastAt, i18n)}
            </Fact>
          )}
          {status.staged > 0 ? (
            <Fact label={t.facts.pending} tip={t.pendingTip}>
              {status.staged}
            </Fact>
          ) : null}
        </dl>
        {code}
        <div className="atm-sync-form-actions">
          {status.hosting ? (
            <button
              className="atm-button"
              type="button"
              aria-expanded={hostCodeShown}
              disabled={busy}
              onClick={onHostCode}
            >
              {hostCodeShown ? t.actions.hideCode : t.actions.showCode}
            </button>
          ) : lan ? (
            <button className="atm-button" type="button" disabled={busy} onClick={onAddress}>
              {pending === "address" ? t.actions.connecting : t.actions.address}
            </button>
          ) : code ? null : (
            // 配对码已经在屏幕上时，「重新获取」就在它旁边。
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

/** 屏幕上的配对码：只在面板自己的 state 里，不进 react-query 缓存、不写日志，2 分钟后丢掉。 */
export type ShownCode = { code: string; shownAt: number };

/** 自建中继的配对码：复制、重新获取、2 分钟后自动隐藏（与「添加手机」一致）。 */
export function PairingCode({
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
