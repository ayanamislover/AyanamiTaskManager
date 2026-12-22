/** overview：总览、「等你处理」、跨项目任务表（活动任务 / 阻塞与等待）与临时任务页（ADR-018 第 7 节第 1 批）。 */
export const overview = {
  title: "总览",
  loadingDescription: "项目状态、阻塞和最近变化集中在这里。",
  stats: {
    aria: "概况",
    activeProjects: "进行中项目",
    activeTasks: "进行中任务",
    blocked: "受阻",
    waiting: "等待",
    agents: "在线 Agent",
    sequence: (sequence: number) => `seq ${sequence}`,
  },
  attention: {
    title: "项目提醒",
    /** 下面几条的第一个参数都是项目名。 */
    overdue: (project: string, count: number) => `${project} 有 ${count} 项超期`,
    staleClaims: (project: string, count: number) => `${project} 有 ${count} 个过期 Agent 领取`,
    unowned: (project: string, count: number) => `${project} 有 ${count} 个进行中的任务没人在做`,
    migrationFailed: (project: string) => `${project} 数据库迁移失败`,
    restoreRequest: (requestedBy: string, project: string) =>
      `${requestedBy} 请求恢复垃圾箱里的 ${project}，请在项目 → 垃圾箱授权或拒绝`,
    backupFailed: "最近一次自动备份失败，请在设置与数据工具中检查",
  },
  recent: {
    title: "最近变化",
    emptyTitle: "暂无事件",
    emptyText: "创建或更新任务后，变化会出现在这里。",
  },
  quick: {
    title: "临时任务",
    addOrPromote: "添加或晋升",
    refreshFailed: "临时任务刷新失败，下面是上次读到的内容。",
    loadFailed: "临时任务没能读出来。",
    emptyTitle: "没有待处理临时任务",
    emptyText: "适合几分钟内完成、无需拆分的工作。",
    completeAria: (title: string) => `完成 ${title}`,
    completed: "临时任务已完成",
  },
  projects: {
    title: "项目状态",
    emptyTitle: "还没有正式项目",
    emptyText: "从项目页创建第一个项目。",
    noMilestone: "尚未设置里程碑",
    noTargetDate: "无目标日期",
    active: (count: number) => `活动 ${count}`,
    blocked: (count: number) => `阻塞 ${count}`,
    waiting: (count: number) => `等待 ${count}`,
    agents: (count: number) => `Agent ${count}`,
    lastActivity: (time: string) => `最近活动 ${time}`,
  },
  inbox: {
    title: "等你处理",
    kind: {
      BLOCKED: "受阻",
      WAITING_USER: "等你回复",
      VERIFYING: "待验收",
    },
    emptyTitle: "没有等你处理的事",
    emptyText: "受阻、等你回复和待验收的任务会出现在这里。",
    headlineError: "等你处理的事没能全部读出来，可在下方重试。",
    headlineLoading: "正在汇总等你处理的事…",
    headline: (count: number, active: number) => {
      const rest = active ? `${active} 个任务正在推进。` : "眼下没有进行中的任务。";
      return count ? `${count} 件事等你处理，${rest}` : `没有要你处理的事，${rest}`;
    },
  },
  /** 活动任务、阻塞与等待两页：跨全部正式项目的任务表。 */
  across: {
    activeDescription: "所有正式项目中已领取、进行中和待验收的任务。",
    blockedDescription: "集中处理被阻塞、等待用户或等待其他 Agent 的工作。",
    /** 「已读到的部分里……」那句中间的结论。 */
    foundActive: "没有活动任务",
    foundBlocked: "没有阻塞或等待",
    emptyActiveTitle: "没有活动任务",
    emptyBlockedTitle: "没有阻塞或等待",
    emptyActiveText: "任务被领取或开始后会出现在这里。",
    emptyBlockedText: "当前没有需要外部处理的任务。",
    columns: {
      task: "任务",
      project: "项目",
      status: "状态",
      assignee: "负责人",
      progress: "进度",
      updatedAt: "更新时间",
    },
    unassigned: "未分配",
  },
  /** 临时任务页。 */
  quickPage: {
    title: "临时任务",
    description: "一次性、低复杂度工作留在全局注册库，需要持续管理时再晋升为项目。",
    targetAria: "晋升目标项目",
    targetPlaceholder: "选择晋升目标",
    titleAria: "临时任务标题",
    titlePlaceholder: "添加一件临时任务",
    add: "添加",
    emptyTitle: "没有临时任务",
    updated: (time: string) => `更新于 ${time}`,
    promote: "晋升",
    startAria: "开始",
    completeAria: "完成",
    added: "已添加临时任务",
    promoted: (code: string) => `临时任务已晋升到 ${code}`,
  },
};
