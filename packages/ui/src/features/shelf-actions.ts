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
export function shelfOrder(
  tasks: ShelfTask[],
  action: ShelfAction,
  open: ShelfNode[] = tasks,
): ShelfTask[] {
  const byId = new Map(open.map((task) => [task.id, task]));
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

/** 全部没结束的任务里的一条；勾选时要顺着父子关系走，没搁置的也得在。 */
export type ShelfNode = Pick<ShelfTask, "project" | "id" | "key" | "parentId"> & {
  shelvedAt?: string | null;
};

/**
 * 勾上一条就带上它下面搁置着的；去掉一条，下面的和上面的一起去掉。恢复、完成一个父任务本来就带着整条线，
 * 勾选如实反映会动到哪些。项目的副本里内部编号相同，只在自己的项目里找。
 */
export function toggleLine(
  open: ShelfNode[],
  picked: ReadonlySet<string>,
  task: ShelfNode,
): Set<string> {
  const mine = open.filter((row) => row.project === task.project);
  const walk = (step: (row: ShelfNode) => ShelfNode[]) => {
    const seen = new Set([task]);
    for (const row of seen) for (const next of step(row)) seen.add(next);
    return seen;
  };
  const below = walk((row) => mine.filter((child) => child.parentId === row.id));
  const next = new Set(picked);
  if (picked.has(task.key)) {
    const above = walk((row) => mine.filter((parent) => parent.id === row.parentId));
    for (const row of [...below, ...above]) next.delete(row.key);
  } else {
    for (const row of below) if (row === task || row.shelvedAt) next.add(row.key);
  }
  return next;
}

/** 逐条处置：哪条没成只记哪条，成了的不回滚。 */
export async function runShelfAction(
  client: AyanamiClient,
  action: ShelfAction,
  tasks: ShelfTask[],
  reason?: string,
  open: ShelfNode[] = tasks,
): Promise<ShelfOutcome> {
  const related = (project: string) => open.filter((row) => row.project === project);
  const queues = [...new Set(tasks.map((task) => task.project))].map((project) =>
    shelfOrder(
      tasks.filter((task) => task.project === project),
      action,
      related(project),
    ),
  );
  const outcome: ShelfOutcome = { done: 0, failed: [] };
  const worker = async () => {
    for (let queue = queues.shift(); queue; queue = queues.shift()) {
      // 上面各层的版本都随着这一批里的完成变了。
      const byId = new Map(related(queue[0]!.project).map((row) => [row.id, row]));
      const settled = new Set<string>();
      const settle = (task: ShelfTask) => {
        for (
          let parent = byId.get(task.parentId ?? "");
          parent && !settled.has(parent.id);
          parent = byId.get(parent.parentId ?? "")
        )
          settled.add(parent.id);
      };
      for (const task of queue) {
        try {
          let version = Number(task.version);
          // 它的子任务刚在这一批里完成：版本变了，或者已经跟着自动完成。
          if (action === "complete" && settled.has(task.id)) {
            const now = await client.tasks.getForUi(task.project, task.key);
            if (now.status === "DONE") {
              outcome.done += 1;
              settle(task);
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
                // 旧任务多半还挂着早就断线的会话的领取；领取还没过期的照样会被拒绝。
                ...(action === "complete" ? { takeoverStale: true } : {}),
                ...(action === "cancel" ? { cancelReason: reason ?? "" } : {}),
              },
            ],
          });
          outcome.done += 1;
          settle(task);
        } catch (error) {
          outcome.failed.push({ task, error });
        }
      }
    }
  };
  await Promise.all(Array.from({ length: PROJECTS_AT_ONCE }, worker));
  return outcome;
}
