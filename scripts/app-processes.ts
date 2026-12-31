export type AppProcess = { imageName: string; pid: number };

// tasklist /fo csv /nh 的每行形如：
//   "AyanamiTaskManager.exe","972","Console","1","123,456 K"
// 没有匹配时它打印的是一句本地化提示（中文「信息: 没有运行的任务…」/英文 INFO:），
// 不带引号，所以只认以引号开头的行，避免把提示语当成一个进程。
export function parseTasklistCsv(stdout: string): AppProcess[] {
  const processes: AppProcess[] = [];
  for (const line of stdout.split(/\r?\n/u)) {
    const matched = /^"([^"]+)","(\d+)"/u.exec(line.trim());
    if (!matched) continue;
    processes.push({ imageName: matched[1]!, pid: Number(matched[2]) });
  }
  return processes;
}

// 只报「有进程在跑」等于没说：把 PID 和怎么处理一起说出来。
export function describeAppProcesses(processes: AppProcess[]): string {
  if (processes.length === 0) return "";
  const pids = processes.map((process) => process.pid).join("、");
  return (
    `${processes.length} 个 ${processes[0]!.imageName} 仍在运行（PID ${pids}）。` +
    "先从托盘退出 ATM，退不掉就结束上列 PID，再重跑发布验收。"
  );
}
