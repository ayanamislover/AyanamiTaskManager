import type { ComponentType } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { PlusIcon as Plus } from "@phosphor-icons/react/dist/icons/Plus";
import { WarningCircleIcon as WarningCircle } from "@phosphor-icons/react/dist/icons/WarningCircle";
import type { AyanamiClient, RegisteredProject } from "@ayanami-task/client";
import {
  CursorLoadStatus,
  Empty,
  ErrorState,
  IncompleteEmpty,
  LoadingRows,
  MutationErrorAlert,
  PageHead,
  SectionLoadError,
} from "../components/async-state.js";
import { taskRowInteractionProps } from "../components/keyboard-interactions.js";
import type { Notify } from "../contracts.js";
import { useCursorCollections } from "../cursor-collection.js";
import { useFirstScreen } from "../hooks/use-first-screen.js";
import { useI18n } from "../i18n/index.js";
import { useProjectOrder } from "../project-order.js";
import { Status, formatTime, sidebarProjectHint } from "../presentation.js";
import { isSystemTimelineEvent, presentTimelineEvent } from "../timeline-events.js";
import { NeedsYouPanel, needsYouHeadline, useNeedsYou } from "./overview-inbox.js";
import { TaskHolder } from "./task-computer.js";

export function OverviewPage({
  client,
  onProject,
  onProjects = () => undefined,
  onQuick,
  notify,
  TimelineEventRow,
  onTask,
}: {
  client: AyanamiClient;
  onProject: (code: string) => void;
  /** 打开项目列表页（垃圾箱在那里）；不传时点了不跳转（用例里单独渲染总览时）。 */
  onProjects?: () => void;
  onQuick: () => void;
  notify: Notify;
  TimelineEventRow: ComponentType<{ event: Record<string, unknown> }>;
  /** 打开某个项目里的任务；不传时点了不跳转（用例里单独渲染总览时）。 */
  onTask?: (project: string, key: string) => void;
}) {
  const i18n = useI18n();
  const t = i18n.t.overview;
  const queryClient = useQueryClient();
  // 总览卡片和侧栏、项目页用同一份手动顺序（ATM-T-0421）：client.overview 按 updated_at 排，
  // 不接这一层的话，首屏的项目位置随每次改动乱跳，手动排序在这里等于没做。
  const projectOrder = useProjectOrder(client);
  const query = useQuery({
    queryKey: ["overview"],
    queryFn: () => client.overview(),
  });
  // 页头结论与「等你处理」面板读同一份数据，数字不会各说各的。
  const needsYou = useNeedsYou(client, query.data?.projects ?? []);
  const quickQuery = useQuery({
    queryKey: ["quick"],
    queryFn: () => client.quick.list(),
  });
  // 和项目页垃圾箱分区同一个 queryKey，共用缓存（ATM-T-0494）。取不到就不提示，不挡总览。
  const trashQuery = useQuery({
    queryKey: ["projects", "trash"],
    queryFn: () => client.projects.trashed(),
  });
  const completeQuick = useMutation({
    mutationFn: (task: any) =>
      client.quick.patch(String(task.id), {
        status: "DONE",
        expectedVersion: Number(task.version),
        actor: "USER",
      }),
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["quick"] }),
        queryClient.invalidateQueries({ queryKey: ["overview"] }),
      ]);
      notify(t.quick.completed);
    },
  });
  // 首屏等总览、「等你处理」、临时任务和垃圾箱都有了结果（成功或失败）再一次换上。
  // 以前总览一回来就先渲染，页头先是「正在汇总…」、面板里是「已找到 0 项，正在加载后续…」、
  // 临时任务先说「没有」，冷启动一次要变三四回。只卡第一次、最多等 FIRST_SCREEN_MAX_WAIT_MS：
  // 换上之后项目增减、重试、后台刷新都在原地更新，不再退回骨架。
  const firstScreen = useFirstScreen(
    Boolean(query.data) && !needsYou.loading && !quickQuery.isPending && !trashQuery.isPending,
  );
  if (query.isLoading || (!query.error && !firstScreen))
    return (
      <>
        <PageHead title={t.title} description={t.loadingDescription} />
        <LoadingRows count={6} />
      </>
    );
  if (query.error) return <ErrorState error={query.error} />;
  const data = query.data!;
  const recentBusinessEvents = ((data.recentEvents ?? []) as Record<string, unknown>[]).filter(
    (event) => !isSystemTimelineEvent(event),
  );
  const projects = projectOrder.apply(
    data.projects.filter((project) => project.lifecycle !== "TRASHED"),
  );
  const quickTasks = ((quickQuery.data ?? []) as any[]).filter(
    (task) => !["DONE", "CANCELLED", "PROMOTED"].includes(task.status),
  );
  const active = projects.reduce((sum, project) => sum + Number(project.active_count ?? 0), 0);
  const blocked =
    projects.reduce((sum, project) => sum + Number(project.blocked_count ?? 0), 0) +
    Number(data.quick?.blocked ?? 0);
  const waiting = projects.reduce(
    (sum, project) =>
      sum + Number(project.waiting_user_count ?? 0) + Number(project.waiting_agent_count ?? 0),
    0,
  );
  const agents = projects.reduce(
    (sum, project) => sum + Number(project.active_agent_count ?? 0),
    0,
  );
  // 等你回复、受阻的任务已经逐条列在「等你处理」里，这里不再按项目重复计数一遍；
  // 只放那张表里没有的项目级、系统级提醒。
  const progressSources = i18n.t.status.progressSource as Record<string, string>;
  // 备份失败、等你授权的恢复放最前：只有这里会提，不能被一长串项目级提醒压到底下。
  const attention: Array<{ text: string; open?: () => void }> = [];
  // 看最近一次备份的结果（服务端单独给出，不从截断的事件窗口里找）：失败之后又成功过就不再提醒。
  if (data.lastBackup?.type === "backup.failed") attention.push({ text: t.attention.backupFailed });
  for (const project of trashQuery.data ?? []) {
    if (project.restoreRequest)
      attention.push({
        text: t.attention.restoreRequest(project.restoreRequest.requestedBy, project.name),
        open: onProjects,
      });
  }
  for (const project of projects) {
    const open = () => onProject(project.code);
    const overdue = Number(project.overdue_count ?? 0);
    const staleClaims = Number(project.stale_claim_count ?? 0);
    const unowned = Number(project.unowned_count ?? 0);
    if (overdue) attention.push({ text: t.attention.overdue(project.name, overdue), open });
    if (staleClaims)
      attention.push({ text: t.attention.staleClaims(project.name, staleClaims), open });
    if (unowned) attention.push({ text: t.attention.unowned(project.name, unowned), open });
    if (project.lifecycle === "MIGRATION_FAILED")
      attention.push({ text: t.attention.migrationFailed(project.name), open });
  }
  return (
    <>
      <PageHead title={t.title} description={needsYouHeadline(needsYou, active, i18n.t)} />
      <section className="atm-stat-band" aria-label={t.stats.aria}>
        <span>
          <b>{projects.filter((project) => project.lifecycle === "ACTIVE").length}</b>
          {t.stats.activeProjects}
        </span>
        <span>
          <b>{active}</b>
          {t.stats.activeTasks}
        </span>
        <span data-tone={blocked ? "blocked" : undefined}>
          <b>{blocked}</b>
          {t.stats.blocked}
        </span>
        <span data-tone={waiting ? "user" : undefined}>
          <b>{waiting}</b>
          {t.stats.waiting}
        </span>
        <span>
          <b>{agents}</b>
          {t.stats.agents}
        </span>
        <span className="atm-stat-band-seq">{t.stats.sequence(data.sequence)}</span>
      </section>
      <div className="atm-overview-layout">
        <div className="atm-overview-main">
          <NeedsYouPanel state={needsYou} onTask={onTask ?? (() => undefined)} />
        </div>
        <div className="atm-overview-side">
          {attention.length ? (
            <section className="atm-panel">
              <div className="atm-panel-head">
                <h2>{t.attention.title}</h2>
                <span className="atm-badge warning">{attention.length}</span>
              </div>
              <div className="atm-panel-body atm-attention-grid">
                {attention.map((item) =>
                  item.open ? (
                    <button
                      type="button"
                      className="atm-row-sub"
                      key={item.text}
                      onClick={item.open}
                    >
                      <WarningCircle size={15} /> <span>{item.text}</span>
                    </button>
                  ) : (
                    <div className="atm-row-sub" key={item.text}>
                      <WarningCircle size={15} /> <span>{item.text}</span>
                    </div>
                  ),
                )}
              </div>
            </section>
          ) : null}
          <section className="atm-panel">
            <div className="atm-panel-head">
              <h2>{t.recent.title}</h2>
            </div>
            {/* 总览只看业务变化；自动备份等系统事件在全局时间线里勾选后查看。 */}
            {recentBusinessEvents.length === 0 ? (
              <Empty title={t.recent.emptyTitle} text={t.recent.emptyText} />
            ) : (
              <div className="atm-timeline atm-scroll-list">
                {recentBusinessEvents.map((event) => {
                  const item = presentTimelineEvent(event);
                  return <TimelineEventRow event={event} key={item.id} />;
                })}
              </div>
            )}
          </section>
          <section className="atm-panel">
            <div className="atm-panel-head">
              <h2>{t.quick.title}</h2>
              <button className="atm-button" onClick={onQuick}>
                <Plus size={16} />
                {t.quick.addOrPromote}
              </button>
            </div>
            {/* 读失败不是「没有」：首读失败给错误和重试；已读到过就留着上次的，并说明刷新失败。 */}
            {quickQuery.error ? (
              <SectionLoadError
                message={quickQuery.data ? t.quick.refreshFailed : t.quick.loadFailed}
                onRetry={() => void quickQuery.refetch()}
              />
            ) : null}
            {quickQuery.isLoading ? (
              <LoadingRows count={3} />
            ) : quickQuery.data === undefined ? null : quickTasks.length === 0 ? (
              <Empty title={t.quick.emptyTitle} text={t.quick.emptyText} />
            ) : (
              <div className="atm-list atm-scroll-list">
                {quickTasks.map((task) => (
                  <div className="atm-row" key={task.id}>
                    <label className="atm-check">
                      <input
                        type="checkbox"
                        aria-label={t.quick.completeAria(task.title)}
                        disabled={completeQuick.isPending}
                        onChange={() => completeQuick.mutate(task)}
                      />
                      <span>
                        <span className="atm-row-title">{task.title}</span>
                        <span className="atm-row-sub">
                          {task.key} · {formatTime(task.updated_at ?? task.updatedAt, i18n)}
                        </span>
                      </span>
                    </label>
                    <Status value={task.status} />
                  </div>
                ))}
              </div>
            )}
          </section>
        </div>
      </div>
      {/* 项目卡片占满整行：每张够宽，底部四格统计不挤成两行。 */}
      <section className="atm-panel atm-overview-projects-panel">
        <div className="atm-panel-head">
          <h2>{t.projects.title}</h2>
        </div>
        {projects.length === 0 ? (
          <Empty title={t.projects.emptyTitle} text={t.projects.emptyText} />
        ) : (
          <div className="atm-overview-projects">
            {projects.map((project) => (
              <button
                className="atm-project atm-overview-project"
                key={project.id}
                title={sidebarProjectHint(project.name, i18n)}
                onClick={() => onProject(project.code)}
              >
                <div className="atm-actions" style={{ justifyContent: "space-between" }}>
                  <span className="atm-project-code">{project.code}</span>
                  <Status value={project.health ?? "UNKNOWN"} />
                </div>
                <h2 className="atm-overview-project-name">{project.name}</h2>
                <div className="atm-row-sub">
                  {project.current_milestone ?? t.projects.noMilestone} ·{" "}
                  {project.next_target_date ?? t.projects.noTargetDate}
                </div>
                <div className="atm-progress">
                  <span style={{ width: `${Number(project.progress ?? 0)}%` }} />
                </div>
                <div className="atm-row-sub">
                  {Math.round(Number(project.progress ?? 0))}% ·{" "}
                  {progressSources[String(project.progress_source ?? "NONE")] ??
                    progressSources.NONE}
                </div>
                <div className="atm-project-stats">
                  <span>{t.projects.active(Number(project.active_count ?? 0))}</span>
                  <span>{t.projects.blocked(Number(project.blocked_count ?? 0))}</span>
                  <span>
                    {t.projects.waiting(
                      Number(project.waiting_user_count ?? 0) +
                        Number(project.waiting_agent_count ?? 0),
                    )}
                  </span>
                  <span>{t.projects.agents(Number(project.active_agent_count ?? 0))}</span>
                </div>
                <div className="atm-row-sub">
                  {t.projects.lastActivity(formatTime(project.last_activity_at, i18n))}
                </div>
              </button>
            ))}
          </div>
        )}
      </section>
      <MutationErrorAlert error={completeQuick.error} />
    </>
  );
}

/** 全部活动项目里没结束的任务；活动任务、阻塞与等待、搁置三页共用一份缓存。 */
export function useAllProjectTasks(client: AyanamiClient, projects: RegisteredProject[]) {
  const sources = projects
    .filter((project) => project.lifecycle === "ACTIVE")
    .map((project) => ({
      key: project.code,
      // 两种模式列的都是未结束状态，已结束的任务不必拉下来再丢掉。
      loadPage: (cursor?: string) =>
        client.tasks.pageForUi(project.code, {
          closed: "0",
          limit: 100,
          ...(cursor === undefined ? {} : { cursor }),
        }),
    }));
  return useCursorCollections(
    ["tasks", "all", "ui", "open", ...sources.map((source) => source.key)],
    sources,
  );
}

export function TasksAcrossProjects({
  client,
  projects,
  mode,
  onTask,
}: {
  client: AyanamiClient;
  projects: RegisteredProject[];
  mode: "active" | "blocked";
  onTask: (project: string, key: string) => void;
}) {
  const collection = useAllProjectTasks(client, projects);
  return (
    <TasksAcrossProjectsView
      entries={Object.values(collection.entries)}
      projects={projects}
      mode={mode}
      onTask={onTask}
      onRetry={(key) => void collection.retry(key)}
    />
  );
}

type TaskCollectionEntry = {
  key: string;
  items: any[];
  loadedCount: number;
  hasMore: boolean;
  isLoading: boolean;
  isFetchingNextPage: boolean;
  error: unknown;
};

export function TasksAcrossProjectsView({
  entries,
  projects,
  mode,
  onTask,
  onRetry,
}: {
  entries: TaskCollectionEntry[];
  projects: RegisteredProject[];
  mode: "active" | "blocked";
  onTask: (project: string, key: string) => void;
  onRetry: (key: string) => void;
}) {
  const i18n = useI18n();
  const t = i18n.t.overview.across;
  const isLoading = entries.some((entry) => entry.isLoading);
  const errorEntry = entries.find((entry) => entry.error);
  const error = errorEntry?.error;
  const loadedCount = entries.reduce((total, entry) => total + entry.loadedCount, 0);
  // 首屏等全部项目读完再一次换上：先出一个项目的几行、再补进其余项目，冷启动要跳两三次。
  // 换上以后（或等满时限后）再有项目在读——重试失败的项目、新增项目——已显示的行留着，
  // 只有一行都还没有时才用骨架，免得把「还在读」说成「没有」。
  const firstScreen = useFirstScreen(!isLoading || Boolean(error));
  if (isLoading && (loadedCount === 0 || !firstScreen)) return <LoadingRows count={6} />;
  if (error && loadedCount === 0)
    return (
      <>
        <CursorLoadStatus
          loadedCount={loadedCount}
          hasMore={false}
          error={error}
          onRetry={() => (errorEntry ? onRetry(errorEntry.key) : undefined)}
        />
        <ErrorState error={error} />
      </>
    );
  const statuses =
    mode === "active"
      ? ["CLAIMED", "IN_PROGRESS", "VERIFYING"]
      : ["BLOCKED", "WAITING_USER", "WAITING_AGENT"];
  const tasks = entries
    .flatMap((entry) => entry.items.map((task: any) => ({ ...task, project: entry.key })))
    .map((task: any) => ({
      ...task,
      projectName: projects.find((project) => project.code === task.project)?.name ?? task.project,
    }))
    .filter((task: any) => statuses.includes(task.status) && !task.shelvedAt)
    // 各项目的任务拼在一起时没有先后；最近动过的在前，才找得到「刚才在做的那个」。
    .sort((left: any, right: any) =>
      String(right.updatedAt ?? "").localeCompare(String(left.updatedAt ?? "")),
    );
  const reading = isLoading || entries.some((entry) => entry.isFetchingNextPage);
  const unread = entries.some((entry) => entry.hasMore);
  if (!tasks.length)
    return (
      <>
        <CursorLoadStatus
          loadedCount={loadedCount}
          matchedCount={0}
          hasMore={unread}
          loading={reading}
          error={error}
          onRetry={() => {
            for (const entry of entries) {
              if (entry.error) onRetry(entry.key);
            }
          }}
        />
        <section className="atm-panel">
          {/* 读到的任务可能全是 READY，过滤后为空不等于「没有」：全部项目完整读完才下结论。 */}
          {reading || unread || error ? (
            <IncompleteEmpty
              loading={reading}
              error={Boolean(error)}
              found={mode === "active" ? t.foundActive : t.foundBlocked}
            />
          ) : (
            <Empty
              title={mode === "active" ? t.emptyActiveTitle : t.emptyBlockedTitle}
              text={mode === "active" ? t.emptyActiveText : t.emptyBlockedText}
            />
          )}
        </section>
      </>
    );
  return (
    <>
      <CursorLoadStatus
        loadedCount={loadedCount}
        matchedCount={tasks.length}
        hasMore={unread}
        loading={reading}
        error={error}
        onRetry={() => {
          for (const entry of entries) {
            if (entry.error) onRetry(entry.key);
          }
        }}
      />
      <section className="atm-panel">
        <table className="atm-table">
          <colgroup>
            <col style={{ width: "32%" }} />
            <col style={{ width: "18%" }} />
            <col style={{ width: "12%" }} />
            <col style={{ width: "16%" }} />
            <col style={{ width: "8%" }} />
            <col style={{ width: "14%" }} />
          </colgroup>
          <thead>
            <tr>
              <th>{t.columns.task}</th>
              <th>{t.columns.project}</th>
              <th>{t.columns.status}</th>
              <th>{t.columns.assignee}</th>
              <th>{t.columns.progress}</th>
              <th>{t.columns.updatedAt}</th>
            </tr>
          </thead>
          <tbody>
            {tasks.map((task: any) => (
              <tr
                key={task.key}
                {...taskRowInteractionProps(i18n.t.common.openTaskAria(task.key, task.title), () =>
                  onTask(task.project, task.key),
                )}
              >
                <td>
                  <div className="atm-row-title">{task.title}</div>
                  <span className="atm-key">{task.key}</span>
                </td>
                <td>{task.projectName}</td>
                <td>
                  <Status value={task.status} />
                </td>
                <td>
                  <TaskHolder task={task} unassigned={t.unassigned} />
                </td>
                <td className="atm-key">{Math.round(task.progress ?? 0)}%</td>
                <td className="atm-key">{formatTime(task.updatedAt, i18n)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>
    </>
  );
}
