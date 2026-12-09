import { useCallback, useEffect, useRef, useState } from "react";
import type { AyanamiClient } from "@ayanami-task/client";
import { XIcon as X } from "@phosphor-icons/react/dist/icons/X";
import { LoadingRows } from "../components/async-state.js";
import type { PresenceRootProps } from "../components/presence.js";
import { QrCode } from "../components/qr-code.js";
import type { DesktopBridge, Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import {
  copyToClipboard,
  formatCountdown,
  PAIRING_VISIBLE_MS,
  problemText,
} from "./mobile-sync-support.js";

type PairingState =
  | { phase: "loading" }
  | { phase: "shown"; code: string; shownAt: number }
  | { phase: "hidden" }
  // 存原始错误，渲染时经 errorText 出文字（ADR-018 第 1、4 节：保留码，不提前转成句子）。
  | { phase: "error"; error: unknown };

/**
 * 「添加手机」对话框：二维码 + 可复制的配对码。
 *
 * 配对码里有中继 token 和空间密钥，所以只放在这个组件自己的 state 里：
 * 不进 react-query 缓存、不写日志；2 分钟后或对话框关掉就丢掉。
 */
export function PairingDialog({
  client,
  desktop,
  notify,
  close,
  ...presenceRootProps
}: {
  client: AyanamiClient;
  desktop?: DesktopBridge;
  notify: Notify;
  close: () => void;
} & PresenceRootProps) {
  const i18n = useI18n();
  const t = i18n.t.mobileSync.pairing;
  const closing = presenceRootProps["data-presence"] === "closing";
  const dialogRef = useDialogAccessibility(close, !closing);
  const [state, setState] = useState<PairingState>({ phase: "loading" });
  const [now, setNow] = useState(() => Date.now());
  const request = useRef(0);

  const generate = useCallback(() => {
    const id = ++request.current;
    setState({ phase: "loading" });
    client.createSyncPairing().then(
      (pairing) => {
        if (request.current !== id) return;
        const shownAt = Date.now();
        setNow(shownAt);
        setState({ phase: "shown", code: pairing.pairingCode, shownAt });
      },
      (error: unknown) => {
        if (request.current !== id) return;
        setState({ phase: "error", error });
      },
    );
  }, [client]);

  // 打开时生成一次。StrictMode 开发模式会把 effect 跑两遍，靠 ref 挡住第二次，
  // 免得还没有空间时连发两个 POST /sync/pairing。
  const started = useRef(false);
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    generate();
  }, [generate]);

  const shownAt = state.phase === "shown" ? state.shownAt : null;
  useEffect(() => {
    if (shownAt === null) return;
    const timer = window.setInterval(() => {
      const current = Date.now();
      if (current - shownAt >= PAIRING_VISIBLE_MS) setState({ phase: "hidden" });
      else setNow(current);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [shownAt]);

  // 换视图时原来有焦点的按钮可能被撤掉（例如 2 分钟到了「复制配对码」消失），
  // 焦点不能掉回 body：落到新视图的第一个按钮上。
  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog || closing || dialog.contains(document.activeElement)) return;
    dialog.querySelector<HTMLElement>(".atm-modal-body button")?.focus();
  }, [state.phase, closing, dialogRef]);

  const copy = async (code: string) => {
    try {
      await copyToClipboard(desktop, code);
      notify(t.copied);
    } catch (error) {
      notify(i18n.t.mobileSync.copyFailed(i18n.errorText(error)));
    }
  };

  return (
    <div {...presenceRootProps} className="atm-modal-backdrop">
      <section
        ref={dialogRef}
        className="atm-modal atm-pairing-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="sync-pairing-title"
        tabIndex={-1}
      >
        <header className="atm-modal-head">
          <h2 id="sync-pairing-title">{t.title}</h2>
          <button
            className="atm-button atm-icon-button"
            onClick={close}
            aria-label={i18n.t.common.close}
          >
            <X size={17} />
          </button>
        </header>
        <div className="atm-modal-body">
          {state.phase === "loading" ? (
            <LoadingRows count={2} />
          ) : state.phase === "error" ? (
            <div className="atm-form">
              <div className="atm-inline-error" role="alert">
                {t.failed(problemText(state.error, i18n) ?? i18n.t.common.unknown)}
              </div>
              <div className="atm-actions">
                <button className="atm-button" type="button" onClick={generate}>
                  {i18n.t.common.retry}
                </button>
              </div>
            </div>
          ) : state.phase === "hidden" ? (
            <div className="atm-pairing-hidden">
              <strong>{t.hidden}</strong>
              <span className="atm-row-sub">{t.hiddenHint}</span>
              <button className="atm-button" type="button" onClick={generate}>
                {t.showAgain}
              </button>
            </div>
          ) : (
            <div className="atm-pairing">
              <div className="atm-qr-tile">
                <QrCode text={state.code} label={t.qrLabel} />
              </div>
              <div className="atm-pairing-side">
                <ol className="atm-pairing-steps">
                  <li>{t.stepOpen}</li>
                  <li>{t.stepScan}</li>
                </ol>
                <div className="atm-pairing-code" role="group" aria-label={t.codeAria}>
                  <code>{state.code}</code>
                </div>
                <div className="atm-pairing-meta">
                  <button
                    className="atm-button"
                    type="button"
                    data-dialog-autofocus
                    onClick={() => void copy(state.code)}
                  >
                    {t.copy}
                  </button>
                  <span className="atm-row-sub">
                    {t.countdown(formatCountdown(PAIRING_VISIBLE_MS - (now - state.shownAt)))}
                  </span>
                </div>
                <p className="atm-sync-note" data-tone="warning">
                  {t.secretWarning}
                </p>
              </div>
            </div>
          )}
        </div>
        <footer className="atm-modal-foot">
          <button className="atm-button" type="button" onClick={close}>
            {t.done}
          </button>
        </footer>
      </section>
    </div>
  );
}
