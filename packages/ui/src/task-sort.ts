export type ProjectTaskSortField = "task" | "priority" | "status" | "updatedAt";
export type ProjectTaskSortDirection = "asc" | "desc";
export type ProjectTaskSort = {
  field: ProjectTaskSortField;
  direction: ProjectTaskSortDirection;
};

export const DEFAULT_PROJECT_TASK_SORT: ProjectTaskSort = {
  field: "task",
  direction: "desc",
};

type ProjectTaskSortTarget = {
  key?: string | null;
  localNo?: number | null;
  /** 同步过的项目里不是原机器建的任务才有：段机器号（localNo 是机器内序号）。 */
  site?: number | null;
  priority?: string | null;
  status?: string | null;
  updatedAt?: string | null;
};

const priorityRank: Record<string, number> = {
  LOW: 0,
  NORMAL: 1,
  HIGH: 2,
  CRITICAL: 3,
};

const statusRank: Record<string, number> = {
  BACKLOG: 0,
  READY: 1,
  CLAIMED: 2,
  IN_PROGRESS: 3,
  BLOCKED: 4,
  WAITING_USER: 5,
  WAITING_AGENT: 6,
  VERIFYING: 7,
  DONE: 8,
  CANCELLED: 9,
};

export function toggleProjectTaskSort(
  current: ProjectTaskSort | null,
  field: ProjectTaskSortField,
): ProjectTaskSort {
  if (current?.field !== field) return { field, direction: "desc" };
  return { field, direction: current.direction === "desc" ? "asc" : "desc" };
}

export function sortProjectTasks<T extends ProjectTaskSortTarget>(
  tasks: readonly T[],
  sort: ProjectTaskSort | null,
): T[] {
  if (!sort) return [...tasks];
  return tasks
    .map((task, index) => ({ task, index }))
    .sort((left, right) => {
      const compared = compareTaskField(left.task, right.task, sort.field);
      if (compared === 0) return left.index - right.index;
      return sort.direction === "asc" ? compared : -compared;
    })
    .map(({ task }) => task);
}

function compareTaskField(
  left: ProjectTaskSortTarget,
  right: ProjectTaskSortTarget,
  field: ProjectTaskSortField,
): number {
  if (field === "task")
    return taskSite(left) - taskSite(right) || taskNumber(left) - taskNumber(right);
  if (field === "updatedAt") {
    const leftTime = Date.parse(left.updatedAt ?? "");
    const rightTime = Date.parse(right.updatedAt ?? "");
    if (Number.isNaN(leftTime) || Number.isNaN(rightTime)) {
      if (Number.isNaN(leftTime) && Number.isNaN(rightTime)) return 0;
      return Number.isNaN(leftTime) ? -1 : 1;
    }
    return leftTime - rightTime;
  }
  const ranks = field === "priority" ? priorityRank : statusRank;
  return (ranks[left[field] ?? ""] ?? -1) - (ranks[right[field] ?? ""] ?? -1);
}

/** 原机器的任务（没有 site）排在各机器的任务前面；从未同步的项目都没有 site，只按编号排。 */
function taskSite(task: ProjectTaskSortTarget): number {
  return typeof task.site === "number" && Number.isSafeInteger(task.site) ? task.site : -1;
}

/**
 * 编号以服务给的 `localNo`（同步过的项目里是机器内序号，配合 `site`）为准，不读任务键。
 * 没有 `localNo` 的回退只为 2.x 留下的数据形状：只认原来的写法末尾的 `-T-<数字>`；带 `~` 的
 * （`~` 后缀、`CODE~<ULID>` 完整 ID）不解析，按 -1 排。机器段写法在这里只能取到段内序号，原生服务
 * 总会给 `localNo` 与 `site`，不会走到这里。
 */
function taskNumber(task: ProjectTaskSortTarget): number {
  if (typeof task.localNo === "number" && Number.isSafeInteger(task.localNo)) return task.localNo;
  if (task.key?.includes("~")) return -1;
  const match = /-T-(\d+)$/u.exec(task.key ?? "");
  if (!match) return -1;
  const parsed = Number(match[1]);
  return Number.isSafeInteger(parsed) ? parsed : -1;
}
