import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { XIcon as X } from "@phosphor-icons/react/dist/icons/X";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { useT } from "../i18n/index.js";
import { DayPicker, addDays, localToday } from "./day-picker.js";
import { Presence, type PresenceRootProps } from "./presence.js";

/**
 * 应用内的确认框与输入框，替代 window.confirm / window.prompt。
 *
 * 原生弹窗由系统绘制，和界面风格完全脱节；更要紧的是 Electron 根本不实现
 * window.prompt——调用直接抛 "prompt() is not supported."，所以凡是靠它取输入的按钮，
 * 在桌面端点了都没有任何反应，只有浏览器预览里是好的。
 */
export type ConfirmOptions = {
  title: string;
  message: string;
  confirmLabel: string;
  /** 破坏性操作默认把焦点放在「取消」上，回车不会误触。 */
  tone?: "danger" | "primary";
};

export type PromptOptions = {
  title: string;
  label: string;
  confirmLabel: string;
  placeholder?: string;
  /** 打开时已经填好的内容（改名）。 */
  initial?: string;
  multiline?: boolean;
  /** 可以不填：空着确认时返回空串。 */
  optional?: boolean;
  maxLength?: number;
  /** 对必须输入确认词的不可撤销操作使用现有危险按钮样式。 */
  tone?: "danger" | "primary";
  /** 确认词要原样交给服务端核对：返回用户输入的原文，首尾空白也不去掉（空白只用于判空）。 */
  verbatim?: boolean;
};

export type DayOptions = {
  title: string;
  /** 按钮上直接写出选了哪天；还没选时是 null。 */
  confirmLabel: (day: string | null) => string;
};

export type Dialogs = {
  confirm: (options: ConfirmOptions) => Promise<boolean>;
  /** 取消返回 null；确认时返回去掉首尾空白后的非空文本（`verbatim` 时返回原文，`optional` 时可以是空串）。 */
  prompt: (options: PromptOptions) => Promise<string | null>;
  /** 选一个今天之后的日子（`YYYY-MM-DD`），也可以不选；取消返回 null。 */
  day: (options: DayOptions) => Promise<{ day: string | null } | null>;
  /** 问的那件事已经不在眼前了（抽屉换了任务）：收起还开着的框，按取消结算。 */
  dismiss: () => void;
};

type DialogRequest =
  | ({ kind: "confirm"; id: number; resolve: (value: boolean) => void } & ConfirmOptions)
  | ({ kind: "prompt"; id: number; resolve: (value: string | null) => void } & PromptOptions)
  | ({ kind: "day"; id: number; resolve: (value: Picked | null) => void } & DayOptions);

type Picked = { day: string | null };
type Answer = boolean | string | Picked | null;

/** 输入框确认时交出去的值：全是空白算没填（null）；`verbatim` 交原文，否则交去掉首尾空白的文本。 */
export function promptValue(value: string, verbatim?: boolean): string | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  return verbatim ? value : trimmed;
}

const missingProvider = () => Promise.reject(new Error("ATM_DIALOG_PROVIDER_MISSING"));

// 渲染期拿不到 Provider 不报错（静态渲染的组件测试不挂 Provider），真正调用时才失败，
// 不会悄悄当成「用户取消」吞掉。
const DialogContext = createContext<Dialogs>({
  confirm: missingProvider,
  prompt: missingProvider,
  day: missingProvider,
  dismiss: () => undefined,
});

export function useDialogs(): Dialogs {
  return useContext(DialogContext);
}

export function DialogProvider({ children }: { children: ReactNode }) {
  const [request, setRequest] = useState<DialogRequest | null>(null);
  const nextId = useRef(0);
  const pending = useRef<DialogRequest | null>(null);

  const settle = useCallback((value: Answer) => {
    const current = pending.current;
    if (!current) return;
    pending.current = null;
    setRequest(null);
    if (current.kind === "confirm") current.resolve(value === true);
    else if (current.kind === "day") current.resolve(typeof value === "object" ? value : null);
    else current.resolve(typeof value === "string" ? value : null);
  }, []);

  const open = useCallback(
    (next: DialogRequest) => {
      // 同一时刻只有一个请求；新请求顶掉旧请求时，旧的按取消结算，调用方不会永远挂起。
      if (pending.current) settle(pending.current.kind === "confirm" ? false : null);
      pending.current = next;
      setRequest(next);
    },
    [settle],
  );

  const dialogs = useMemo<Dialogs>(
    () => ({
      confirm: (options) =>
        new Promise<boolean>((resolve) =>
          open({ ...options, kind: "confirm", id: ++nextId.current, resolve }),
        ),
      prompt: (options) =>
        new Promise<string | null>((resolve) =>
          open({ ...options, kind: "prompt", id: ++nextId.current, resolve }),
        ),
      day: (options) =>
        new Promise<Picked | null>((resolve) =>
          open({ ...options, kind: "day", id: ++nextId.current, resolve }),
        ),
      dismiss: () => settle(null),
    }),
    [open, settle],
  );

  return (
    <DialogContext.Provider value={dialogs}>
      {children}
      <Presence present={Boolean(request)} inertWhenClosing>
        {request ? <RequestDialog key={request.id} request={request} settle={settle} /> : null}
      </Presence>
    </DialogContext.Provider>
  );
}

function RequestDialog({
  request,
  settle,
  ...presenceRootProps
}: {
  request: DialogRequest;
  settle: (value: Answer) => void;
} & PresenceRootProps) {
  const t = useT();
  const closing = presenceRootProps["data-presence"] === "closing";
  const cancel = () => settle(request.kind === "confirm" ? false : null);
  const dialogRef = useDialogAccessibility(cancel, !closing);
  const [value, setValue] = useState(request.kind === "prompt" ? (request.initial ?? "") : "");
  const [day, setDay] = useState<string | null>(null);
  const trimmed = value.trim();
  const titleId = `atm-dialog-title-${request.id}`;
  const bodyId = `atm-dialog-body-${request.id}`;
  const danger = request.kind !== "day" && request.tone === "danger";
  const submit = () => {
    if (request.kind === "confirm") settle(true);
    else if (request.kind === "day") settle({ day });
    else {
      const result = promptValue(value, request.verbatim) ?? (request.optional ? "" : null);
      if (result !== null) settle(result);
    }
  };

  return (
    <div {...presenceRootProps} className="atm-modal-backdrop atm-dialog-layer">
      <section
        ref={dialogRef}
        className="atm-modal atm-dialog"
        role={request.kind === "confirm" ? "alertdialog" : "dialog"}
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={request.kind === "confirm" ? bodyId : undefined}
        tabIndex={-1}
      >
        <form
          className="atm-dialog-form"
          onSubmit={(event) => {
            event.preventDefault();
            submit();
          }}
        >
          <header className="atm-modal-head">
            <h2 id={titleId}>{request.title}</h2>
            <button
              className="atm-button atm-icon-button"
              type="button"
              onClick={cancel}
              aria-label={t.common.close}
            >
              <X size={17} />
            </button>
          </header>
          <div className="atm-modal-body atm-form">
            {request.kind === "confirm" ? (
              <p id={bodyId} className="atm-dialog-message">
                {request.message}
              </p>
            ) : request.kind === "day" ? (
              <DayPicker value={day} min={addDays(localToday(), 1)} onChange={setDay} />
            ) : (
              <div className="atm-field">
                <label htmlFor={bodyId}>{request.label}</label>
                {request.multiline ? (
                  <textarea
                    id={bodyId}
                    data-dialog-autofocus
                    value={value}
                    maxLength={request.maxLength}
                    placeholder={request.placeholder}
                    onChange={(event) => setValue(event.target.value)}
                    onKeyDown={(event) => {
                      // 多行输入里回车是换行，Ctrl/⌘ + 回车才提交。
                      if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
                        event.preventDefault();
                        submit();
                      }
                    }}
                  />
                ) : (
                  <input
                    id={bodyId}
                    data-dialog-autofocus
                    value={value}
                    maxLength={request.maxLength}
                    placeholder={request.placeholder}
                    onChange={(event) => setValue(event.target.value)}
                  />
                )}
              </div>
            )}
          </div>
          <footer className="atm-modal-foot">
            <button
              className="atm-button"
              type="button"
              onClick={cancel}
              {...(danger && request.kind === "confirm" ? { "data-dialog-autofocus": true } : {})}
            >
              {t.common.cancel}
            </button>
            <button
              className={`atm-button ${danger ? "danger" : "primary"}`}
              type="submit"
              disabled={request.kind === "prompt" && !request.optional && !trimmed}
              {...(request.kind !== "prompt" && !danger ? { "data-dialog-autofocus": true } : {})}
            >
              {request.kind === "day" ? request.confirmLabel(day) : request.confirmLabel}
            </button>
          </footer>
        </form>
      </section>
    </div>
  );
}
