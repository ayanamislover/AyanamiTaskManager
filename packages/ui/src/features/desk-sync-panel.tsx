import { useCallback, useEffect, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient, DeskSkipped, DeskStatus } from "@ayanami-task/client";
import { useDialogs } from "../components/atm-dialogs.js";
import { LoadingRows, MutationErrorAlert, SectionLoadError } from "../components/async-state.js";
import type { DesktopBridge, Notify } from "../contracts.js";
import { errorInfo, useI18n } from "../i18n/index.js";
import { isMac } from "../hooks/platform.js";
import { DeskEnabledView, DeskNotice, PairingCode, type ShownCode } from "./desk-sync-enabled.js";
import { DeskConnectForm, DeskHostCode, DeskHostStart, DeskRelaySetup } from "./desk-sync-setup.js";
import {
  DESK_STATUS_QUERY_KEY,
  DESK_STATUS_REFRESH_MS,
  deskLamp,
  deskSkipped,
} from "./desk-sync-support.js";
import { copyToClipboard, featureUnavailable } from "./mobile-sync-support.js";

/** 一个按钮的操作：在跑的是哪一个、最近一次失败的是哪一个。不用 useMutation：有几个应答里有码。 */
function useActions() {
  const [pending, setPending] = useState<string | null>(null);
  const [failure, setFailure] = useState<{ name: string; error: unknown } | null>(null);
  const run = async (name: string, act: () => Promise<void>) => {
    setPending(name);
    setFailure(null);
    try {
      await act();
    } catch (error) {
      setFailure({ name, error });
    } finally {
      setPending(null);
    }
  };
  const forget = useCallback(() => setFailure(null), []);
  return { pending, failure, run, forget };
}

/**
 * 设置页「多台电脑」：同一个人在自己的两台电脑之间接力（ADR-019 WI-11 最小，ADR-021）。
 * 没开启时，Mac 当主机等人连、Windows 按地址和码连过去（自建中继收在下面）；开启后是另一台叫什么、在不在、
 * 修改到了没有。补充说明都在 info 图标的悬停提示里。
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
  const { pending, failure, run, forget } = useActions();
  const [shown, setShown] = useState<ShownCode | null>(null);
  /** 主机的 20 位码，同样只在这里。 */
  const [hostCode, setHostCode] = useState<string | null>(null);
  const [skipped, setSkipped] = useState<DeskSkipped[] | null>(null);
  const refresh = () => queryClient.invalidateQueries({ queryKey: DESK_STATUS_QUERY_KEY });
  const show = (code: string) => setShown({ code, shownAt: Date.now() });
  const hide = useCallback(() => setShown(null), []);

  const data = status.data;
  const waiting = Boolean(data?.hosting && !data.enabled);
  const host = () =>
    run("host", async () => {
      setHostCode((await client.hostDesk()).code);
      await refresh();
    });
  // 已经在等了（重新打开设置页、ATM 重启过）：把同一份码取回来。等到了就收起。
  useEffect(() => {
    if (waiting) void host();
    else setHostCode(null);
  }, [waiting]);

  // 同步恢复正常了：之前那句报错已经过时。
  const synced = data?.last?.ok === true;
  useEffect(() => {
    if (synced) forget();
  }, [synced, forget]);

  const connect = (address: string, code: string) =>
    run("connect", async () => {
      const connected = await client.connectDesk(address, code);
      setSkipped(connected.skipped.length ? connected.skipped : null);
      await refresh();
      notify(t.notify.connected);
    });
  const changeAddress = async () => {
    const address = await dialogs.prompt({
      title: t.editAddress.title,
      label: t.editAddress.label,
      initial: data?.address ?? "",
      confirmLabel: t.editAddress.confirm,
    });
    if (address === null) return;
    await run("address", async () => {
      await client.setDeskAddress(address);
      await refresh();
      notify(t.notify.addressChanged);
    });
  };
  const enable = () =>
    run("enable", async () => {
      const on = await client.enableDesk();
      show(on.pairingCode);
      await refresh();
      notify(t.notify.enabled);
    });
  const join = (code: string) =>
    run("join", async () => {
      const joined = await client.joinDesk(code);
      setSkipped(joined.skipped.length ? joined.skipped : null);
      await refresh();
      notify(t.notify.joined);
    });
  const pairing = () =>
    run("pairing", async () => show((await client.createDeskPairing()).pairingCode));
  const syncNow = () =>
    run("sync", async () => {
      const failed = await client.syncDeskNow().then(
        () => null,
        (error: unknown) => ({ error }),
      );
      await refresh();
      if (!failed) return notify(t.notify.synced);
      // 这一轮没成的原因状态里已经说了（对方不在时是灯和那句话），不再报一遍。
      const last = queryClient.getQueryData<DeskStatus>(DESK_STATUS_QUERY_KEY)?.last;
      if (last?.ok === false && last.code === errorInfo(failed.error).code) return;
      throw failed.error;
    });
  const resume = () =>
    run("resume", async () => {
      await client.resumeDesk();
      await refresh();
      notify(t.notify.resumed);
    });
  const leave = async () => {
    const texts = waiting ? t.confirmStop : t.confirmLeave;
    const confirmed = await dialogs.confirm({
      title: texts.title,
      message: data?.hosting && !waiting ? t.confirmLeave.hostMessage : texts.message,
      confirmLabel: texts.confirm,
      tone: "danger",
    });
    if (!confirmed) return;
    await run("leave", async () => {
      await client.leaveDesk();
      setShown(null);
      setHostCode(null);
      setSkipped(null);
      await refresh();
      notify(waiting ? t.notify.stopped : t.notify.left);
    });
  };
  const copy = async (text: string, done: string) => {
    try {
      await copyToClipboard(desktop, text);
      notify(done);
    } catch (error) {
      notify(t.copyFailed(i18n.errorText(error)));
    }
  };

  // 没读到新的：手上这份是旧的，不能照它说「正常」「可以关掉这台电脑」。
  const stale = status.isError;
  const lamp = data && !stale ? deskLamp(data, i18n) : null;
  const errorAlert = <MutationErrorAlert error={failure?.error} />;
  const inRelay = failure?.name === "enable" || failure?.name === "join";
  const hostDetails = data ? (
    <DeskHostCode
      addresses={data.addresses}
      code={hostCode}
      onCopy={(text, done) => void copy(text, done)}
    />
  ) : null;
  const leaveButton = (label: string) => (
    <button
      className="atm-button danger"
      type="button"
      disabled={pending !== null}
      onClick={() => void leave()}
    >
      {label}
    </button>
  );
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
        {data?.problem?.code === "DESK_CREDENTIALS_MISSING" ? (
          <div className="atm-form">
            <DeskNotice text={t.credentialsMissing} tip={t.credentialsMissingTip} tone="danger">
              {leaveButton(t.actions.leave)}
            </DeskNotice>
            {errorAlert}
          </div>
        ) : data ? (
          <div className="atm-form">
            {data.paused ? (
              <DeskNotice text={t.paused} tip={t.pausedTip} tone="warning">
                <button
                  className="atm-button"
                  type="button"
                  disabled={pending !== null}
                  onClick={() => void resume()}
                >
                  {pending === "resume" ? t.actions.resuming : t.actions.resume}
                </button>
              </DeskNotice>
            ) : null}
            {data.problem ? (
              <DeskNotice text={i18n.errorText(data.problem)} tone="warning" />
            ) : null}
            {data.enabled ? (
              <>
                <DeskEnabledView
                  status={data}
                  stale={stale}
                  pending={pending}
                  skipped={deskSkipped(data, skipped)}
                  code={
                    shown ? (
                      <PairingCode
                        shown={shown}
                        busy={pending !== null}
                        onCopy={(code) => void copy(code, t.pairing.copied)}
                        onRegenerate={() => void pairing()}
                        onHide={hide}
                      />
                    ) : hostCode ? (
                      hostDetails
                    ) : null
                  }
                  hostCodeShown={hostCode !== null}
                  onHostCode={() => (hostCode ? setHostCode(null) : void host())}
                  onPairing={() => void pairing()}
                  onAddress={() => void changeAddress()}
                  onSync={() => void syncNow()}
                  onLeave={() => void leave()}
                />
                {errorAlert}
              </>
            ) : waiting ? (
              <>
                <DeskNotice text={t.host.fill} tone="info" />
                {hostDetails}
                {errorAlert}
                <div className="atm-sync-form-actions">{leaveButton(t.actions.stop)}</div>
              </>
            ) : isMac() ? (
              <>
                <DeskHostStart pending={pending} onHost={() => void host()} />
                {errorAlert}
              </>
            ) : (
              <DeskConnectForm
                pending={pending}
                error={failure?.error}
                alert={inRelay ? null : errorAlert}
                onConnect={(address, code) => void connect(address, code)}
              >
                <DeskRelaySetup
                  status={data}
                  pending={pending}
                  onEnable={() => void enable()}
                  onJoin={(code) => void join(code)}
                />
                {inRelay ? errorAlert : null}
              </DeskConnectForm>
            )}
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
