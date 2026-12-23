import type { ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowRightIcon as ArrowRight } from "@phosphor-icons/react/dist/icons/ArrowRight";
import type { AyanamiClient } from "@ayanami-task/client";
import { Empty, IncompleteEmpty, LoadingRows } from "../components/async-state.js";
import { useI18n } from "../i18n/index.js";
import { Status, compactPath, priorityLabel, statusLabel } from "../presentation.js";
import { ProjectProgressStrip } from "./project-progress-strip.js";

/**
 * 项目页主体：指标卡在上，任务列表（children）紧跟其后，管理摘要卡放在列表下面。
 * 以前任务列表排在指标卡、四张管理卡、数据投影、对账、工程统计之后，1280 宽要往下滚
 * 约 1300px 才看得到；排障面板已移到 ProjectDiagnostics。
 */
export function ProjectSummary({
  client,
  projectCode,
  workItems,
  tasksLoading = false,
  tasksIncomplete = null,
  openTask,
  children,
}: {
  client: AyanamiClient;
  projectCode: string;
  workItems: any[];
  /** 任务首屏还没读回来：下面几张卡显示加载态，不能先说「没有进行中任务」。 */
  tasksLoading?: boolean;
  /**
   * 任务读到了一部分：还有页在读、有剩页，或者读失败了。这时下面几张卡只说已读到的，
   * 计数写成「n+」，过滤为空也不说「没有进行中任务」。null 表示已完整读完。
   */
  tasksIncomplete?: { reading: boolean; error: boolean } | null;
  openTask: (key: string) => void;
  children?: ReactNode;
}) {
  const i18n = useI18n();
  const { t, format } = i18n;
  const s = t.project.summary;
  const FAILED = s.readFailed;
  const brief = useQuery({
    queryKey: ["brief", projectCode],
    queryFn: () => client.projects.brief(projectCode),
  });
  const overview = useQuery({
    queryKey: ["overview"],
    queryFn: () => client.overview(),
  });
  const agents = useQuery({
    queryKey: ["agents", projectCode],
    queryFn: () => client.projects.agents(projectCode),
  });
  const updates = useQuery({
    queryKey: ["project-updates", projectCode],
    queryFn: () => client.projects.updates(projectCode),
  });
  const projectSummary = ((overview.data?.projects ?? []) as any[]).find(
    (candidate) => candidate.code === projectCode,
  );
  // 搁置的先放一边，这几张卡片都不提它（ATM-T-1336）。
  const live = workItems.filter((task) => !task.shelvedAt);
  const inProgress = live.filter((task) =>
    ["CLAIMED", "IN_PROGRESS", "VERIFYING"].includes(task.status),
  );
  const ready = live.filter((task) => task.status === "READY");
  const blockers = live.filter((task) =>
    ["BLOCKED", "WAITING_USER", "WAITING_AGENT"].includes(task.status),
  );
  const onlineAgents = (agents.data ?? []).filter((agent) => agent.connectionState === "ONLINE");
  const claimedCount = workItems.filter((task) => Boolean(task.claimedBySessionId)).length;
  const latestUpdate = (updates.data ?? []).find((update) => update.status === "PUBLISHED");
  // 还没读回来就显示占位，不先说「尚未设置」：那是一句关于项目的断言，读回来再改口就是闪一下。
  // 读失败也一样不能落到缺省值：「尚未设置」「尚无」是结论，读失败只能说读失败。
  // 各块由查询自己的 30 秒刷新重读，读到了就换回正常内容。
  const unavailable = (query: { isPending: boolean; data: unknown }) =>
    query.isPending ? PENDING : query.data === undefined ? FAILED : null;
  const briefValue = (value: unknown) => unavailable(brief) ?? String(value ?? s.notSet);
  const tasksCount = (count: number) =>
    tasksLoading ? PENDING : tasksIncomplete ? (count ? `${count}+` : PENDING) : String(count);
  const tasksEmpty = (found: string, title: string, text: string) =>
    tasksIncomplete ? (
      <IncompleteEmpty
        loading={tasksIncomplete.reading}
        error={tasksIncomplete.error}
        found={found}
        scope={t.common.scopeTasks}
      />
    ) : (
      <Empty title={title} text={text} />
    );
  const overviewValue = unavailable(overview);
  const agentsValue = unavailable(agents);
  const updatesValue = unavailable(updates);

  return (
    <>
      <section className="atm-metrics five">
        <div className="atm-metric">
          <div className="label">{s.objective}</div>
          <div style={{ marginTop: 12, fontWeight: 650 }}>{briefValue(brief.data?.objective)}</div>
        </div>
        <div className="atm-metric">
          <div className="label">{s.milestone}</div>
          <div style={{ marginTop: 12, fontWeight: 650 }}>{briefValue(brief.data?.milestone)}</div>
        </div>
        <div className="atm-metric">
          <div className="label">{s.health}</div>
          <div style={{ marginTop: 12 }}>
            {overviewValue ?? <Status value={String(projectSummary?.health ?? "UNKNOWN")} />}
          </div>
          <div className="detail">
            {s.lastActivity(overviewValue ?? format.time(projectSummary?.last_activity_at))}
          </div>
        </div>
        <div className="atm-metric">
          <div className="label">{s.progress}</div>
          <div className="value">
            {overviewValue ?? `${Math.round(Number(projectSummary?.progress ?? 0))}%`}
          </div>
          <div className="detail">
            {overviewValue ??
              (t.status.progressSource as Record<string, string>)[
                String(projectSummary?.progress_source ?? "NONE")
              ] ??
              s.noProgress}
          </div>
        </div>
        <div className="atm-metric">
          <div className="label">{s.nextTargetDate}</div>
          <div style={{ marginTop: 12, fontWeight: 650 }}>
            {overviewValue ?? String(projectSummary?.next_target_date ?? s.notSet)}
          </div>
          <div className="detail">
            {s.lastUpdate(overviewValue ?? format.time(projectSummary?.last_project_update_at))}
          </div>
        </div>
      </section>
      <ProjectProgressStrip client={client} projectCode={projectCode} />
      {children}
      <section className="atm-management-grid atm-project-management" aria-label={s.managementAria}>
        <article className="atm-panel atm-management-card">
          <div className="atm-panel-head">
            <h2>{s.inProgress.title}</h2>
            <span className="atm-badge primary">{tasksCount(inProgress.length)}</span>
          </div>
          {tasksLoading ? (
            <LoadingRows count={2} />
          ) : inProgress.length ? (
            <div className="atm-list">
              {inProgress.map((task) => (
                <button className="atm-row" key={task.id} onClick={() => openTask(task.key)}>
                  <div>
                    <div className="atm-row-title">{task.title}</div>
                    <div className="atm-row-sub">
                      {task.key} · {Math.round(task.progress ?? 0)}%
                    </div>
                  </div>
                  <Status value={task.status} />
                </button>
              ))}
            </div>
          ) : (
            tasksEmpty(s.inProgress.found, s.inProgress.emptyTitle, s.inProgress.emptyText)
          )}
        </article>
        <article className="atm-panel atm-management-card">
          <div className="atm-panel-head">
            <h2>{s.blockers.title}</h2>
            <span
              className={`atm-badge ${tasksLoading ? "" : blockers.length ? "danger" : tasksIncomplete ? "" : "success"}`}
            >
              {tasksCount(blockers.length)}
            </span>
          </div>
          {tasksLoading ? (
            <LoadingRows count={2} />
          ) : blockers.length ? (
            <div className="atm-list">
              {blockers.map((task) => (
                <button className="atm-row" key={task.id} onClick={() => openTask(task.key)}>
                  <div>
                    <div className="atm-row-title">{task.title}</div>
                    <div className="atm-row-sub">
                      {task.blockedReason || task.waitingFor || s.blockers.unexplained}
                    </div>
                  </div>
                  <Status value={task.status} />
                </button>
              ))}
            </div>
          ) : (
            tasksEmpty(s.blockers.found, s.blockers.emptyTitle, s.blockers.emptyText)
          )}
        </article>
        <article className="atm-panel atm-management-card">
          <div className="atm-panel-head">
            <h2>{s.agents.title}</h2>
            <span className="atm-badge">
              {s.agents.online(agentsValue ?? String(onlineAgents.length))}
            </span>
          </div>
          <div className="atm-panel-body">
            <div className="atm-row-title">{s.agents.claimed(tasksCount(claimedCount))}</div>
            <div className="atm-row-sub">
              {agentsValue === FAILED
                ? s.agents.failed
                : (agentsValue ??
                  (onlineAgents.length
                    ? onlineAgents
                        .map((agent) => agent.displayName || agent.agentId)
                        .join(s.agents.separator)
                    : s.agents.none))}
            </div>
            {onlineAgents.map((agent: any) => (
              <div
                className="atm-row-sub"
                key={agent.id}
                title={agent.git?.worktreeRoot || agent.cwd || ""}
              >
                {agent.displayName || agent.agentId} · {agent.currentTaskKey || s.agents.unclaimed}{" "}
                · {agent.git?.branch || s.agents.notGit} ·{" "}
                {compactPath(agent.git?.worktreeRoot, i18n)}
              </div>
            ))}
          </div>
          <div className="atm-panel-head">
            <h2>{s.updates.title}</h2>
          </div>
          <div className="atm-panel-body">
            <div className="atm-row-title">
              {updatesValue ?? latestUpdate?.summary ?? s.updates.none}
            </div>
            <div className="atm-row-sub">
              {updatesValue === FAILED
                ? s.updates.failed
                : updatesValue
                  ? updatesValue
                  : latestUpdate
                    ? `${statusLabel(latestUpdate.health, i18n)} · ${format.time(latestUpdate.publishedAt)}`
                    : s.updates.hint}
            </div>
          </div>
        </article>
        <article className="atm-panel atm-management-card">
          <div className="atm-panel-head">
            <h2>{s.next.title}</h2>
            <span className="atm-badge">{s.next.ready(tasksCount(ready.length))}</span>
          </div>
          {tasksLoading ? (
            <LoadingRows count={2} />
          ) : ready.length ? (
            <div className="atm-list">
              {ready.map((task) => (
                <button className="atm-row" key={task.id} onClick={() => openTask(task.key)}>
                  <div>
                    <div className="atm-row-title">{task.title}</div>
                    <div className="atm-row-sub">
                      {task.key} · {priorityLabel(task.priority, i18n)}
                    </div>
                  </div>
                  <ArrowRight size={16} />
                </button>
              ))}
            </div>
          ) : (
            tasksEmpty(s.next.found, s.next.emptyTitle, s.next.emptyText)
          )}
        </article>
      </section>
    </>
  );
}

/** 读取中的占位：一个破折号，不是「0」也不是「尚未设置」。读取失败的占位是 `summary.readFailed`。 */
const PENDING = "—";
