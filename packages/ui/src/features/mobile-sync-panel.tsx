import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient, SyncStatus } from "@ayanami-task/client";
import { useDialogs } from "../components/atm-dialogs.js";
import { LoadingRows, MutationErrorAlert, SectionLoadError } from "../components/async-state.js";
import { Presence } from "../components/presence.js";
import type { DesktopBridge, Notify } from "../contracts.js";
import { useI18n, useT } from "../i18n/index.js";
import { SyncConfigForm } from "./mobile-sync-form.js";
import { PairingDialog } from "./mobile-sync-pairing.js";
import {
  deviceKindLabel,
  deviceOnline,
  featureAbsent,
  featureUnavailable,
  pollingLabel,
  relativeTime,
  SYNC_STATUS_QUERY_KEY,
  SYNC_STATUS_REFRESH_MS,
  syncLamp,
} from "./mobile-sync-support.js";

/**
 * 设置页「手机同步」：用户自己的中继服务器、状态、已配对设备、配对与重置。
 * 默认关闭；不配置时 ATM 仍是纯本地工具（docs/mobile-sync.md §1）。
 */
export function MobileSyncPanel({
  client,
  desktop,
  notify,
}: {
  client: AyanamiClient;
  desktop?: DesktopBridge;
  notify: Notify;
}) {
  const status = useQuery({
    queryKey: SYNC_STATUS_QUERY_KEY,
    queryFn: () => client.getSyncStatus(),
    refetchInterval: (query) =>
      featureUnavailable(query.state.error) ? false : SYNC_STATUS_REFRESH_MS,
  });
  const i18n = useI18n();
  const t = i18n.t.mobileSync;
  const [pairingOpen, setPairingOpen] = useState(false);
  const lamp = status.data ? syncLamp(status.data, i18n) : null;
  if (featureAbsent(status.error)) return null;
  return (
    <>
      <section className="atm-panel atm-settings-sync" aria-labelledby="sync-panel-title">
        <div className="atm-panel-head">
          <h2 id="sync-panel-title">{t.title}</h2>
          {lamp ? (
            <span
              className="atm-service-status is-inline atm-sync-lamp"
              data-state={lamp.state}
              // 英文界面里没有码的诊断原文只放进下面的 data-diagnostic 详情区，不进悬停提示。
              title={(lamp.diagnostic && i18n.lang !== "zh-CN" ? null : lamp.reason) ?? undefined}
            >
              {lamp.label}
            </span>
          ) : null}
        </div>
        <div className="atm-panel-body">
          {status.data ? (
            status.data.enabled ? (
              <SyncEnabledView
                client={client}
                status={status.data}
                notify={notify}
                onPair={() => setPairingOpen(true)}
              />
            ) : (
              <div className="atm-form">
                <p className="atm-row-sub atm-sync-intro">{t.intro}</p>
                <PlaintextSecretNote status={status.data} />
                <SyncConfigForm
                  client={client}
                  status={status.data}
                  notify={notify}
                  mode="enable"
                />
              </div>
            )
          ) : status.error && featureUnavailable(status.error) ? (
            <p className="atm-sync-note">{t.hostWithoutSync}</p>
          ) : status.error && !status.isFetching ? (
            <SectionLoadError message={t.loadFailed} onRetry={() => void status.refetch()} />
          ) : (
            <LoadingRows count={3} />
          )}
        </div>
      </section>
      <Presence present={pairingOpen} inertWhenClosing>
        {pairingOpen ? (
          <PairingDialog
            client={client}
            {...(desktop ? { desktop } : {})}
            notify={notify}
            close={() => setPairingOpen(false)}
          />
        ) : null}
      </Presence>
    </>
  );
}

function PlaintextSecretNote({ status }: { status: SyncStatus }) {
  const t = useT();
  if (status.secretStore !== "plaintext") return null;
  return (
    <p className="atm-sync-note" data-tone="warning">
      {t.mobileSync.plaintextSecrets}
    </p>
  );
}

function SyncEnabledView({
  client,
  status,
  notify,
  onPair,
}: {
  client: AyanamiClient;
  status: SyncStatus;
  notify: Notify;
  onPair: () => void;
}) {
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const i18n = useI18n();
  const t = i18n.t.mobileSync;
  const [editing, setEditing] = useState(false);
  const lamp = syncLamp(status, i18n);
  const refresh = () => queryClient.invalidateQueries({ queryKey: SYNC_STATUS_QUERY_KEY });
  const disable = useMutation({
    mutationFn: () => client.updateSyncConfig({ enabled: false }),
    onSuccess: async () => {
      await refresh();
      notify(t.notify.disabled);
    },
  });
  const reset = useMutation({
    mutationFn: () => client.resetSyncSpace(),
    onSuccess: async () => {
      await refresh();
      notify(t.notify.reset);
    },
  });
  const confirmReset = async () => {
    const confirmed = await dialogs.confirm({
      title: t.confirmReset.title,
      message: t.confirmReset.message,
      confirmLabel: t.confirmReset.confirm,
      tone: "danger",
    });
    if (confirmed) reset.mutate();
  };
  const pending = disable.isPending || reset.isPending;
  const devices = status.paired;
  return (
    <div className="atm-sync-layout">
      <div className="atm-form">
        <PlaintextSecretNote status={status} />
        {lamp.reason ? (
          <div className="atm-inline-error" role="alert">
            {t.syncError(lamp.reason, lamp.diagnostic)}
          </div>
        ) : null}
        <dl className="atm-sync-facts">
          <div>
            <dt>{t.facts.relay}</dt>
            <dd title={status.relayUrl ?? undefined}>
              {relayHost(status.relayUrl) ?? t.facts.relayUnset}
            </dd>
          </div>
          <div>
            <dt>{t.facts.lastSync}</dt>
            <dd>{relativeTime(status.lastSyncAt, i18n)}</dd>
          </div>
          <div>
            <dt>{t.facts.pendingCommands}</dt>
            <dd>{status.pendingCommands}</dd>
          </div>
          <div>
            <dt>{t.facts.polling}</dt>
            <dd>{pollingLabel(status.longPoll, i18n.t)}</dd>
          </div>
        </dl>
        {editing ? (
          <SyncConfigForm
            client={client}
            status={status}
            notify={notify}
            mode="edit"
            onDone={() => setEditing(false)}
          />
        ) : null}
        <MutationErrorAlert errors={[disable.error, reset.error]} />
        {editing ? null : (
          <div className="atm-sync-form-actions">
            <button
              className="atm-button"
              type="button"
              disabled={pending}
              onClick={() => setEditing(true)}
            >
              {t.actions.edit}
            </button>
            <button
              className="atm-button"
              type="button"
              disabled={pending}
              onClick={() => disable.mutate()}
            >
              {t.actions.disable}
            </button>
            <button
              className="atm-button danger"
              type="button"
              disabled={pending}
              onClick={() => void confirmReset()}
            >
              {t.actions.reset}
            </button>
            <button
              className="atm-button primary"
              type="button"
              disabled={pending}
              onClick={onPair}
            >
              {t.actions.pair}
            </button>
          </div>
        )}
      </div>
      <div className="atm-sync-devices">
        <div className="atm-sync-subhead">
          <h3>{t.devices.title}</h3>
          <span className="atm-badge">{devices.length}</span>
        </div>
        {devices.length ? (
          <div className="atm-list atm-scroll-list">
            {devices.map((device) => {
              const online = deviceOnline(device);
              return (
                <article className="atm-row" key={device.id}>
                  <div>
                    <div className="atm-row-title" title={device.name}>
                      {device.name}
                    </div>
                    <div className="atm-row-sub">
                      {t.devices.row(
                        deviceKindLabel(device.kind, i18n.t),
                        relativeTime(device.at, i18n),
                      )}
                    </div>
                  </div>
                  <span className={`atm-badge ${online ? "success" : ""}`}>
                    {online ? t.devices.online : t.devices.offline}
                  </span>
                </article>
              );
            })}
          </div>
        ) : (
          <p className="atm-row-sub atm-sync-empty">{t.devices.empty}</p>
        )}
      </div>
    </div>
  );
}

function relayHost(relayUrl: string | null): string | null {
  if (!relayUrl) return null;
  try {
    return new URL(relayUrl).host;
  } catch {
    return relayUrl;
  }
}
