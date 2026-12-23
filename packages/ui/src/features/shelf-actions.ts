import type { AyanamiClient } from "@ayanami-task/client";

export type ShelfAction = "unshelve" | "complete" | "cancel";

export type ShelfTask = {
  project: string;
  id: string;
  key: string;
  title: string;
  status: string;
  version: number;
  updatedAt: string;
  parentId?: string | null;
};

export type ShelfOutcome = {
  done: number;
  failed: Array<{ task: ShelfTask; error: unknown }>;
};

/** 同时处理几个项目；同一个项目里一条一条来，父子之间才有先后。 */
const PROJECTS_AT_ONCE = 4;

/**
 * 选中的任务里父子都有时的先后：完成从最里层开始（父任务要等子任务都结束），
 * 取消从最外层开始（先动子任务会推高父任务的版本，父任务那条就冲突了）。
 */
export function shelfOrder(tasks: ShelfTask[], action: ShelfAction): ShelfTask[] {
  const byId = new Map(tasks.map((task) => [task.id, task]));
  const depth = (task: ShelfTask): number => {
    let level = 0;
    const seen = new Set([task.id]);
    for (
      let parent = byId.get(task.parentId ?? "");
      parent && !seen.has(parent.id);
      parent = byId.get(parent.parentId ?? "")
    ) {
      seen.add(parent.id);
      level += 1;
    }
    return level;
  };
  const sign = action === "complete" ? -1 : 1;
  return [...tasks].sort((left, right) => sign * (depth(left) - depth(right)));
}

/**
 * 勾上一条就带上它下面搁置着的，去掉一条就连上面的一起去掉：恢复、完成一个父任务本来就带着整条线，
 * 勾选如实反映会动到哪些。
 */
export function toggleLine(
  all: ShelfTask[],
  picked: ReadonlySet<string>,
  task: ShelfTask,
): Set<string> {
  const next = new Set(picked);
  const adding = !picked.has(task.key);
  const seen = new Set<string>();
  const queue = [task];
  for (let row = queue.pop(); row; row = queue.pop()) {
    if (seen.has(row.id)) continue;
    seen.add(row.id);
    if (adding) next.add(row.key);
    else next.delete(row.key);
    const { id, parentId } = row;
    queue.push(...all.filter((other) => (adding ? other.parentId === id : other.id === parentId)));
  }
  return next;
}

/** 逐条处置：哪条没成只记哪条，成了的不回滚。 */
export async function runShelfAction(
  client: AyanamiClient,
  action: ShelfAction,
  tasks: ShelfTask[],
  reason?: string,
): Promise<ShelfOutcome> {
  const queues = [...new Set(tasks.map((task) => task.project))].map((project) =>
    shelfOrder(
      tasks.filter((task) => task.project === project),
      action,
    ),
  );
  const outcome: ShelfOutcome = { done: 0, failed: [] };
  const worker = async () => {
    for (let queue = queues.shift(); queue; queue = queues.shift()) {
      const settled = new Set<string>();
      for (const task of queue) {
        try {
          let version = Number(task.version);
          // 它的子任务刚在这一批里完成：版本变了，或者已经跟着自动完成。
          if (action === "complete" && settled.has(task.id)) {
            const now = await client.tasks.getForUi(task.project, task.key);
            if (now.status === "DONE") {
              outcome.done += 1;
              if (task.parentId) settled.add(task.parentId);
              continue;
            }
            version = Number(now.version);
          }
          await client.tasks.patchAsUser(task.project, {
            opId: `ui-shelf-${crypto.randomUUID()}`,
            items: [
              {
                taskKey: task.key,
                operation: action,
                ...(action === "unshelve" ? {} : { expectedVersion: version }),
                // 旧任务多半还挂着早就断线的会话的领取；在线会话正领着的照样会被拒绝。
                ...(action === "complete" ? { takeoverStale: true } : {}),
                ...(action === "cancel" ? { cancelReason: reason ?? "" } : {}),
              },
            ],
          });
          outcome.done += 1;
          if (task.parentId) settled.add(task.parentId);
        } catch (error) {
          outcome.failed.push({ task, error });
        }
      }
    }
  };
  await Promise.all(Array.from({ length: PROJECTS_AT_ONCE }, worker));
  return outcome;
}
