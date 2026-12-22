import { useState, type ReactNode } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { FolderOpenIcon as FolderOpen } from "@phosphor-icons/react/dist/icons/FolderOpen";
import type { AyanamiClient, RegisteredProject } from "@ayanami-task/client";
import {
  findAgentSessionConflicts,
  groupAgentSessions,
  partitionAgentGroupsByActivity,
  type AgentSessionLike,
} from "../agent-sessions.js";
import {
  CursorLoadStatus,
  Empty,
  ErrorState,
  IncompleteEmpty,
  LoadingRows,
  MutationErrorAlert,
  PageHead,
} from "../components/async-state.js";
import { useDialogs } from "../components/atm-dialogs.js";
import { useCursorCollections } from "../cursor-collection.js";
import { useFirstScreen } from "../hooks/use-first-screen.js";
import { useI18n, useT } from "../i18n/index.js";
import { Status, compactPath, formatDuration, formatTime, statusLabel } from "../presentation.js";

// 加载、出错、读完用同一段页头（`agents.description`）：以前加载时是另一句，冷启动时页头文字要变两次。
function AgentsHead() {
  const t = useT().agents;
  return <PageHead title={t.title} description={t.description} />;
}

/**
 * Agent 页的加载占位；项目列表还没读回来时路由也用它，避免先判成「没有 Agent 会话」。
 * 传了 children（例如项目列表读失败的提示）就用它替换骨架，页头不变。
 */
export function AgentsLoading({ children }: { children?: ReactNode }) {
  return (
    <>
      <AgentsHead />
      {children ?? <LoadingRows />}
    </>
  );
}

export function AgentsPage({
  client,
  projects,
  onTask,
}: {
  client: AyanamiClient;
  projects: RegisteredProject[];
  onTask: (project: string, key: string) => void;
}) {
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const i18n = useI18n();
  const t = i18n.t.agents;
  // 历史清单只在展开时渲染，几百个身份不进 DOM。
  const [historyOpen, setHistoryOpen] = useState(false);
  const agentSources = projects
    .filter((project) => project.lifecycle === "ACTIVE")
    .map((project) => ({
      key: project.code,
      loadPage: (cursor?: string) => client.projects.agentPage(project.code, 100, cursor),
    }));
  const collection = useCursorCollections(
    ["agents", "all", ...agentSources.map((source) => source.key)],
    agentSources,
  );
  const entries = Object.values(collection.entries);
  const loadedSessionCount = entries.reduce((total, entry) => total + entry.loadedCount, 0);
  const isLoading = entries.some((entry) => entry.isLoading);
  const errorEntry = entries.find((entry) => entry.error);
  const error = errorEntry?.error;
  const forceClose = useMutation({
    mutationFn: (session: any) =>
      client.sessions.forceClose(String(session.id), String(session.project), true),
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["agents"] }),
        queryClient.invalidateQueries({ queryKey: ["overview"] }),
      ]);
    },
  });
  const refreshGit = useMutation({
    mutationFn: (session: any) =>
      client.sessions.refreshGitContext(String(session.id), String(session.project)),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: ["agents"] });
    },
  });
  // 首屏等全部项目读完再一次换上，不先出半张表再往里补；换上后重试、新增项目不退回骨架。
  const firstScreen = useFirstScreen(!isLoading || Boolean(error));
  if (isLoading && (loadedSessionCount === 0 || !firstScreen)) return <AgentsLoading />;
  if (error && loadedSessionCount === 0)
    return (
      <>
        <AgentsHead />
        <CursorLoadStatus
          loadedCount={loadedSessionCount}
          hasMore={false}
          error={error}
          onRetry={() => (errorEntry ? void collection.retry(errorEntry.key) : undefined)}
        />
        <ErrorState error={error} />
      </>
    );
  const allSessions = entries.flatMap((entry) =>
    entry.items.map((session) => ({ ...session, project: entry.key })),
  ) as AgentSessionLike[];
  const projectGroups = groupAgentSessions(allSessions);
  const { active: activeGroups, history } = partitionAgentGroupsByActivity(
    projectGroups,
    Date.now(),
  );
  const conflicts = findAgentSessionConflicts(allSessions);
  const reading = entries.some((entry) => entry.isLoading || entry.isFetchingNextPage);
  // 全部项目完整读完才能说「没有」：还在读、有剩页或有项目读失败时只说已读到的部分。
  const complete = !reading && !error && !entries.some((entry) => entry.hasMore);
  return (
    <>
      <AgentsHead />
      {conflicts.length ? (
        // 页内警告，不能用 atm-notice：那是右下角浮层提示条，会盖在卡片上。
        <div className="atm-inline-warning agent-conflicts" role="status">
          {conflicts.map((conflict) => (
            <div key={`${conflict.kind}:${conflict.value}`}>
              {t.conflict(
                conflict.count,
                conflict.kind === "SAME_WORKTREE",
                compactPath(conflict.value, i18n),
              )}
            </div>
          ))}
        </div>
      ) : null}
      {/* 首屏等满时限先换上、或重试某个项目时，还在首读的来源也要说出来：
          不然缺席的项目看起来像是「没有 Agent」，页面像是已经完整了。 */}
      {error || reading ? (
        <CursorLoadStatus
          loadedCount={loadedSessionCount}
          hasMore={entries.some((entry) => entry.hasMore)}
          loading={reading}
          error={error}
          onRetry={() => {
            for (const entry of entries) {
              if (entry.error) void collection.retry(entry.key);
            }
          }}
        />
      ) : null}
      <section className="atm-panel">
        {activeGroups.length === 0 && !complete ? (
          <IncompleteEmpty
            loading={reading}
            error={Boolean(error)}
            found={projectGroups.length === 0 ? t.empty.noSessions : t.empty.noRecent}
          />
        ) : projectGroups.length === 0 ? (
          <Empty title={t.empty.noSessions} text={t.empty.noSessionsText} />
        ) : activeGroups.length === 0 ? (
          <Empty title={t.empty.noRecent} text={t.empty.noRecentText} />
        ) : (
          <div className="agent-project-groups">
            {activeGroups.map((group) => (
              <details
                className="agent-project-group"
                data-agent-project={group.project}
                key={group.project}
                open
              >
                <summary className="agent-project-heading">
                  <span className="agent-project-title">
                    <FolderOpen size={18} aria-hidden="true" />
                    <span>
                      {projects.find((project) => project.code === group.project)?.name ??
                        group.project}
                    </span>
                    <span className="atm-key">{group.project}</span>
                  </span>
                  <span className="agent-project-stats">
                    <span>{t.agentCount(group.agents.length)}</span>
                    <span>{t.sessionCount(group.sessionCount)}</span>
                    <Status value={group.onlineCount ? "ONLINE" : "CLOSED"} />
                  </span>
                </summary>
                <div className="agent-session-grid">
                  {group.agents.map((session: any) => (
                    <article
                      className="agent-session-card"
                      data-agent-id={session.agentId}
                      key={`${session.project}:${session.agentId}`}
                    >
                      <header className="agent-session-card-header">
                        <div className="agent-session-identity">
                          <div className="atm-row-title">
                            {session.displayName || session.agentId || t.unnamed}
                          </div>
                          <div className="atm-row-sub">
                            <span className="atm-key">{session.agentId}</span> ·{" "}
                            {t.sessionCount(session.sessionCount)}
                          </div>
                        </div>
                        <div className="agent-session-status">
                          <Status value={String(session.connectionState || "UNKNOWN")} />
                          <span className="atm-row-sub">
                            {session.workState
                              ? ((i18n.t.status.sessionWork as Record<string, string>)[
                                  session.workState
                                ] ?? session.workState)
                              : t.idle}
                          </span>
                        </div>
                      </header>

                      <div className="agent-session-primary-grid">
                        <div className="agent-session-field">
                          <span>{t.fields.currentTask}</span>
                          {session.currentTaskKey ? (
                            <button
                              type="button"
                              className="agent-session-task"
                              onClick={() =>
                                onTask(String(session.project), String(session.currentTaskKey))
                              }
                            >
                              {session.currentTaskKey}
                            </button>
                          ) : (
                            <strong>{t.unclaimed}</strong>
                          )}
                        </div>
                        <div className="agent-session-field">
                          <span>{t.fields.role}</span>
                          <strong>
                            {session.role ? statusLabel(session.role, i18n) : i18n.t.common.unknown}
                          </strong>
                        </div>
                        <div className="agent-session-field">
                          <span>{t.fields.branch}</span>
                          <strong title={session.git?.branch || ""}>
                            {session.git?.branch || t.notGit}
                          </strong>
                        </div>
                        <div className="agent-session-field">
                          <span>{t.fields.worktree}</span>
                          <strong title={session.git?.worktreeRoot || ""}>
                            {compactPath(session.git?.worktreeRoot, i18n)}
                          </strong>
                        </div>
                      </div>

                      <details className="agent-session-audit">
                        <summary>
                          {t.detailSummary}{" "}
                          <span className="atm-key">({session.sessionCount})</span>
                        </summary>
                        <div className="agent-session-detail-grid">
                          <div>
                            <span>{t.fields.currentSession}</span>
                            <strong>{session.id}</strong>
                          </div>
                          <div title={session.cwd || ""}>
                            <span>{t.fields.cwd}</span>
                            <strong>{compactPath(session.cwd, i18n)}</strong>
                          </div>
                          <div>
                            <span>{t.fields.head}</span>
                            <strong>
                              {String(session.git?.head || i18n.t.common.unavailable).slice(0, 10)}
                            </strong>
                          </div>
                          <div>
                            <span>{t.fields.gitState}</span>
                            <strong>
                              {session.git?.available
                                ? session.git.dirty
                                  ? t.gitDirty
                                  : t.gitClean
                                : session.git?.error || t.notObserved}
                            </strong>
                          </div>
                          <div>
                            <span>{t.fields.lastActivity}</span>
                            <strong>{formatTime(session.lastSeenAt, i18n)}</strong>
                          </div>
                          <div>
                            <span>{t.fields.duration}</span>
                            <strong>{formatDuration(session.startedAt, i18n)}</strong>
                          </div>
                        </div>
                        {session.sessionHistory.length > 1 ? (
                          <div className="agent-session-history" aria-label={t.sessionHistory}>
                            <div className="agent-session-history-title">{t.sessionHistory}</div>
                            {session.sessionHistory.map((history: any) => (
                              <div className="agent-session-history-row" key={history.id}>
                                <span className="atm-key">{history.id}</span>
                                <Status value={String(history.connectionState || "UNKNOWN")} />
                                <span>{formatTime(history.lastSeenAt, i18n)}</span>
                                {history.id === session.id ? (
                                  <span className="atm-row-sub">{t.current}</span>
                                ) : null}
                              </div>
                            ))}
                          </div>
                        ) : null}
                      </details>

                      <footer className="agent-session-actions">
                        <span className="atm-row-sub">
                          {t.recentActivity(formatTime(session.lastSeenAt, i18n))}
                        </span>
                        <span className="atm-actions">
                          <button
                            className="atm-button"
                            disabled={refreshGit.isPending}
                            onClick={() => refreshGit.mutate(session)}
                          >
                            {t.refreshGit}
                          </button>
                          {session.connectionState === "ONLINE" ? (
                            <button
                              className="atm-button danger"
                              disabled={forceClose.isPending}
                              onClick={async () => {
                                if (
                                  await dialogs.confirm({
                                    title: t.forceClose.title,
                                    message: t.forceClose.message,
                                    confirmLabel: t.forceClose.confirm,
                                    tone: "danger",
                                  })
                                )
                                  forceClose.mutate(session);
                              }}
                            >
                              {t.forceClose.button}
                            </button>
                          ) : null}
                        </span>
                      </footer>
                    </article>
                  ))}
                </div>
              </details>
            ))}
          </div>
        )}
      </section>
      {history.length ? (
        <details
          className="agent-history"
          onToggle={(event) => setHistoryOpen(event.currentTarget.open)}
        >
          <summary className="agent-project-heading">
            <span className="agent-project-title">
              <span>{t.history.title}</span>
            </span>
            <span className="agent-project-stats">
              <span>{t.history.stats(history.length)}</span>
            </span>
          </summary>
          {historyOpen ? (
            <div className="agent-history-list atm-disclosure-body" aria-label={t.history.title}>
              {history.map((agent) => (
                <div className="agent-history-row" key={`${agent.project}:${agent.agentId}`}>
                  <span className="agent-history-name">
                    <span className="atm-row-title">{agent.displayName || agent.agentId}</span>
                    <span className="atm-key">{agent.agentId}</span>
                  </span>
                  <span className="atm-badge">{agent.project}</span>
                  <span className="atm-row-sub">{t.sessionCount(agent.sessionCount)}</span>
                  <span className="atm-row-sub">{formatTime(agent.lastSeenAt, i18n)}</span>
                </div>
              ))}
            </div>
          ) : null}
        </details>
      ) : null}
      <MutationErrorAlert errors={[forceClose.error, refreshGit.error]} style={{ marginTop: 12 }} />
    </>
  );
}
