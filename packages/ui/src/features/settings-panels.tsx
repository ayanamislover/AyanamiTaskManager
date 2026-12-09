import { CheckCircleIcon as CheckCircle } from "@phosphor-icons/react/dist/icons/CheckCircle";
import { moveRovingFocus } from "../components/keyboard-interactions.js";
import type { NotificationMode, UpdateStatus } from "../contracts.js";
import { useT, type I18n } from "../i18n/index.js";

const NOTIFICATION_MODES = [
  "ALL",
  "CRITICAL",
  "OFF",
] as const satisfies readonly NotificationMode[];

export function NotificationPolicy({
  value,
  onChange,
}: {
  value: NotificationMode;
  onChange: (value: NotificationMode) => void;
}) {
  const t = useT().settings.notification;
  return (
    <div className="atm-notification-policy">
      <div className="atm-row-title">{t.title}</div>
      <div className="atm-notification-options" role="radiogroup" aria-label={t.groupAria}>
        {NOTIFICATION_MODES.map((mode, index) => {
          const selected = value === mode;
          const { label, description } = t.modes[mode];
          return (
            <button
              className="atm-notification-option"
              data-selected={selected ? "true" : "false"}
              type="button"
              role="radio"
              aria-checked={selected}
              tabIndex={selected ? 0 : -1}
              onClick={() => onChange(mode)}
              onKeyDown={(event) =>
                moveRovingFocus(event, {
                  selector: '[role="radio"]',
                  index,
                  count: NOTIFICATION_MODES.length,
                  vertical: true,
                  onMove: (next) => onChange(NOTIFICATION_MODES[next]!),
                })
              }
              key={mode}
            >
              <span className="atm-notification-radio" aria-hidden="true">
                {selected ? <CheckCircle size={17} weight="fill" /> : null}
              </span>
              <span>
                <strong>{label}</strong>
                <small>{description}</small>
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}

/**
 * 更新状态的一行说明与建议（ADR-018 第 4 节：界面按 `code` 取文字）。
 * 中文照旧显示宿主写下的说明（带版本号与具体原因）；宿主没给说明（拿码顶替）时才按码取目录。
 * 英文一律按码取目录；认不出的码给出码本身。失败时宿主写下的说明里有具体原因（哈希不符、
 * 下载出错的原话），英文界面把它作为 `diagnostic` 交给调用方放进 `data-diagnostic` 详情区，不翻译。
 */
export function updateStatusText(
  status: Pick<UpdateStatus, "code" | "message" | "action" | "version"> &
    Partial<Pick<UpdateStatus, "outcome">>,
  i18n: I18n,
): { message: string; action: string; diagnostic?: string } {
  const texts = i18n.t.settings.update;
  const message = (
    texts.messages as Record<string, ((version: string | null) => string) | undefined>
  )[status.code];
  const action = (texts.actions as Record<string, string | undefined>)[status.code];
  const byCode = {
    message: message ? message(status.version ?? null) : texts.unknown(status.code),
    action: action ?? texts.unknownAction,
  };
  if (i18n.lang !== "zh-CN") {
    const hostSaid = status.message?.trim();
    return status.outcome === "ERROR" && hostSaid && hostSaid !== status.code
      ? { ...byCode, diagnostic: hostSaid }
      : byCode;
  }
  return {
    message: status.message && status.message !== status.code ? status.message : byCode.message,
    action: status.action || byCode.action,
  };
}
