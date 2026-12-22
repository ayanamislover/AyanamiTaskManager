/** GitHub check-runs 接口里用到的字段。 */
export type CheckRun = {
  status: string;
  conclusion: string | null;
  started_at: string | null;
  completed_at: string | null;
};

/**
 * 一个提交上名为 verify 的检查能不能算绿：全部跑完，而且最近开始的那次是 success。
 * 没有记录不算绿：提交没推上去、没开 PR、CI 还没跑到 verify 时都是空的。
 */
export function ciVerdict(runs: readonly CheckRun[]): { green: boolean; detail: string } {
  if (runs.length === 0) return { green: false, detail: "没有 verify 的记录" };
  const running = runs.find((run) => run.status !== "completed");
  if (running)
    return { green: false, detail: `verify 还没跑完（${running.status}，${running.started_at}）` };
  const at = (run: CheckRun) => `${run.started_at} ${run.completed_at}`;
  const latest = runs.reduce((a, b) => (at(b) > at(a) ? b : a));
  return {
    green: latest.conclusion === "success",
    detail: `最近一次 verify 是 ${latest.conclusion}（${latest.completed_at}）`,
  };
}
