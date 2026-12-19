import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import {
  Empty,
  ErrorState,
  LoadingRows,
  MutationErrorAlert,
  PageHead,
  SectionLoadError,
} from "../components/async-state.js";
import type {
  Notify,
  AgentIntegrationAction,
  DesktopBridge,
  McpClient,
  NotificationMode,
} from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { McpBridgePanel } from "../mcp-bridge-panel.js";
import { agentClientLabel, formatTime } from "../presentation.js";
import { ServiceStatus } from "../shell/service-status.js";
import { AgentIntegrationCard } from "./agent-integration-card.js";
import { DeskSyncPanel } from "./desk-sync-panel.js";
import { DispatchPanel } from "./dispatch-panel.js";
import { ReviewDispatchPanel } from "./review-dispatch-panel.js";
import { KnowledgeBackupPanel } from "./knowledge-backup-panel.js";
import { MobileSyncPanel } from "./mobile-sync-panel.js";
import { VaultPanel } from "./vault-panel.js";
import { NotificationPolicy, updateStatusText } from "./settings-panels.js";
import { LanguageSetting } from "./language-setting.js";

export function SettingsPage({
  client,
  desktop,
  notify,
}: {
  client: AyanamiClient;
  desktop?: DesktopBridge;
  /** 走应用统一的提示条：带进出场动效、会自动消失，不和全局提示叠在同一个角落。 */
  notify: Notify;
}) {
  const queryClient = useQueryClient();
  const i18n = useI18n();
  const t = i18n.t.settings;
  const query = useQuery({ queryKey: ["status"], queryFn: () => client.status() });
  const settings = useQuery({ queryKey: ["settings"], queryFn: () => client.settings.list() });
  const configs = useQuery({
    queryKey: ["mcp-configs"],
    queryFn: () => desktop!.getMcpConfigs!(),
    enabled: Boolean(desktop?.getMcpConfigs),
  });
  const integrations = useQuery({
    queryKey: ["agent-integrations"],
    queryFn: () => desktop!.getAgentIntegrations!(),
    enabled: Boolean(desktop?.getAgentIntegrations),
  });
  const updateStatus = useQuery({
    queryKey: ["desktop-update-status"],
    queryFn: () => desktop!.getUpdateStatus!(),
    enabled: Boolean(desktop?.getUpdateStatus),
    refetchInterval: 30_000,
  });
  const [autoLaunch, setAutoLaunch] = useState<boolean | null>(null);
  const [memoryProfile, setMemoryProfile] = useState<boolean | null>(null);
  const [memoryProfilePending, setMemoryProfilePending] = useState(false);
  // 存原始错误与条数，渲染时再出文字：切换语言后已显示的提示跟着变（ADR-018 第 1 节）。
  const [memoryProfileError, setMemoryProfileError] = useState<unknown>(null);
  const [memoryProfileSynced, setMemoryProfileSynced] = useState<number | null>(null);
  const [dailyEnabled, setDailyEnabled] = useState(true);
  const [dailyKeep, setDailyKeep] = useState(2);
  const [weeklyKeep, setWeeklyKeep] = useState(2);
  const [otherKeep, setOtherKeep] = useState(2);
  const [notificationMode, setNotificationMode] = useState<NotificationMode>("ALL");
  const [integrationPreview, setIntegrationPreview] = useState<{
    client: McpClient;
    current: string;
    proposed: string;
  } | null>(null);
  useEffect(() => {
    void desktop?.getAutoLaunch?.().then(setAutoLaunch);
  }, [desktop]);
  useEffect(() => {
    void desktop
      ?.getMemoryProfile?.()
      .then(setMemoryProfile)
      .catch((error: unknown) => {
        setMemoryProfileError(error ?? new Error(String(error)));
      });
  }, [desktop]);
  useEffect(() => {
    if (!settings.data) return;
    const backup = settings.data.find((entry) => entry.key === "backup.policy")?.value as any;
    // 3.0 只有 notification.mode 一个开关（03 C-06）：2.x 的开关键在转换时已并入。
    const notification = settings.data.find((entry) => entry.key === "notification.mode")?.value;
    if (backup) {
      setDailyEnabled(backup.enabled !== false);
      setDailyKeep(Number(backup.dailyKeep ?? 2));
      setWeeklyKeep(Number(backup.weeklyKeep ?? 2));
      setOtherKeep(Number(backup.otherKeep ?? 2));
    }
    if (["ALL", "CRITICAL", "OFF"].includes(String(notification))) {
      setNotificationMode(notification as NotificationMode);
    }
  }, [settings.data]);
  const savePolicy = useMutation({
    mutationFn: async () => {
      const backup = settings.data?.find((entry) => entry.key === "backup.policy");
      const notification = settings.data?.find((entry) => entry.key === "notification.mode");
      await client.settings.put(
        "backup.policy",
        { enabled: dailyEnabled, dailyKeep, weeklyKeep, otherKeep },
        Number(backup?.version ?? -1),
      );
      await client.settings.put(
        "notification.mode",
        notificationMode,
        Number(notification?.version ?? -1),
      );
    },
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: ["settings"] });
      notify(t.saved);
    },
  });
  const manageIntegration = useMutation({
    mutationFn: ({ client, action }: { client: McpClient; action: AgentIntegrationAction }) =>
      desktop!.manageAgentIntegration!(client, action),
    onSuccess: async (result, variables) => {
      if (result.preview) {
        setIntegrationPreview({ client: variables.client, ...result.preview });
        notify(t.integrations.previewReady(agentClientLabel(variables.client)));
        return;
      }
      setIntegrationPreview(null);
      await queryClient.invalidateQueries({ queryKey: ["agent-integrations"] });
      notify(
        t.integrations.changed(
          agentClientLabel(variables.client),
          variables.action === "UNINSTALL",
        ),
      );
    },
  });
  const checkUpdate = useMutation({
    mutationFn: () => desktop!.checkForUpdates!(),
    onSuccess: (status) => {
      queryClient.setQueryData(["desktop-update-status"], status);
      notify(status ? updateStatusText(status, i18n).message : t.update.checkStarted);
    },
  });
  const applyUpdate = useMutation({
    mutationFn: () => desktop!.applyUpdate!(),
    onSuccess: (status) => {
      queryClient.setQueryData(["desktop-update-status"], status);
      notify(status ? updateStatusText(status, i18n).message : t.update.installStarted);
    },
  });
  const updateReady = updateStatus.data?.code === "UPDATE_READY";
  const updateInstalling = updateStatus.data?.code === "INSTALLING";
  const updateText = updateStatus.data ? updateStatusText(updateStatus.data, i18n) : null;
  const copy = async (text: string, label: string) => {
    if (desktop?.copyText) await desktop.copyText(text);
    else await navigator.clipboard.writeText(text);
    notify(t.mcp.copied(label));
  };
  return (
    <>
      <PageHead title={t.title} description={t.description} />
      <div className="atm-settings-grid">
        <section className="atm-panel">
          <div className="atm-panel-head">
            <h2>{t.service.title}</h2>
          </div>
          {query.isLoading ? (
            <LoadingRows />
          ) : query.error ? (
            <ErrorState error={query.error} />
          ) : (
            <div className="atm-panel-body atm-form">
              <div className="atm-row">
                <div>
                  <div className="atm-row-title">{t.service.local}</div>
                  <div className="atm-row-sub">{t.service.localHint}</div>
                </div>
                {/* 和侧栏那盏灯同一套说法：正常 / 异常，不借任务状态的「活动」「迁移失败」。 */}
                <ServiceStatus
                  inline
                  loading={false}
                  error={!query.data!.ok}
                  // 原因由目录直接给出：两种语言都带上没通过检查的库有几个。
                  text={t.service.failedProjects(
                    (query.data!.projectFailures as unknown[] | undefined)?.length ?? 0,
                  )}
                />
              </div>
              <div className="atm-row">
                <div>
                  <div className="atm-row-title">{t.service.sqlite}</div>
                  <div className="atm-row-sub">
                    {t.service.sqliteFeatures(
                      String((query.data!.sqlite as any)?.fts5),
                      String((query.data!.sqlite as any)?.trigram),
                      String((query.data!.sqlite as any)?.wal),
                    )}
                  </div>
                </div>
                <span className="atm-key">
                  {String((query.data!.sqlite as any)?.sqliteVersion ?? "")}
                </span>
              </div>
              <div className="atm-row">
                <div>
                  <div className="atm-row-title">{t.service.projects}</div>
                  <div className="atm-row-sub">{t.service.projectsHint}</div>
                </div>
                <span className="atm-key">{String(query.data!.projectCount)}</span>
              </div>
            </div>
          )}
        </section>
        <KnowledgeBackupPanel client={client} notify={notify} />
        <section className="atm-panel atm-settings-integrations">
          <div className="atm-panel-head">
            <h2>{t.integrations.title}</h2>
          </div>
          <div className="atm-panel-body atm-form">
            {desktop?.getMcpConfigs ? (
              <>
                {configs.isLoading ? (
                  <LoadingRows count={3} />
                ) : configs.error ? (
                  <ErrorState error={configs.error} />
                ) : (
                  <>
                    <div className="atm-row-sub">{t.integrations.scope}</div>
                    {desktop?.setMemoryProfile ? (
                      <div className="atm-row" data-testid="memory-profile-toggle">
                        <div>
                          <div className="atm-row-title">{t.integrations.memoryTitle}</div>
                          <div className="atm-row-sub">{t.integrations.memoryHint}</div>
                          {memoryProfileError ? (
                            <div className="atm-inline-error" role="alert">
                              {t.integrations.memoryFailed(i18n.errorText(memoryProfileError))}
                            </div>
                          ) : memoryProfileSynced !== null ? (
                            <div className="atm-row-sub" role="status">
                              {t.integrations.memorySynced(memoryProfileSynced)}
                            </div>
                          ) : null}
                        </div>
                        <button
                          className="atm-button"
                          disabled={memoryProfile === null || memoryProfilePending}
                          onClick={async () => {
                            setMemoryProfilePending(true);
                            setMemoryProfileError(null);
                            setMemoryProfileSynced(null);
                            try {
                              const result = await desktop.setMemoryProfile!(!memoryProfile);
                              setMemoryProfile(result.enabled);
                              const updated = result.clients.filter(
                                (entry) => entry.status === "UPDATED",
                              ).length;
                              setMemoryProfileSynced(updated);
                              // 开关改的是「该装哪些 server」，已安装状态与可复制的配置文本
                              // 都跟着变，两个都要重新取，否则界面停在改之前的样子。
                              await queryClient.invalidateQueries({
                                queryKey: ["agent-integrations"],
                              });
                              await queryClient.invalidateQueries({ queryKey: ["mcp-configs"] });
                            } catch (error) {
                              setMemoryProfileError(error ?? new Error(String(error)));
                            } finally {
                              setMemoryProfilePending(false);
                            }
                          }}
                        >
                          {memoryProfilePending
                            ? t.integrations.memorySyncing
                            : memoryProfile
                              ? i18n.t.common.toggle.on
                              : i18n.t.common.toggle.off}
                        </button>
                      </div>
                    ) : null}
                    {integrations.isLoading ? (
                      <LoadingRows count={2} />
                    ) : integrations.data ? (
                      <div className="atm-integration-list">
                        {integrations.data.map((report) => (
                          <AgentIntegrationCard
                            key={report.client}
                            report={report}
                            pending={manageIntegration.isPending}
                            onAction={(action) =>
                              manageIntegration.mutate({ client: report.client, action })
                            }
                          />
                        ))}
                      </div>
                    ) : null}
                    {integrationPreview ? (
                      <details className="atm-integration-preview" open>
                        <summary>
                          {t.integrations.previewTitle(agentClientLabel(integrationPreview.client))}
                        </summary>
                        <pre>{integrationPreview.proposed}</pre>
                      </details>
                    ) : null}
                  </>
                )}
              </>
            ) : (
              <Empty title={t.integrations.browserTitle} text={t.integrations.browserText} />
            )}
            <MutationErrorAlert error={manageIntegration.error} />
          </div>
        </section>
        <MobileSyncPanel client={client} notify={notify} {...(desktop ? { desktop } : {})} />
        <DeskSyncPanel client={client} notify={notify} {...(desktop ? { desktop } : {})} />
        <VaultPanel client={client} notify={notify} />
        <DispatchPanel client={client} notify={notify} {...(desktop ? { desktop } : {})} />
        <ReviewDispatchPanel client={client} notify={notify} />
        <section className="atm-panel atm-settings-maintenance">
          <div className="atm-panel-head">
            <h2>{t.maintenance.title}</h2>
          </div>
          <div className="atm-panel-body atm-settings-maintenance-grid">
            {/* 备份与通知策略只在读到之后才显示：表单的初始值只是占位，读失败时显示它们
                就成了「自动备份已开启、保留 2 份」这种没有依据的断言，还能照着保存。 */}
            {settings.data ? (
              <>
                <div className="atm-form">
                  <label className="atm-check">
                    <input
                      type="checkbox"
                      checked={dailyEnabled}
                      onChange={(event) => setDailyEnabled(event.target.checked)}
                    />
                    <span>{t.maintenance.dailyBackup}</span>
                  </label>
                  <div className="atm-row-sub">{t.maintenance.dailyBackupHint}</div>
                  <div className="atm-form-grid">
                    <div className="atm-field">
                      <label htmlFor="daily-keep">{t.maintenance.dailyKeep}</label>
                      <input
                        id="daily-keep"
                        type="number"
                        min="1"
                        max="90"
                        value={dailyKeep}
                        onChange={(event) => setDailyKeep(Number(event.target.value))}
                      />
                    </div>
                    <div className="atm-field">
                      <label htmlFor="weekly-keep">{t.maintenance.weeklyKeep}</label>
                      <input
                        id="weekly-keep"
                        type="number"
                        min="1"
                        max="52"
                        value={weeklyKeep}
                        onChange={(event) => setWeeklyKeep(Number(event.target.value))}
                      />
                    </div>
                    <div className="atm-field">
                      <label htmlFor="other-keep">{t.maintenance.otherKeep}</label>
                      <input
                        id="other-keep"
                        type="number"
                        min="1"
                        max="20"
                        value={otherKeep}
                        onChange={(event) => setOtherKeep(Number(event.target.value))}
                      />
                    </div>
                  </div>
                </div>
                <NotificationPolicy value={notificationMode} onChange={setNotificationMode} />
              </>
            ) : settings.error && !settings.isFetching ? (
              <SectionLoadError
                message={t.maintenance.loadFailed}
                onRetry={() => void settings.refetch()}
              />
            ) : (
              <LoadingRows count={3} />
            )}
            <div className="atm-form">
              <LanguageSetting notify={notify} />
              {desktop?.setAutoLaunch ? (
                <div className="atm-row">
                  <div>
                    <div className="atm-row-title">{t.maintenance.autoLaunch}</div>
                    <div className="atm-row-sub">{t.maintenance.autoLaunchHint}</div>
                  </div>
                  <button
                    className="atm-button"
                    disabled={autoLaunch === null}
                    onClick={async () => setAutoLaunch(await desktop.setAutoLaunch!(!autoLaunch))}
                  >
                    {autoLaunch ? i18n.t.common.toggle.on : i18n.t.common.toggle.off}
                  </button>
                </div>
              ) : null}
              {desktop?.getUpdateStatus ? (
                <div
                  className={`atm-row${updateReady ? " atm-update-ready" : ""}`}
                  data-testid="update-diagnostics"
                >
                  <div>
                    <div className="atm-row-title">{t.update.title}</div>
                    <div className="atm-row-sub">
                      {updateStatus.isLoading
                        ? t.update.loading
                        : updateStatus.data && updateText
                          ? t.update.line(
                              updateText.message,
                              formatTime(updateStatus.data.at, i18n),
                              updateStatus.data.outcome === "ERROR" ? updateText.action : null,
                            )
                          : t.update.never}
                    </div>
                    {updateText?.diagnostic ? (
                      <code className="atm-row-sub" data-diagnostic="">
                        {updateText.diagnostic}
                      </code>
                    ) : null}
                  </div>
                  <div className="atm-actions">
                    {updateStatus.data ? (
                      <span
                        className={`atm-badge ${
                          updateStatus.data.outcome === "ERROR"
                            ? "danger"
                            : updateReady || updateStatus.data.outcome === "IN_PROGRESS"
                              ? "primary"
                              : updateStatus.data.outcome === "SUCCESS"
                                ? "success"
                                : ""
                        }`}
                      >
                        {updateStatus.data.outcome === "ERROR"
                          ? t.update.badge.failed
                          : updateReady
                            ? t.update.badge.ready
                            : updateInstalling
                              ? t.update.badge.installing
                              : updateStatus.data.outcome === "SUCCESS"
                                ? t.update.badge.done
                                : updateStatus.data.outcome === "IN_PROGRESS"
                                  ? t.update.badge.checking
                                  : t.update.badge.none}
                      </span>
                    ) : null}
                    {desktop.applyUpdate && updateReady ? (
                      <button
                        className="atm-button primary"
                        disabled={applyUpdate.isPending}
                        onClick={() => applyUpdate.mutate()}
                      >
                        {t.update.apply}
                      </button>
                    ) : null}
                    {desktop.checkForUpdates ? (
                      <button
                        className="atm-button"
                        disabled={checkUpdate.isPending || updateInstalling}
                        onClick={() => checkUpdate.mutate()}
                      >
                        {t.update.check}
                      </button>
                    ) : null}
                  </div>
                </div>
              ) : null}
              <MutationErrorAlert error={checkUpdate.error} />
              <MutationErrorAlert error={applyUpdate.error} />
            </div>
            <div className="atm-settings-maintenance-save">
              <button
                className="atm-button primary"
                disabled={savePolicy.isPending || settings.data === undefined}
                onClick={() => savePolicy.mutate()}
              >
                {i18n.t.common.saveSettings}
              </button>
              <MutationErrorAlert error={savePolicy.error} />
            </div>
          </div>
        </section>
        <section className="atm-panel atm-settings-mcp">
          <div className="atm-panel-head">
            <h2>{t.mcp.title}</h2>
          </div>
          <div className="atm-panel-body atm-form">
            {configs.isLoading && desktop?.getMcpConfigs ? (
              <LoadingRows count={2} />
            ) : configs.error ? (
              <ErrorState error={configs.error} />
            ) : configs.data ? (
              <>
                <p className="atm-muted">{t.mcp.hint}</p>
                <div className="atm-actions">
                  {(["streamableHttp", "stdio", "generic", "agentRule"] as const).map((key) => (
                    <button
                      className="atm-button"
                      key={key}
                      onClick={() => void copy(configs.data![key], t.mcp.configs[key].label)}
                    >
                      {t.mcp.configs[key].copy}
                    </button>
                  ))}
                  <button
                    className="atm-button"
                    onClick={async () => {
                      await client.status();
                      notify(t.mcp.testPassed);
                    }}
                  >
                    {t.mcp.test}
                  </button>
                </div>
              </>
            ) : (
              <Empty title={t.integrations.browserTitle} text={t.mcp.browserText} />
            )}
          </div>
        </section>
        {desktop?.getMcpBridges ? <McpBridgePanel load={desktop.getMcpBridges} /> : null}
      </div>
    </>
  );
}
