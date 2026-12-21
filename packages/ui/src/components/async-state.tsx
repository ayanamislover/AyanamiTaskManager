import type { CSSProperties, ReactNode } from "react";
import { errorInfo } from "../i18n/error-info.js";
import { useI18n, useT } from "../i18n/index.js";

export function LoadingRows({ count = 4 }: { count?: number }) {
  return (
    <div className="atm-panel-body" style={{ display: "grid", gap: 9 }}>
      {Array.from({ length: count }, (_, index) => (
        <div className="atm-skeleton" key={index} />
      ))}
    </div>
  );
}

export function Empty({
  title,
  text,
  action,
}: {
  title: string;
  text: string;
  action?: ReactNode;
}) {
  return (
    <div className="atm-empty">
      <div>
        <strong>{title}</strong>
        <div>{text}</div>
        {action ? <div style={{ marginTop: 16 }}>{action}</div> : null}
      </div>
    </div>
  );
}

/**
 * 过滤后一条都没有、但还不能下「没有」的结论时用：还有来源在读、有剩页没读，或者读失败了。
 * 首屏等满时限先换上、重试某个来源、或分页读到一半失败时会进这里；
 * 只有全部完整读完，才轮到确定性的空态。scope 说的是「还没读完的是什么」。
 */
export function IncompleteEmpty({
  loading,
  error = false,
  found,
  scope,
}: {
  loading: boolean;
  error?: boolean;
  found: string;
  scope?: string;
}) {
  const t = useT();
  return (
    <Empty
      title={t.common.incomplete.title(loading, scope ?? t.common.scopeProjects)}
      text={t.common.incomplete.text(found, error, loading)}
    />
  );
}

/** 页面里某一块读失败时的行内提示：说清楚是哪一块，给出重试，不拿空态顶替。 */
export function SectionLoadError({ message, onRetry }: { message: string; onRetry: () => void }) {
  const t = useT();
  return (
    <div className="atm-inline-error" role="alert">
      {message}
      <button className="atm-button" style={{ marginLeft: 8 }} onClick={onRetry}>
        {t.common.retry}
      </button>
    </div>
  );
}

/**
 * 读失败的整块提示。`error` 是捕获到的错误，按码经 `errorText` 渲染；
 * 已经从目录取好的文字走 `message`（`errorText` 对没有码的字符串在英文下只给兜底，
 * 把本地化好的句子当 `error` 传进来会丢内容）。两者都给时 `message` 优先。
 */
export function ErrorState({
  error,
  message,
  title,
}: {
  error?: unknown;
  message?: ReactNode;
  title?: ReactNode;
}) {
  const i18n = useI18n();
  // 中文的原话本身就是技术说明；英文只给一句白话，技术细节进诊断区（不翻译、不参与漏翻检查）。
  const diagnostic =
    message === undefined && i18n.lang !== "zh-CN" ? pagingDiagnostic(error) : null;
  return (
    <div className="atm-error">
      <div>
        <strong>{title ?? i18n.t.common.loadFailed}</strong>
        <div>{message ?? i18n.errorText(error)}</div>
        {diagnostic ? (
          <code className="atm-row-sub" data-diagnostic="">
            {diagnostic}
          </code>
        ) : null}
      </div>
    </div>
  );
}

/** 界面与客户端自己判出的分页错误（`INVALID_RESPONSE` 的分页子码）：子码加上 details 里的计数与续读位置。 */
const PAGING_REASONS = new Set([
  "DRAIN_LIMIT_REACHED",
  "INVALID_PAGE",
  "MISSING_NEXT_CURSOR",
  "REPEATED_CURSOR",
  "INVALID_DRAIN_LIMIT",
]);

export function pagingDiagnostic(error: unknown): string | null {
  const info = errorInfo(error);
  const reason = info.details?.reason;
  if (info.code !== "INVALID_RESPONSE" || typeof reason !== "string" || !PAGING_REASONS.has(reason))
    return null;
  const facts = Object.entries(info.details ?? {})
    .filter(([key, value]) => key !== "reason" && ["string", "number"].includes(typeof value))
    .map(([key, value]) => `${key}=${String(value)}`);
  return [reason, ...facts].join(" · ");
}

/**
 * 项目列表读失败时，依赖它的页面（项目页、活动任务、阻塞、Agent）显示这个，
 * 不把空列表当成「没有项目」「没有活动任务」。
 */
export function ProjectsUnavailable({ error, onRetry }: { error: unknown; onRetry: () => void }) {
  const t = useT();
  return (
    <>
      <SectionLoadError message={t.common.projectsUnavailable} onRetry={onRetry} />
      <ErrorState error={error} />
    </>
  );
}

/** 服务端确认这次写入已经生效（例如永久删除已提交、只是文件清理待重试）。 */
export function isCommittedError(error: unknown): boolean {
  const details = (error as { details?: { committed?: unknown } | null } | null)?.details;
  return details?.committed === true;
}

/** 已生效的写入错误交给外层通知，不再留在面板的错误条里。 */
export function uncommittedError<E>(error: E | null): E | null {
  return isCommittedError(error) ? null : error;
}

export function MutationErrorAlert({
  error,
  errors,
  prefix = "",
  className = "",
  style,
}: {
  error?: unknown;
  errors?: readonly unknown[];
  prefix?: string;
  className?: string;
  style?: CSSProperties;
}) {
  const i18n = useI18n();
  const current =
    error ?? errors?.find((candidate) => candidate !== null && candidate !== undefined);
  if (current === null || current === undefined) return null;
  const rawMessage = i18n.errorText(current);
  const message = rawMessage.length > 500 ? `${rawMessage.slice(0, 499)}…` : rawMessage;
  return (
    <div
      className={`atm-inline-error${className ? ` ${className}` : ""}`}
      role="alert"
      style={style}
    >
      {prefix}
      {message}
    </div>
  );
}

export function CursorLoadStatus({
  loadedCount,
  matchedCount,
  hasMore,
  loading,
  error,
  onRetry,
}: {
  loadedCount: number;
  /**
   * 页面只展示加载结果里的一部分（比如只看进行中）时传这个：状态行要数「显示了几项」，
   * 不能数「扫过几项」，否则表里 4 行、上面却写着已加载 56 项。
   */
  matchedCount?: number;
  hasMore: boolean;
  loading?: boolean;
  error?: unknown;
  onRetry?: () => void;
}) {
  const t = useT();
  if (matchedCount !== undefined) {
    return (
      <MatchedLoadStatus
        matchedCount={matchedCount}
        hasMore={hasMore}
        {...(loading === undefined ? {} : { loading })}
        error={error}
        {...(onRetry ? { onRetry } : {})}
      />
    );
  }
  if (error) {
    return (
      <div className="atm-inline-error" role="alert">
        {t.common.cursor.loadedFailed(loadedCount)}
        {onRetry ? (
          <button className="atm-button" style={{ marginLeft: 8 }} onClick={onRetry}>
            {t.common.retry}
          </button>
        ) : null}
      </div>
    );
  }
  return (
    <div className="atm-row-sub atm-cursor-load-status" role="status" aria-live="polite">
      {loading
        ? t.common.cursor.loadedLoading(loadedCount)
        : hasMore
          ? t.common.cursor.loadedMore(loadedCount)
          : t.common.cursor.loadedAll(loadedCount)}
    </div>
  );
}

function MatchedLoadStatus({
  matchedCount,
  hasMore,
  loading,
  error,
  onRetry,
}: {
  matchedCount: number;
  hasMore: boolean;
  loading?: boolean;
  error?: unknown;
  onRetry?: () => void;
}) {
  const t = useT();
  if (error) {
    return (
      <div className="atm-inline-error" role="alert">
        {t.common.cursor.matchedFailed(matchedCount)}
        {onRetry ? (
          <button className="atm-button" style={{ marginLeft: 8 }} onClick={onRetry}>
            {t.common.retry}
          </button>
        ) : null}
      </div>
    );
  }
  return (
    <div className="atm-row-sub atm-cursor-load-status" role="status" aria-live="polite">
      {loading
        ? t.common.cursor.matchedLoading(matchedCount)
        : hasMore
          ? t.common.cursor.matchedMore(matchedCount)
          : t.common.cursor.matchedAll(matchedCount)}
    </div>
  );
}

export function PageHead({
  title,
  titleAction,
  description,
  actions,
}: {
  title: string;
  /** 紧跟在标题后面的小按钮（改名）。 */
  titleAction?: ReactNode;
  description?: string;
  actions?: ReactNode;
}) {
  return (
    <header className="atm-page-head">
      <div>
        {titleAction ? (
          <div className="atm-page-title">
            <h1>{title}</h1>
            {titleAction}
          </div>
        ) : (
          <h1>{title}</h1>
        )}
        {description === undefined ? null : <p>{description}</p>}
      </div>
      {actions ? <div className="atm-actions">{actions}</div> : null}
    </header>
  );
}
