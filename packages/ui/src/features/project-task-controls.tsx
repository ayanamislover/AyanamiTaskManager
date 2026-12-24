import { useCallback, useState, useSyncExternalStore } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { CaretDownIcon as CaretDown } from "@phosphor-icons/react/dist/icons/CaretDown";
import { CheckSquareIcon as CheckSquare } from "@phosphor-icons/react/dist/icons/CheckSquare";
import { ClockCounterClockwiseIcon as ClockCounterClockwise } from "@phosphor-icons/react/dist/icons/ClockCounterClockwise";
import { KanbanIcon as Kanban } from "@phosphor-icons/react/dist/icons/Kanban";
import { ListBulletsIcon as ListBullets } from "@phosphor-icons/react/dist/icons/ListBullets";
import { RowsIcon as Rows } from "@phosphor-icons/react/dist/icons/Rows";
import { useDialogs } from "../components/atm-dialogs.js";
import { AtmSelect } from "../components/atm-select.js";
import { MutationErrorAlert } from "../components/async-state.js";
import { moveRovingFocus } from "../components/keyboard-interactions.js";
import type { Notify } from "../contracts.js";
import { useT } from "../i18n/index.js";
import {
  DEFAULT_PROJECT_TASK_SORT,
  sortProjectTasks,
  toggleProjectTaskSort,
  type ProjectTaskSort,
  type ProjectTaskSortField,
} from "../task-sort.js";

export type ProjectTaskView = "list" | "board" | "timeline" | "tree" | "records";

/** 视图标签的文字按 `value` 从目录 `tasks.controls.views` 取。 */
const PROJECT_TASK_VIEWS = [
  { value: "list", Icon: ListBullets },
  { value: "board", Icon: Kanban },
  { value: "timeline", Icon: ClockCounterClockwise },
  { value: "tree", Icon: Rows },
  { value: "records", Icon: CheckSquare },
] as const;

export type ProjectTaskFilters = {
  status: string;
  assignee: string;
  milestone: string;
  blockedOnly: boolean;
  progressSource: string;
};

export const EMPTY_PROJECT_TASK_FILTERS: ProjectTaskFilters = {
  status: "",
  assignee: "",
  milestone: "",
  blockedOnly: false,
  progressSource: "",
};

/** 状态筛选里的「已搁置」：不是任务状态，是另一个维度。 */
export const SHELVED_FILTER = "SHELVED";

export function filterProjectTasks(tasks: any[], filters: ProjectTaskFilters): any[] {
  return tasks.filter((task: any) => {
    // 搁置的平时不列，选了「已搁置」才只列它们（ATM-T-1336）。
    if (Boolean(task.shelvedAt) !== (filters.status === SHELVED_FILTER)) return false;
    if (filters.status && filters.status !== SHELVED_FILTER && task.status !== filters.status)
      return false;
    if (filters.assignee && task.assigneeAgentId !== filters.assignee) return false;
    if (filters.milestone && task.milestoneId !== filters.milestone) return false;
    if (filters.blockedOnly && !task.blockedReason && task.status !== "BLOCKED") return false;
    if (filters.progressSource && task.progressSource !== filters.progressSource) return false;
    return true;
  });
}

/**
 * 未结束任务按表头排序；已结束任务单独成组，保持「最近结束在前」的顺序，不参与表头排序，
 * 否则按状态或优先级一排，几百个已完成任务会和进行中的任务交错在一起。
 */
/**
 * 层级视图要显示的行，按父子顺序排开。
 *
 * 列表默认只取未结束任务加最近结束的几项，所以父任务可能不在当前数据里。
 * 「从 parentId === null 往下递归」会让这些子任务整个消失——数据还在，界面上没有。
 * 找不到父节点的一律当根节点显示；成环时靠 visited 兜底，不无限递归。
 */
export function taskTreeRows(tasks: any[]): Array<{ task: any; depth: number }> {
  const byParent = new Map<string | null, any[]>();
  const ids = new Set(tasks.map((task: any) => task.id));
  for (const task of tasks) {
    const parentId = task.parentId ?? null;
    const anchor = parentId !== null && ids.has(parentId) ? parentId : null;
    const siblings = byParent.get(anchor);
    if (siblings) siblings.push(task);
    else byParent.set(anchor, [task]);
  }
  const rows: Array<{ task: any; depth: number }> = [];
  const visited = new Set<string>();
  const walk = (parentId: string | null, depth: number): void => {
    // 每个任务只挂在一个父节点下，递归不会重复到达；成环的那些从 null 根本走不到，
    // 由下面的兜底补齐，所以这里不需要再判一次 visited。
    for (const task of byParent.get(parentId) ?? []) {
      visited.add(task.id);
      rows.push({ task, depth });
      walk(task.id, depth + 1);
    }
  };
  walk(null, 0);
  // 只在环里的任务谁都到不了，补在末尾，仍然不丢。
  for (const task of tasks) {
    if (visited.has(task.id)) continue;
    visited.add(task.id);
    rows.push({ task, depth: 0 });
  }
  return rows;
}

export function projectTaskGroups(
  openTasks: any[],
  closedTasks: any[],
  filters: ProjectTaskFilters,
  taskSort: ProjectTaskSort,
) {
  // 两次读取之间刚结束的任务可能同时出现在两边，以已结束那边为准。
  const closedKeys = new Set(closedTasks.map((task: any) => task.key));
  const allTasks = [...openTasks.filter((task: any) => !closedKeys.has(task.key)), ...closedTasks];
  const filteredTasks = filterProjectTasks(allTasks, filters);
  return {
    allTasks,
    filteredTasks,
    sortedTasks: sortProjectTasks(
      filteredTasks.filter((task: any) => !closedKeys.has(task.key)),
      taskSort,
    ),
    closedRows: filteredTasks.filter((task: any) => closedKeys.has(task.key)),
  };
}

/**
 * 当前选的视图（列表 / 看板 / …），所有项目页共用一份。项目页按项目各自挂载，切项目时
 * 筛选和排序都该重置——里程碑、负责人本来就是按项目的；但看板看惯了，换个项目不该被
 * 打回列表。做成订阅而不是「挂载时读一次」：切项目的等待窗口里前后台同时挂着两页，
 * 两个实例读的必须是同一份偏好，换上来的那页才和用户最后选的一致。
 */
let sharedProjectTaskView: ProjectTaskView = "list";
const projectTaskViewListeners = new Set<() => void>();

function subscribeProjectTaskView(listener: () => void): () => void {
  projectTaskViewListeners.add(listener);
  return () => projectTaskViewListeners.delete(listener);
}

function setSharedProjectTaskView(next: ProjectTaskView): void {
  if (next === sharedProjectTaskView) return;
  sharedProjectTaskView = next;
  for (const listener of projectTaskViewListeners) listener();
}

const readProjectTaskView = () => sharedProjectTaskView;

export function useProjectTaskViewState(openTasks: any[], closedTasks: any[] = []) {
  const view = useSyncExternalStore(
    subscribeProjectTaskView,
    readProjectTaskView,
    readProjectTaskView,
  );
  const setView = useCallback((next: ProjectTaskView) => setSharedProjectTaskView(next), []);
  const [filters, setFilters] = useState<ProjectTaskFilters>(EMPTY_PROJECT_TASK_FILTERS);
  const [taskSort, setTaskSort] = useState<ProjectTaskSort>(DEFAULT_PROJECT_TASK_SORT);
  const groups = projectTaskGroups(openTasks, closedTasks, filters, taskSort);
  return {
    view,
    setView,
    filters,
    setFilters,
    taskSort,
    ...groups,
    /**
     * 已结束任务必须全部取回的两种情况：用户明确要看已完成/已取消，
     * 以及层级视图——父任务缺一个，它下面整棵子树就没了。
     */
    wantsAllClosed: filters.status === "DONE" || filters.status === "CANCELLED" || view === "tree",
    onTaskSort: (field: ProjectTaskSortField) =>
      setTaskSort((current) => toggleProjectTaskSort(current, field)),
  };
}

function ProjectTaskFilterBar({
  client,
  project,
  tasks,
  value,
  onChange,
  notify,
}: {
  client: AyanamiClient;
  project: string;
  tasks: any[];
  value: ProjectTaskFilters;
  onChange: (value: ProjectTaskFilters) => void;
  notify: Notify;
}) {
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const t = useT();
  const c = t.tasks.controls;
  const [selected, setSelected] = useState("");
  const views = useQuery({
    queryKey: ["saved-views", project],
    queryFn: () => client.savedViews.list(project),
  });
  const milestones = useQuery({
    queryKey: ["milestones", project],
    queryFn: () => client.projects.milestones(project),
  });
  const create = useMutation({
    mutationFn: (name: string) =>
      client.savedViews.create({
        scope: "PROJECT",
        project,
        name,
        query: value,
        sort: { field: "priority", direction: "desc" },
      }),
    onSuccess: async (created) => {
      await queryClient.invalidateQueries({ queryKey: ["saved-views", project] });
      setSelected(String(created.id));
      notify(c.notifySaved);
    },
  });
  const remove = useMutation({
    mutationFn: (view: any) => client.savedViews.remove(String(view.id), Number(view.version)),
    onSuccess: async () => {
      setSelected("");
      await queryClient.invalidateQueries({ queryKey: ["saved-views", project] });
      notify(c.notifyDeleted);
    },
  });
  const chosen = views.data?.find((view) => view.id === selected);
  const patch = (next: Partial<ProjectTaskFilters>) => onChange({ ...value, ...next });
  const assignees = [
    ...new Set(
      tasks.map((task) => task.assigneeAgentId).filter((entry): entry is string => Boolean(entry)),
    ),
  ];
  return (
    <div className="atm-filterbar">
      <AtmSelect
        ariaLabel={c.savedViews}
        value={selected}
        options={[
          { value: "", label: c.savedViews },
          ...(views.data ?? []).map((view) => ({ value: String(view.id), label: view.name })),
        ]}
        onChange={(id) => {
          setSelected(id);
          const view = views.data?.find((candidate) => candidate.id === id);
          if (view)
            onChange({
              ...EMPTY_PROJECT_TASK_FILTERS,
              ...(view.query as Partial<ProjectTaskFilters>),
            });
        }}
      />
      <AtmSelect
        ariaLabel={c.statusFilter}
        value={value.status}
        options={[
          { value: "", label: c.allStatuses },
          // 工作项的全部状态，顺序与目录 `status.workItem` 一致。
          ...Object.entries(t.status.workItem).map(([key, label]) => ({ value: key, label })),
          { value: SHELVED_FILTER, label: c.shelved },
        ]}
        onChange={(status) => patch({ status })}
      />
      <AtmSelect
        ariaLabel={c.assigneeFilter}
        className="wide"
        value={value.assignee}
        options={[
          { value: "", label: c.allAssignees },
          ...assignees.map((agent) => ({
            value: agent,
            label: agent === "USER" ? t.common.desktopUser : agent,
          })),
        ]}
        onChange={(assignee) => patch({ assignee })}
      />
      <AtmSelect
        ariaLabel={c.milestoneFilter}
        className="medium"
        value={value.milestone}
        options={[
          { value: "", label: c.allMilestones },
          ...(milestones.data ?? []).map((milestone) => ({
            value: String(milestone.id),
            label: milestone.title,
          })),
        ]}
        onChange={(milestone) => patch({ milestone })}
      />
      <AtmSelect
        ariaLabel={c.progressSourceFilter}
        className="medium"
        value={value.progressSource}
        options={[
          { value: "", label: c.allProgressSources },
          ...Object.entries(t.status.progressSource).map(([key, label]) => ({
            value: key,
            label,
          })),
        ]}
        onChange={(progressSource) => patch({ progressSource })}
      />
      <label className="atm-filter atm-filter-check">
        <input
          type="checkbox"
          checked={value.blockedOnly}
          onChange={(event) => patch({ blockedOnly: event.target.checked })}
        />
        {c.blockedOnly}
      </label>
      <button
        className="atm-button"
        onClick={async () => {
          const name = await dialogs.prompt({
            title: c.saveView.title,
            label: c.saveView.label,
            placeholder: c.saveView.placeholder,
            confirmLabel: c.saveView.confirm,
            maxLength: 80,
          });
          if (name !== null) create.mutate(name);
        }}
      >
        {c.saveCurrent}
      </button>
      {chosen ? (
        <button
          className="atm-button danger"
          disabled={remove.isPending}
          onClick={() => remove.mutate(chosen)}
        >
          {c.deleteView}
        </button>
      ) : null}
      {Object.values(value).some(Boolean) ? (
        <button
          className="atm-button"
          onClick={() => {
            setSelected("");
            onChange(EMPTY_PROJECT_TASK_FILTERS);
          }}
        >
          {c.clearFilters}
        </button>
      ) : null}
      <MutationErrorAlert errors={[create.error, remove.error]} />
    </div>
  );
}

export function ProjectTaskControls({
  client,
  project,
  tasks,
  view,
  onViewChange,
  filters,
  onFiltersChange,
  notify,
}: {
  client: AyanamiClient;
  project: string;
  tasks: any[];
  view: ProjectTaskView;
  onViewChange: (view: ProjectTaskView) => void;
  filters: ProjectTaskFilters;
  onFiltersChange: (filters: ProjectTaskFilters) => void;
  notify: Notify;
}) {
  const t = useT();
  return (
    <>
      <div className="atm-toolbar">
        <div className="atm-tabs" role="tablist" aria-label={t.tasks.controls.viewsAria}>
          {PROJECT_TASK_VIEWS.map(({ value, Icon }, index) => (
            <button
              key={value}
              id={`project-task-tab-${value}`}
              role="tab"
              aria-selected={view === value}
              aria-controls="project-task-panel"
              tabIndex={view === value ? 0 : -1}
              onClick={() => onViewChange(value)}
              onKeyDown={(event) =>
                moveRovingFocus(event, {
                  selector: '[role="tab"]',
                  index,
                  count: PROJECT_TASK_VIEWS.length,
                  onMove: (next) => onViewChange(PROJECT_TASK_VIEWS[next]!.value),
                })
              }
            >
              <Icon size={15} /> {t.tasks.controls.views[value]}
            </button>
          ))}
        </div>
      </div>
      {!new Set(["timeline", "records"]).has(view) ? (
        <ProjectTaskFilterBar
          client={client}
          project={project}
          tasks={tasks}
          value={filters}
          onChange={onFiltersChange}
          notify={notify}
        />
      ) : null}
    </>
  );
}

export function ProjectTaskSortHeader({
  field,
  label,
  sort,
  onSort,
}: {
  field: ProjectTaskSortField;
  label: string;
  sort: ProjectTaskSort | null;
  onSort: (field: ProjectTaskSortField) => void;
}) {
  const t = useT();
  const c = t.tasks.controls;
  const active = sort?.field === field;
  return (
    <th aria-sort={active ? (sort.direction === "asc" ? "ascending" : "descending") : undefined}>
      <button
        className="atm-table-sort"
        data-active={active ? "true" : "false"}
        data-direction={active ? sort.direction : undefined}
        aria-label={c.sortAria(label)}
        title={active ? c.sortCurrent(sort.direction === "asc") : c.sortHint}
        onClick={() => onSort(field)}
      >
        <span>{label}</span>
        <CaretDown size={13} weight="bold" aria-hidden="true" />
      </button>
    </th>
  );
}
