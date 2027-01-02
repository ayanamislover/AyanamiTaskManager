import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type {
  AyanamiClient,
  DispatchEffort,
  DispatchPermissionMode,
  DispatchRunView,
  DispatchStatus,
} from "@ayanami-task/client";
import { useDialogs } from "../components/atm-dialogs.js";
import { AtmSelect } from "../components/atm-select.js";
import { LoadingRows, MutationErrorAlert, SectionLoadError } from "../components/async-state.js";
import type { DesktopBridge, Notify } from "../contracts.js";
import { isMac } from "../hooks/platform.js";
import { useI18n } from "../i18n/index.js";
import {
  CLAUDE_LOGIN_COMMAND,
  CLAUDE_TOKEN_COMMAND,
  CLAUDE_TOKEN_VARIABLE,
  claudeReadiness,
  concurrencyOptions,
  copyToClipboard,
  dispatchLedgerNotice,
  dispatchOriginLabel,
  dispatchRefetchInterval,
  dispatchRunError,
  DISPATCH_STATUS_QUERY_KEY,
  dispatchStateLabel,
  dispatchStateTone,
  effortOptions,
  featureAbsent,
  featureUnavailable,
  isActiveRun,
  modelInput,
  PERMISSION_MODES,
  resumeCommand,
  runWindow,
  shortSessionId,
} from "./mobile-sync-support.js";
import { plainPreview } from "./plain-preview.js";

/** 设置页「Claude 自动开工」：开关、权限模式、并发、模型与 effort，以及最近的派单。 */
export function DispatchPanel({
  client,
  desktop,
  notify,
}: {
  client: AyanamiClient;
  desktop?: DesktopBridge;
  notify: Notify;
}) {
  const status = useQuery({
    queryKey: DISPATCH_STATUS_QUERY_KEY,
    queryFn: () => client.getDispatchStatus(),
    refetchInterval: (query) =>
      featureUnavailable(query.state.error) ? false : dispatchRefetchInterval(query.state.data),
  });
  const i18n = useI18n();
  const t = i18n.t.dispatch;
  if (featureAbsent(status.error)) return null;
  return (
    <section className="atm-panel atm-settings-dispatch" aria-labelledby="dispatch-panel-title">
      <div className="atm-panel-head">
        <h2 id="dispatch-panel-title">{t.title}</h2>
      </div>
      <div className="atm-panel-body">
        {status.data ? (
          <div className="atm-dispatch-layout">
            <DispatchSettings
              client={client}
              status={status.data}
              notify={notify}
              {...(desktop ? { desktop } : {})}
            />
            <DispatchRuns
              client={client}
              runs={status.data.runs}
              ledgerNotice={dispatchLedgerNotice(status.data.requestLedger, i18n)}
              notify={notify}
              {...(desktop ? { desktop } : {})}
            />
          </div>
        ) : status.error && featureUnavailable(status.error) ? (
          <p className="atm-sync-note">{t.hostWithoutDispatch}</p>
        ) : status.error && !status.isFetching ? (
          <SectionLoadError message={t.loadFailed} onRetry={() => void status.refetch()} />
        ) : (
          <LoadingRows count={3} />
        )}
      </div>
    </section>
  );
}

function DispatchSettings({
  client,
  status,
  desktop,
  notify,
}: {
  client: AyanamiClient;
  status: DispatchStatus;
  desktop?: DesktopBridge;
  notify: Notify;
}) {
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const i18n = useI18n();
  const t = i18n.t.dispatch;
  // 表单只在第一次拿到状态时取初值：状态每 5 秒刷新，不能冲掉还没保存的改动。
  const [mode, setMode] = useState<DispatchPermissionMode>(status.permissionMode);
  const [concurrency, setConcurrency] = useState(String(status.maxConcurrent));
  const [model, setModel] = useState(status.model ?? "");
  const [effort, setEffort] = useState<DispatchEffort | "">(status.effort ?? "");
  const parsedModel = modelInput(model, i18n.t);
  const dirty =
    mode !== status.permissionMode ||
    Number(concurrency) !== status.maxConcurrent ||
    parsedModel.model !== status.model ||
    (effort || null) !== status.effort;
  const refresh = () => queryClient.invalidateQueries({ queryKey: DISPATCH_STATUS_QUERY_KEY });
  const toggle = useMutation({
    mutationFn: () => client.updateDispatchConfig({ enabled: !status.enabled }),
    onSuccess: async () => {
      await refresh();
      notify(status.enabled ? t.turnedOff : t.turnedOn);
    },
  });
  const save = useMutation({
    mutationFn: () =>
      client.updateDispatchConfig({
        permissionMode: mode,
        maxConcurrent: Number(concurrency),
        model: parsedModel.model,
        effort: effort || null,
      }),
    onSuccess: async () => {
      await refresh();
      notify(t.saved);
    },
  });
  const submit = async () => {
    if (parsedModel.problem) return;
    if (
      mode === "bypassPermissions" &&
      status.permissionMode !== "bypassPermissions" &&
      !(await dialogs.confirm({
        title: t.confirmBypass.title,
        message: t.confirmBypass.message,
        confirmLabel: t.confirmBypass.confirm,
        tone: "danger",
      }))
    ) {
      return;
    }
    save.mutate();
  };
  const selectedMode = PERMISSION_MODES.find((entry) => entry.value === mode);
  const claude = claudeReadiness(status.claude, i18n);
  const copyLoginCommand = async () => {
    try {
      await copyToClipboard(desktop, CLAUDE_LOGIN_COMMAND);
      notify(t.login.copied);
    } catch (error) {
      notify(i18n.t.mobileSync.copyFailed(i18n.errorText(error)));
    }
  };
  return (
    <div className="atm-form">
      <p className="atm-row-sub atm-sync-intro">{t.intro}</p>
      <div className="atm-dispatch-rows">
        <div className="atm-row">
          <div>
            <div className="atm-row-title">{t.autoStart}</div>
            <div className="atm-row-sub">{t.autoStartHint}</div>
          </div>
          <button
            className="atm-button"
            type="button"
            aria-pressed={status.enabled}
            disabled={toggle.isPending}
            onClick={() => toggle.mutate()}
          >
            {toggle.isPending
              ? t.toggling
              : status.enabled
                ? i18n.t.common.toggle.on
                : i18n.t.common.toggle.off}
          </button>
        </div>
        <div className="atm-row">
          <div>
            <div className="atm-row-title">{t.claude.name}</div>
            <div className="atm-row-sub" title={status.claude.path ?? undefined}>
              {claude.detail}
            </div>
          </div>
          <span className={`atm-badge ${claude.tone}`}>{claude.label}</span>
        </div>
      </div>
      {claude.needsLogin ? (
        <div className="atm-sync-note atm-claude-login" data-tone="warning">
          <div className="atm-claude-login-copy">
            <p>
              {t.login.line.before}
              <code>{CLAUDE_LOGIN_COMMAND}</code>
              {t.login.line.after}
            </p>
            {/* Mac 的图形程序读不到 shell 里设的环境变量：照这一段做了也不生效。 */}
            {isMac() ? null : (
              <p className="atm-claude-login-alt">
                {t.login.token.before}
                <code>{CLAUDE_TOKEN_COMMAND}</code>
                {t.login.token.middle}
                <code>{CLAUDE_TOKEN_VARIABLE}</code>
                {t.login.token.after}
              </p>
            )}
          </div>
          <button className="atm-button" type="button" onClick={() => void copyLoginCommand()}>
            {t.login.copy}
          </button>
        </div>
      ) : null}
      <div className="atm-dispatch-fields">
        <div className="atm-field">
          <label htmlFor="dispatch-permission-mode">{t.fields.permissionMode}</label>
          <AtmSelect
            id="dispatch-permission-mode"
            ariaLabel={t.fields.permissionMode}
            value={mode}
            options={PERMISSION_MODES.map(({ value }) => ({
              value,
              label: t.permission[value].label,
            }))}
            onChange={(value) => setMode(value as DispatchPermissionMode)}
          />
        </div>
        <div className="atm-field">
          <label htmlFor="dispatch-concurrency">{t.fields.concurrency}</label>
          <AtmSelect
            id="dispatch-concurrency"
            ariaLabel={t.fields.concurrencyAria}
            value={concurrency}
            options={concurrencyOptions(i18n.t)}
            onChange={setConcurrency}
          />
        </div>
        <div className="atm-field">
          <label htmlFor="dispatch-model">{t.fields.model}</label>
          <input
            id="dispatch-model"
            autoComplete="off"
            spellCheck={false}
            placeholder={t.fields.modelPlaceholder}
            aria-invalid={parsedModel.problem ? true : undefined}
            value={model}
            onChange={(event) => setModel(event.target.value)}
          />
          {parsedModel.problem ? (
            <small className="atm-field-problem" role="alert">
              {parsedModel.problem}
            </small>
          ) : null}
        </div>
        <div className="atm-field">
          <label htmlFor="dispatch-effort">{t.fields.effort}</label>
          <AtmSelect
            id="dispatch-effort"
            ariaLabel={t.fields.effort}
            value={effort}
            options={effortOptions(i18n.t)}
            onChange={(value) => setEffort(value as DispatchEffort | "")}
          />
        </div>
      </div>
      {selectedMode ? (
        <p className="atm-sync-note" data-tone={selectedMode.risky ? "danger" : "info"}>
          {t.modeNote(
            t.permission[selectedMode.value].label,
            t.permission[selectedMode.value].description,
          )}
        </p>
      ) : null}
      <MutationErrorAlert errors={[toggle.error, save.error]} />
      <div className="atm-sync-form-actions">
        <button
          className="atm-button primary"
          type="button"
          disabled={!dirty || Boolean(parsedModel.problem) || save.isPending}
          onClick={() => void submit()}
        >
          {i18n.t.common.saveSettings}
        </button>
      </div>
    </div>
  );
}

/**
 * 一次派单的结果与失败原因。两者都可能是 Claude 的 Markdown 原文，按纯文本预览显示；
 * 失败时结果常和原因是同一句（旧记录尤其如此），预览相同就只留红色那一行。
 */
function RunText({ run }: { run: Pick<DispatchRunView, "summary" | "error" | "errorCode"> }) {
  const i18n = useI18n();
  const summary = run.summary?.result ? plainPreview(run.summary.result) : "";
  const raw = run.error ? plainPreview(run.error) : "";
  // 认得码时（英文界面）红色那一行是目录里的主句，原文的诊断尾巴放进 data-diagnostic 详情区（ADR-018 第 4 节）。
  const byCode = raw ? dispatchRunError(run, i18n) : null;
  const error = byCode && byCode.text !== run.error?.trim() ? byCode.text : raw;
  return (
    <>
      {summary && summary !== raw ? (
        <div className="atm-row-sub atm-dispatch-summary">{summary}</div>
      ) : null}
      {error ? <div className="atm-row-sub atm-dispatch-error">{error}</div> : null}
      {byCode?.diagnostic ? (
        <code className="atm-row-sub" data-diagnostic="">
          {byCode.diagnostic}
        </code>
      ) : null}
    </>
  );
}

function DispatchRuns({
  client,
  runs,
  ledgerNotice,
  desktop,
  notify,
}: {
  client: AyanamiClient;
  runs: DispatchRunView[];
  /** 派单请求账本出过问题时的提示（见 dispatchLedgerNotice），正常时为 null。 */
  ledgerNotice: string | null;
  desktop?: DesktopBridge;
  notify: Notify;
}) {
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const i18n = useI18n();
  const t = i18n.t.dispatch.runs;
  // 服务端确认进程已结束才回成功；没结束掉（DISPATCH_CANCEL_FAILED）时派单仍在运行、「结束」按钮还在，
  // 原因显示在列表上方，用户可以再点一次。无论成败都刷新列表：期间会话可能已经自己结束了。
  const cancel = useMutation({
    mutationFn: (run: string) => client.cancelDispatchRun(run),
    onSuccess: () => notify(t.cancelled),
    onSettled: () => queryClient.invalidateQueries({ queryKey: DISPATCH_STATUS_QUERY_KEY }),
  });
  const confirmCancel = async (run: DispatchRunView) => {
    const confirmed = await dialogs.confirm({
      title: t.confirmCancel.title,
      message: t.confirmCancel.message(run.key),
      confirmLabel: t.confirmCancel.confirm,
      tone: "danger",
    });
    if (confirmed) cancel.mutate(run.run);
  };
  const copy = async (sessionId: string) => {
    try {
      await copyToClipboard(desktop, sessionId);
      notify(t.sessionCopied(resumeCommand(sessionId)));
    } catch (error) {
      notify(i18n.t.mobileSync.copyFailed(i18n.errorText(error)));
    }
  };
  const ordered = [...runs].sort((a, b) => Date.parse(b.createdAt) - Date.parse(a.createdAt));
  return (
    <div className="atm-dispatch-runs">
      <div className="atm-sync-subhead">
        <h3>{t.title}</h3>
        <span className="atm-badge">{runs.length}</span>
      </div>
      {ledgerNotice ? (
        <p className="atm-sync-note" data-tone="warning" role="status">
          {ledgerNotice}
        </p>
      ) : null}
      <MutationErrorAlert error={cancel.error} prefix={t.cancelFailed} />
      {ordered.length ? (
        <div className="atm-list atm-scroll-list atm-dispatch-run-list">
          {ordered.map((run) => (
            <article className="atm-row atm-dispatch-run" key={run.run}>
              <div className="atm-dispatch-run-copy">
                <div className="atm-row-title" title={run.title}>
                  <span className="atm-key">{run.key}</span> {run.title}
                </div>
                <div className="atm-row-sub">
                  {t.from(dispatchOriginLabel(run.origin, i18n.t), runWindow(run, i18n))}
                </div>
                <RunText run={run} />
                <div className="atm-row-sub" title={resumeCommand(run.sessionId)}>
                  {t.session.before}
                  <code>{shortSessionId(run.sessionId)}</code>
                  {t.session.after}
                </div>
              </div>
              <div className="atm-dispatch-run-side">
                <span className={`atm-badge ${dispatchStateTone(run.state)}`}>
                  {dispatchStateLabel(run.state, i18n.t)}
                </span>
                <div className="atm-actions">
                  <button
                    className="atm-button"
                    type="button"
                    aria-label={t.copySessionAria(run.key)}
                    onClick={() => void copy(run.sessionId)}
                  >
                    {t.copySession}
                  </button>
                  {isActiveRun(run) ? (
                    <button
                      className="atm-button danger"
                      type="button"
                      disabled={cancel.isPending}
                      onClick={() => void confirmCancel(run)}
                    >
                      {t.cancel}
                    </button>
                  ) : null}
                </div>
              </div>
            </article>
          ))}
        </div>
      ) : (
        <p className="atm-row-sub atm-sync-empty">{t.empty}</p>
      )}
    </div>
  );
}
