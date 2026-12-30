import { useId, useRef, useState, type FormEvent, type ReactNode } from "react";
import type { DeskStatus } from "@ayanami-task/client";
import { CaretRightIcon as CaretRight } from "@phosphor-icons/react/dist/icons/CaretRight";
import { errorInfo, useI18n } from "../i18n/index.js";
import { InfoTip } from "./vault-parts.js";

/** Windows：填 Mac 上显示的地址和码。自建中继收在下面。 */
export function DeskConnectForm({
  pending,
  error,
  alert,
  onConnect,
  children,
}: {
  pending: string | null;
  /** 最近一次操作的错误：地址或码不对时标出是哪一格。 */
  error: unknown;
  alert: ReactNode;
  onConnect: (address: string, code: string) => void;
  /** 自建中继。 */
  children: ReactNode;
}) {
  const { t: all } = useI18n();
  const t = all.deskSync;
  const [address, setAddress] = useState("");
  const [code, setCode] = useState("");
  const [missing, setMissing] = useState(false);
  const addressField = useRef<HTMLInputElement>(null);
  const codeField = useRef<HTMLInputElement>(null);
  const missingId = useId();
  const wrong = errorInfo(error).code ?? "";
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!address.trim() || !code.trim()) {
      setMissing(true);
      (address.trim() ? codeField : addressField).current?.focus();
      return;
    }
    onConnect(address.trim(), code.trim());
  };
  const field = (value: string, set: (value: string) => void, codes: string) => ({
    autoComplete: "off",
    autoCorrect: "off",
    autoCapitalize: "none",
    spellCheck: false,
    value,
    "aria-invalid": (missing && !value.trim()) || wrong.startsWith(codes) ? true : undefined,
    "aria-describedby": missing && !value.trim() ? missingId : undefined,
    onChange: (event: { target: { value: string } }) => {
      set(event.target.value);
      setMissing(false);
    },
  });
  return (
    <>
      <form className="atm-form" noValidate aria-labelledby="desk-connect-title" onSubmit={submit}>
        <div className="atm-sync-subhead atm-desk-subhead">
          <h3 id="desk-connect-title">{t.connect.title}</h3>
          <InfoTip text={t.connect.tip} />
        </div>
        <div className="atm-sync-fields atm-desk-connect-fields">
          <div className="atm-field">
            <label htmlFor="desk-address">{t.connect.address}</label>
            <input
              ref={addressField}
              id="desk-address"
              placeholder={t.connect.addressPlaceholder}
              {...field(address, setAddress, "DESK_ADDRESS")}
            />
          </div>
          <div className="atm-field">
            <label htmlFor="desk-code">{t.connect.code}</label>
            <input
              ref={codeField}
              id="desk-code"
              placeholder={t.connect.codePlaceholder}
              {...field(code, setCode, "DESK_CODE")}
            />
          </div>
        </div>
        {missing ? (
          <div className="atm-inline-error" role="alert" id={missingId}>
            {t.connect.missing}
          </div>
        ) : (
          alert
        )}
        <div className="atm-sync-form-actions">
          <button className="atm-button primary" type="submit" disabled={pending !== null}>
            {pending === "connect" ? t.actions.connecting : t.actions.connect}
          </button>
        </div>
      </form>
      <details className="atm-drawer-more atm-desk-relay">
        <summary>
          <CaretRight size={13} weight="bold" aria-hidden="true" />
          <span>{t.setup.summary}</span>
        </summary>
        {children}
      </details>
    </>
  );
}

/** Mac：让另一台连过来。 */
export function DeskHostStart({ pending, onHost }: { pending: string | null; onHost: () => void }) {
  const t = useI18n().t.deskSync;
  return (
    <div className="atm-desk-start">
      <span className="atm-desk-notice-copy">
        {t.host.intro}
        <InfoTip text={t.host.tip} />
      </span>
      <button
        className="atm-button primary"
        type="button"
        disabled={pending !== null}
        onClick={onHost}
      >
        {pending === "host" ? t.actions.hosting : t.actions.host}
      </button>
    </div>
  );
}

/** 要抄到另一台的地址与码。码只从 `hostDesk` 的应答来，由面板拿着；还没拿到时先只有地址。 */
export function DeskHostCode({
  addresses,
  code,
  onCopy,
}: {
  addresses: readonly string[];
  code: string | null;
  onCopy: (text: string, done: string) => void;
}) {
  const { t: all } = useI18n();
  const t = all.deskSync.host;
  // 电脑名在前：换了 IP 也不用改。那台认不出名字时才用后面的。
  const [address, ...others] = addresses;
  const line = (label: string, value: string, copy: string, done: string) => (
    <div>
      <h3>{label}</h3>
      <div className="atm-desk-host-line">
        <code>{value}</code>
        <button
          className="atm-button"
          type="button"
          aria-label={copy}
          onClick={() => onCopy(value, done)}
        >
          {t.copy}
        </button>
      </div>
      {value === address && others.length ? (
        <p className="atm-row-sub">{t.otherAddresses(others.join(all.deskSync.nameSeparator))}</p>
      ) : null}
    </div>
  );
  return (
    <div className="atm-desk-host">
      {address ? line(t.address, address, t.copyAddress, t.copiedAddress) : null}
      {code ? line(t.code, code, t.copyCode, t.copiedCode) : null}
    </div>
  );
}

/** 自建中继：一台开启、另一台用配对码加入。 */
export function DeskRelaySetup({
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
  const busy = pending !== null;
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
      <div className="atm-form atm-desk-setup">
        <div className="atm-sync-subhead">
          <h3>{t.setup.enableTitle}</h3>
          <InfoTip text={t.setup.enableTip} />
        </div>
        {status.relayReady ? null : (
          <p className="atm-sync-note" data-tone="info">
            {t.setup.relayMissing}
          </p>
        )}
        <div className="atm-sync-form-actions">
          <button
            className="atm-button"
            type="button"
            disabled={busy || !status.relayReady}
            onClick={onEnable}
          >
            {pending === "enable" ? t.actions.enabling : t.actions.enable}
          </button>
        </div>
      </div>
      <form
        className="atm-form atm-desk-setup"
        noValidate
        aria-labelledby="desk-join-title"
        onSubmit={submit}
      >
        <div className="atm-sync-subhead">
          <h3 id="desk-join-title">{t.setup.joinTitle}</h3>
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
