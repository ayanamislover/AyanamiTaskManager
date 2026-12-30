import { Fragment, createElement, type ReactNode } from "react";

/** 把几段文字与节点连成一句。用户数据由调用处包成带 `data-user-content` 的节点传进来。 */
const seq = (...parts: ReactNode[]): ReactNode => createElement(Fragment, null, ...parts);
const join = (items: readonly ReactNode[], separator: string): ReactNode[] =>
  items.flatMap((item, i) => (i ? [separator, item] : [item]));
const percent = (n: number | null) => (n === null ? "—" : `${n}%`);

/** timeline：全局时间线与事件行（项目页的时间线视图共用事件行与系统事件开关）。ADR-018 第 7 节第 3 批。 */
export const timeline = {
  showSystem: "显示系统事件",
  global: {
    title: "全局时间线",
    description: "跨项目的最近状态变化。自动备份等系统事件默认隐藏。",
    emptyTitle: "没有全局事件",
    onlySystem: (count: number) => `最近只有 ${count} 条系统事件，勾选「显示系统事件」查看。`,
    emptyText: "项目或临时任务产生变化后会显示在这里。",
  },
  actor: {
    SYSTEM: "系统",
  },
  /** 认不得的事件类型。 */
  fallback: "项目发生变化",
  /**
   * 事件正文（ATM-T-1240）：按事件类型与服务端给的结构化字段 `facts` 拼句子，与 `service/src/read/present.rs`
   * 的句式一一对应。中文界面照旧显示服务端拼好的 `detail`（与 Agent 看到的同一句），这里的中文只是基准；
   * 英文界面用 `en` 的同名条目。参数里的 `ReactNode` 是用户数据（任务标题、Agent 写的说明、业务键……），
   * 原样显示、不翻译。
   */
  sentence: {
    label: (key: ReactNode | null, title: ReactNode | null): ReactNode =>
      title ? seq(key, "「", title, "」") : seq(key),
    undone: (sentence: ReactNode): ReactNode => seq(sentence, "（已被恢复撤销）"),
    work: {
      created: (label: ReactNode, status: ReactNode | null): ReactNode =>
        seq("创建任务 ", label, status ? seq("，初始状态 ", status) : null),
      progressed: (
        label: ReactNode,
        from: number | null,
        to: number | null,
        summary: ReactNode | null,
      ): ReactNode =>
        seq(
          label,
          " 更新进度",
          from !== null || to !== null ? `（${percent(from)} → ${percent(to)}）` : null,
          summary ? seq("：", summary) : null,
        ),
      completed: (label: ReactNode): ReactNode => seq("完成任务 ", label),
      started: (label: ReactNode): ReactNode => seq("开始执行 ", label),
      claimed: (label: ReactNode): ReactNode => seq("领取任务 ", label),
      released: (label: ReactNode): ReactNode => seq("释放任务 ", label),
      verificationRequested: (label: ReactNode): ReactNode => seq("请求验收 ", label),
      waiting: (label: ReactNode, summary: ReactNode | null): ReactNode =>
        seq(label, " 进入等待", summary ? seq("：", summary) : null),
      cancelled: (label: ReactNode): ReactNode => seq("取消任务 ", label),
      reopened: (label: ReactNode): ReactNode => seq("重新打开 ", label),
      replied: (label: ReactNode, text: ReactNode | null): ReactNode =>
        seq("回复 ", label, text ? seq("：", text) : null),
      assigned: (label: ReactNode, computer: ReactNode): ReactNode =>
        seq("把 ", label, " 交给 ", computer),
      unassigned: (label: ReactNode): ReactNode => seq(label, " 不再指定电脑"),
      shelved: (label: ReactNode, until: string | null): ReactNode =>
        seq("搁置 ", label, until ? `，到 ${until}` : null),
      due: (label: ReactNode): ReactNode => seq(label, " 到日子了，已恢复"),
      dueMany: (count: number): ReactNode => `${count} 个搁置的任务到日子了，已恢复`,
      autoShelved: (count: number): ReactNode => `自动搁置 ${count} 个长期没动的任务`,
      unshelved: (label: ReactNode): ReactNode => seq("恢复 ", label),
      moved: (label: ReactNode): ReactNode => seq("移动任务 ", label),
      readied: (label: ReactNode): ReactNode => seq(label, " 从待办转为就绪"),
      relations: (label: ReactNode, changes: readonly ReactNode[]): ReactNode =>
        seq("调整 ", label, " 的关系", changes.length ? seq("：", ...join(changes, "；")) : null),
      dependsOn: (keys: readonly ReactNode[]): ReactNode =>
        keys.length ? seq("前置依赖 ", ...join(keys, "、")) : "前置依赖 清空",
      discoveredFrom: (source: ReactNode | null): ReactNode => seq("来源 ", source ?? "解除"),
      other: (
        label: ReactNode,
        operation: ReactNode | null,
        status: ReactNode | null,
        summary: ReactNode | null,
      ): ReactNode =>
        seq(
          label,
          operation ? seq("（", operation, "）") : null,
          status ? seq("，状态 ", status) : null,
          summary ? seq("：", summary) : null,
        ),
    },
    record: (
      decision: boolean,
      key: ReactNode | null,
      title: ReactNode | null,
      summary: ReactNode | null,
    ): ReactNode =>
      seq(
        decision ? "记录决策" : "新增记录",
        " ",
        key,
        title ? seq("「", title, "」") : null,
        summary ? seq("：", summary) : null,
      ),
    projectUpdate: (summary: ReactNode | null): ReactNode =>
      summary ? seq("项目摘要：", summary) : "项目摘要已更新",
    checklist: (taskKey: ReactNode | null, status: ReactNode | null): ReactNode =>
      seq(
        "验收清单",
        taskKey ? seq("（", taskKey, "）") : null,
        status ? seq("状态变为 ", status) : "已更新",
      ),
    checklistBatch: (taskKey: ReactNode | null, count: number | null): ReactNode =>
      seq(
        "批量更新验收清单",
        taskKey ? seq("（", taskKey, "）") : null,
        count === null ? null : `：${count} 项`,
      ),
    checklistStatus: { TODO: "待办", DOING: "进行中", DONE: "完成", SKIPPED: "跳过" },
    agentJoined: (agent: ReactNode, role: ReactNode | null): ReactNode =>
      seq(agent, " 加入", role ? seq("（", role, "）") : null),
    agentLeft: (agent: ReactNode, summary: ReactNode | null): ReactNode =>
      seq(agent, " 结束会话", summary ? seq("：", summary) : null),
    gitContext: (
      agent: ReactNode,
      branch: ReactNode | null,
      head: ReactNode | null,
      dirty: boolean | null,
    ): ReactNode =>
      seq(
        agent,
        " 的 Git 上下文",
        branch ? seq("：分支 ", branch) : null,
        head ? seq("，HEAD ", head) : null,
        dirty === null ? null : dirty ? "，工作区有改动" : "，工作区干净",
      ),
    backup: (
      scope: ReactNode | null,
      reason: ReactNode | null,
      code: ReactNode | null,
    ): ReactNode =>
      seq(
        scope ? seq(scope, " ") : null,
        "备份",
        reason ? seq("（", reason, "）") : null,
        code ? seq("：", code) : null,
      ),
    objective: (title: ReactNode | null): ReactNode =>
      seq("创建目标", title ? seq("「", title, "」") : null),
    milestone: (title: ReactNode | null): ReactNode =>
      seq("创建里程碑", title ? seq("「", title, "」") : null),
    /** 没有专门句式、也没有说明的事件：事件叫法加业务键。 */
    other: (label: string, key: ReactNode | null): ReactNode =>
      seq(label, key ? seq("（", key, "）") : null),
  },
  /**
   * 事件类型的叫法，按 `type` 取：英文界面在事件没有结构化字段时用它作正文，也用于没有专门句式的事件。
   */
  events: {
    "quick.created": "创建临时任务",
    "quick.updated": "更新临时任务",
    "quick.promoted": "临时任务已晋升",
    "project.creating": "开始创建项目",
    "project.created": "项目已创建",
    "project.archived": "项目已归档",
    "project.renamed": "项目已改名",
    "project.restored": "项目已恢复",
    "project.restore_requested": "Agent 请求恢复项目",
    "project.restore_approved": "已授权恢复项目",
    "project.restore_rejected": "已拒绝恢复项目",
    "project.summary.updated": "项目摘要已更新",
    "project.trashed": "项目已移入垃圾箱",
    "project.path.attached": "项目路径已关联",
    "project.update.drafted": "项目更新草稿已生成",
    "project.update.published": "项目更新已发布",
    "objective.created": "目标已创建",
    "milestone.created": "里程碑已创建",
    "work.created": "任务已创建",
    "work.updated": "任务已更新",
    "work.moved": "任务已移动",
    "work.relations_changed": "任务关系已调整",
    "work.readied": "任务已就绪",
    "work.started": "任务已开始",
    "work.claimed": "任务已领取",
    "work.released": "任务已释放",
    "work.blocked": "任务进入阻塞",
    "work.waiting": "任务进入等待",
    "work.completed": "任务已完成",
    "work.cancelled": "任务已取消",
    "work.reopened": "任务已重新打开",
    "work.replied": "已回复 Agent",
    "work.assigned": "任务换了电脑",
    "work.shelved": "任务已搁置",
    "work.due": "搁置的任务到日子了",
    "work.unshelved": "任务已恢复",
    "work.verification_requested": "任务已提交验收",
    "work.progressed": "任务进度已更新",
    "progress.added": "任务进度已更新",
    "project.progress.added": "项目进度已更新",
    "checklist.updated": "检查项已更新",
    "checklist.batch_updated": "检查项已批量更新",
    "record.created": "项目记录已创建",
    "agent.joined": "Agent 已加入",
    "agent.resumed": "Agent 已接回会话",
    "agent.left": "Agent 已离开",
    "agent.force_closed": "Agent 会话已关闭",
    "agent.recovered_stale": "已回收过期的 Agent 领取",
    "agent.git_context.updated": "Agent Git 上下文已刷新",
    "backup.created": "备份已创建",
    "backup.failed": "备份失败",
    "backup.restored": "备份已恢复",
    "database.recovered": "项目数据库已恢复",
    "setting.updated": "设置已更新",
    "import.agenttask.applied": "旧任务账本已导入",
  },
};
