import { useEffect, useRef, type ReactNode } from "react";
import { GitBranchIcon as GitBranch } from "@phosphor-icons/react/dist/icons/GitBranch";
import { collectionIncomplete, type CursorCollection } from "../cursor-collection.js";
import {
  CursorLoadStatus,
  Empty,
  ErrorState,
  IncompleteEmpty,
  LoadingRows,
  SectionLoadError,
} from "../components/async-state.js";
import { taskRowInteractionProps } from "../components/keyboard-interactions.js";
import { useI18n } from "../i18n/index.js";
import { formatTime, priorityLabel, Status } from "../presentation.js";
import { presentTimelineEvent } from "../timeline-events.js";
import type { ProjectTaskSort, ProjectTaskSortField } from "../task-sort.js";
import { SystemEventsToggle, TimelineEventRow, useTimelineEvents } from "./timeline.js";
import {
  ProjectTaskSortHeader,
  taskTreeRows,
  type ProjectTaskView,
} from "./project-task-controls.js";
import type { RecentClosedTasks } from "./recent-closed-tasks.js";

type ProjectEventsState = {
  isLoading: boolean;
  data: { events?: unknown[] } | undefined;
  error: unknown;
  refetch: () => unknown;
};

export function ProjectTaskViews({
  view,
  tasks,
  records,
  locatedRecord = null,
  pending = false,
  events,
  filteredTasks,
  sortedTasks,
  closedRows = [],
  closedTasks,
  taskSort,
  onTaskSort,
  onOpenTask,
  onExtractKnowledge,
}: {
  view: ProjectTaskView;
  tasks: CursorCollection<any>;
  records: CursorCollection<any>;
  /** 从搜索点过来的那一条：读到它时滚到眼前并标出来。 */
  locatedRecord?: { key: string } | null;
  /** 这一页还在后台准备：高度是零，这时滚动没有用，换上来再滚。 */
  pending?: boolean;
  events: ProjectEventsState;
  filteredTasks: any[];
  sortedTasks: any[];
  closedRows?: any[];
  closedTasks?: RecentClosedTasks;
  taskSort: ProjectTaskSort | null;
  onTaskSort: (field: ProjectTaskSortField) => void;
  onOpenTask: (key: string) => void;
  onExtractKnowledge?: (recordKey: string) => void | Promise<void>;
}) {
  const i18n = useI18n();
  const { t } = i18n;
  const v = t.tasks.views;
  const timeline = useTimelineEvents((events.data?.events ?? []) as Record<string, unknown>[]);
  const located = useRef<HTMLElement>(null);
  const scrolledFor = useRef<object | null>(null);
  // 那一条真的画出来、这一页也换上来了才滚（任务列表可能还在加载，占着整块地方），所以每次画完都看一眼；
  // 一次请求只滚一次，不会把自己滚开的人又拉回来。
  useEffect(() => {
    if (!locatedRecord || pending || scrolledFor.current === locatedRecord || !located.current)
      return;
    scrolledFor.current = locatedRecord;
    located.current.scrollIntoView?.({ block: "center" });
  });
  const content = () => {
    if (tasks.isLoading && tasks.items.length === 0) return <LoadingRows count={6} />;
    if (tasks.error && tasks.items.length === 0)
      return (
        <>
          <ErrorState error={tasks.error} />
          <button className="atm-button" onClick={() => void tasks.retry()}>
            {v.retryLoad}
          </button>
        </>
      );
    if (view === "records") {
      if (records.isLoading && records.items.length === 0) return <LoadingRows />;
      if (records.error && records.items.length === 0)
        return (
          <>
            <CursorLoadStatus
              loadedCount={records.items.length}
              hasMore={false}
              error={records.error}
              onRetry={() => void records.retry()}
            />
            <ErrorState error={records.error} />
          </>
        );
      return records.items.length ? (
        <>
          {/* 与任务列表同一口径：全部读完且没出错时不显示「已加载 N 项，已全部加载」。 */}
          {records.error || records.isFetchingNextPage || records.hasMore ? (
            <CursorLoadStatus
              loadedCount={records.items.length}
              hasMore={records.hasMore}
              loading={records.isFetchingNextPage}
              error={records.error}
              onRetry={() => void records.retry()}
            />
          ) : null}
          <div className="atm-list">
            {records.items.map((record: any) => (
              <article
                className="atm-record"
                key={record.id}
                {...(record.key === locatedRecord?.key
                  ? { "aria-current": "true" as const, ref: located }
                  : {})}
              >
                <div className="atm-actions" style={{ justifyContent: "space-between" }}>
                  <span className="atm-badge">
                    {(t.records.kind as Record<string, string>)[record.kind] ?? record.kind}
                  </span>
                  <span className="atm-row-sub">
                    {(t.records.source as Record<string, string>)[record.sourceType] ??
                      t.records.source.SYSTEM}{" "}
                    · {formatTime(record.updatedAt, i18n)}
                  </span>
                </div>
                <h3>{record.title}</h3>
                {record.topic ? (
                  <div className="atm-key">{t.records.topic(record.topic)}</div>
                ) : null}
                {record.subjectKey ? (
                  <div className="atm-key">{t.records.subjectKey(record.subjectKey)}</div>
                ) : null}
                <p>{record.summary}</p>
                {record.relatedRecords.length ? (
                  <div className="atm-row-sub">{t.records.related(record.relatedRecords)}</div>
                ) : null}
                {record.detail ? (
                  <details>
                    <summary>{t.records.showDetail}</summary>
                    <div className="atm-description">{record.detail}</div>
                  </details>
                ) : null}
                {onExtractKnowledge ? (
                  <div className="atm-actions" style={{ marginTop: 10 }}>
                    <button
                      className="atm-button"
                      type="button"
                      onClick={() => void onExtractKnowledge(record.key)}
                    >
                      {t.records.extractKnowledge}
                    </button>
                  </div>
                ) : null}
              </article>
            ))}
          </div>
        </>
      ) : (
        <>
          <CursorLoadStatus loadedCount={0} hasMore={false} />
          <Empty title={t.records.emptyTitle} text={t.records.emptyText} />
        </>
      );
    }
    if (view === "timeline") {
      if (events.isLoading) return <LoadingRows />;
      // 读失败不是「没有项目事件」：首读失败给错误和重试；读到过就留着，并说明刷新失败。
      const failure = events.error ? (
        <SectionLoadError
          message={events.data ? v.timeline.refreshFailed : v.timeline.loadFailed}
          onRetry={() => void events.refetch()}
        />
      ) : null;
      if (events.error && !events.data)
        return (
          <>
            {failure}
            <ErrorState error={events.error} />
          </>
        );
      const rows = timeline.visible;
      return (
        <>
          {failure}
          <div className="atm-timeline-toolbar">
            <SystemEventsToggle checked={timeline.showSystem} onChange={timeline.setShowSystem} />
          </div>
          {rows.length ? (
            <div className="atm-timeline">
              {rows
                .slice()
                .reverse()
                .map((event) => {
                  const item = presentTimelineEvent(event);
                  return <TimelineEventRow event={event} key={item.id} />;
                })}
            </div>
          ) : (
            <Empty
              title={v.timeline.emptyTitle}
              text={
                timeline.hiddenCount
                  ? v.timeline.onlySystem(timeline.hiddenCount)
                  : v.timeline.emptyText
              }
            />
          )}
        </>
      );
    }
    if (!filteredTasks.length) {
      // 任务只读到一部分时，筛选为空只说明已读到的部分里没有（上方状态行给出重试）。
      // 筛选结果也包含已结束任务：那一路在读、读失败或还有没取回的页，同样不能下结论。
      const incomplete = mergeIncomplete(
        collectionIncomplete(tasks),
        closedIncomplete(closedTasks),
      );
      return incomplete ? (
        <IncompleteEmpty
          loading={incomplete.reading}
          error={incomplete.error}
          found={v.noMatchFound}
          scope={t.common.scopeTasks}
        />
      ) : (
        <Empty title={v.emptyTitle} text={v.emptyText} />
      );
    }
    if (view === "board") {
      const columns = [
        [v.board.notStarted, ["BACKLOG", "READY"]],
        [v.board.inProgress, ["CLAIMED", "IN_PROGRESS"]],
        [v.board.blocked, ["BLOCKED", "WAITING_USER", "WAITING_AGENT"]],
        [v.board.done, ["VERIFYING", "DONE"]],
      ] as const;
      return (
        <div className="atm-board">
          {columns.map(([label, states]) => (
            <section className="atm-column" key={label}>
              <div className="atm-column-head">
                <span>{label}</span>
                <span className="atm-key">
                  {
                    filteredTasks.filter((task: any) => states.includes(task.status as never))
                      .length
                  }
                </span>
              </div>
              {filteredTasks
                .filter((task: any) => states.includes(task.status as never))
                .map((task: any) => (
                  <button
                    className="atm-task-card"
                    key={task.id}
                    onClick={() => onOpenTask(task.key)}
                  >
                    <div className="atm-row-title">{task.title}</div>
                    <div className="atm-row-sub">
                      {task.key} · {Math.round(task.progress ?? 0)}%
                    </div>
                  </button>
                ))}
            </section>
          ))}
        </div>
      );
    }
    if (view === "tree") {
      const row = (task: any, depth: number): ReactNode => (
        <button
          key={task.id}
          className="atm-tree-row"
          style={{
            width: "100%",
            paddingLeft: 12 + depth * 22,
            borderTop: 0,
            borderRight: 0,
            borderLeft: 0,
            background: "transparent",
            textAlign: "left",
          }}
          onClick={() => onOpenTask(task.key)}
        >
          <GitBranch size={15} />
          <span className="atm-key">{task.key}</span>
          <span className="atm-row-title" style={{ flex: 1 }}>
            {task.title}
          </span>
          {task.discoveredFrom ? (
            <span className="atm-badge" title={v.discoveredFromTitle(task.discoveredFrom)}>
              {v.discoveredFrom(task.discoveredFrom)}
            </span>
          ) : null}
          {task.discoveredCount ? (
            <span className="atm-badge" title={v.discoveredTitle(task.discoveredCount)}>
              {v.discovered(task.discoveredCount)}
            </span>
          ) : null}
          <Status value={task.status} />
        </button>
      );
      return (
        <div className="atm-tree">
          {taskTreeRows(filteredTasks).map(({ task, depth }) => row(task, depth))}
        </div>
      );
    }
    return (
      <table className="atm-table">
        {/* 比例定死，窗口变窄时一起等比缩，而不是让任务列把别人挤没。
            数值按 1366 宽下的实测下限定：可排序表头自带图标，「更新时间」表头
            本身就要 76px、「优先级」要 65px，比单元格文本更吃宽度。
            状态与层级按英文定（T-1237）：「Waiting on you」徽章约 105px，加单元格内边距要 130px 上下，
            「Root task」约 70px；9% / 7% 在 1366~1440 宽下会把它们截掉。从任务列与阻塞列匀出来，
            阻塞原因本来就折成两行、超出截断，在任务抽屉里看全文。 */}
        <colgroup>
          <col style={{ width: "25%" }} />
          <col style={{ width: "13%" }} />
          <col style={{ width: "8%" }} />
          <col style={{ width: "11%" }} />
          <col style={{ width: "8%" }} />
          <col style={{ width: "14%" }} />
          <col style={{ width: "7%" }} />
          <col style={{ width: "14%" }} />
        </colgroup>
        <thead>
          <tr>
            <ProjectTaskSortHeader
              field="task"
              label={v.column.task}
              sort={taskSort}
              onSort={onTaskSort}
            />
            <ProjectTaskSortHeader
              field="status"
              label={v.column.status}
              sort={taskSort}
              onSort={onTaskSort}
            />
            <ProjectTaskSortHeader
              field="priority"
              label={v.column.priority}
              sort={taskSort}
              onSort={onTaskSort}
            />
            <th>{v.column.assignee}</th>
            <th>{v.column.level}</th>
            <th>{v.column.blocker}</th>
            <th>{v.column.progress}</th>
            <ProjectTaskSortHeader
              field="updatedAt"
              label={v.column.updatedAt}
              sort={taskSort}
              onSort={onTaskSort}
            />
          </tr>
        </thead>
        <tbody>{sortedTasks.map(taskRow)}</tbody>
        {closedRows.length ? (
          <tbody className="atm-closed-tasks">
            <tr className="atm-table-section">
              <th colSpan={8} scope="rowgroup">
                {v.closed.title}
                {closedTasks ? (
                  <span className="atm-row-sub">
                    {v.closed.shown(closedRows.length, closedTasks.total)}
                  </span>
                ) : null}
              </th>
            </tr>
            {closedRows.map(taskRow)}
          </tbody>
        ) : null}
      </table>
    );
  };
  const taskRow = (task: any) => (
    <tr
      key={task.id}
      {...taskRowInteractionProps(t.common.openTaskAria(task.key, task.title), () =>
        onOpenTask(task.key),
      )}
    >
      <td>
        <div className="atm-row-title">{task.title}</div>
        <span className="atm-key">{task.key}</span>
      </td>
      <td>
        <Status value={task.status} />
      </td>
      <td>{priorityLabel(task.priority, i18n)}</td>
      <td>
        {task.assigneeAgentId === "USER"
          ? t.common.desktopUser
          : (task.assigneeAgentId ?? v.unassigned)}
      </td>
      <td className="atm-key">{task.parentId ? v.subtask : v.rootTask}</td>
      <td>
        <span className="atm-cell-wrap">{task.blockedReason || task.waitingFor || "—"}</span>
      </td>
      <td className="atm-key">{Math.round(task.progress ?? 0)}%</td>
      <td title={formatTime(task.updatedAt, i18n)}>{formatTime(task.updatedAt, i18n)}</td>
    </tr>
  );
  const showsTasks = view === "list" || view === "board" || view === "tree";
  const remainingClosed = closedTasks
    ? Math.max(0, closedTasks.total - closedTasks.items.length)
    : 0;
  return (
    <>
      {/* 全部读完且没出错时不再显示「已加载 N 项，已全部加载」：那是噪声，不是信息。 */}
      {tasks.error || tasks.isFetchingNextPage ? (
        <CursorLoadStatus
          loadedCount={tasks.loadedCount}
          hasMore={tasks.hasMore}
          loading={tasks.isFetchingNextPage}
          error={tasks.error}
          onRetry={() => void tasks.retry()}
        />
      ) : null}
      <section
        className="atm-panel"
        role="tabpanel"
        id="project-task-panel"
        aria-labelledby={`project-task-tab-${view}`}
      >
        {content()}
        {showsTasks && closedTasks && (closedTasks.hasMore || closedTasks.error) ? (
          <div className="atm-closed-more">
            {closedTasks.error ? (
              <span className="atm-inline-error" role="alert">
                {v.closed.failed}
              </span>
            ) : (
              <span className="atm-row-sub">{v.closed.remaining(remainingClosed)}</span>
            )}
            <button
              className="atm-button"
              type="button"
              disabled={closedTasks.isFetchingMore}
              onClick={closedTasks.loadMore}
            >
              {closedTasks.isFetchingMore
                ? v.closed.loading
                : closedTasks.error
                  ? t.common.retry
                  : v.closed.loadMore}
            </button>
          </div>
        ) : null}
      </section>
    </>
  );
}

function closedIncomplete(
  closed: RecentClosedTasks | undefined,
): { reading: boolean; error: boolean } | null {
  if (!closed) return null;
  const reading = closed.isLoading || closed.isFetchingMore;
  if (!reading && !closed.error && !closed.hasMore) return null;
  return { reading, error: Boolean(closed.error) };
}

function mergeIncomplete(
  ...parts: Array<{ reading: boolean; error: boolean } | null>
): { reading: boolean; error: boolean } | null {
  const present = parts.filter((part) => part !== null);
  if (!present.length) return null;
  return {
    reading: present.some((part) => part.reading),
    error: present.some((part) => part.error),
  };
}
