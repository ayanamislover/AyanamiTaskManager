import type { WorkItemOperation } from "@ayanami-task/protocol";

/** 任务（ADR-018 第 7 节第 2 批）。操作按钮的叫法按操作标识取，不读 `protocol` 里的 `ui.label`。 */
const operations: Record<WorkItemOperation, string> = {
  claim: "领取",
  start: "开始",
  release: "释放过期领取",
  ready: "设为就绪",
  block: "阻塞",
  wait_agent: "等待 Agent",
  wait_user: "等待用户",
  verify: "提交验收",
  complete: "完成",
  cancel: "取消",
  reopen: "重新打开",
  edit: "编辑",
};

/** 任务之间的关系徽标。`BLOCKS` 与 `DISCOVERED_FROM` 按方向各有两种叫法。 */
const relation = {
  PARENT: "父任务",
  CHILD: "子任务",
  DEPENDS_ON: "依赖",
  BLOCKS: "阻塞",
  DISCOVERED_FROM: "发现于",
  DISCOVERED: "发现",
  DUPLICATES: "重复",
  RELATED: "相关",
};

/** 任务抽屉。 */
const drawer = {
  dialogAria: "任务详情",
  collapse: "收起任务详情",
  loading: "载入任务",
  notifyUpdated: "任务状态已更新",
  checklistFailed: (message: string) => `检查项更新失败：${message}`,
  block: {
    title: "标记阻塞",
    label: "阻塞原因",
    placeholder: "例如：等待上游接口发布",
    confirm: "标记阻塞",
  },
  waitUser: { title: "等待用户", label: "需要用户提供什么" },
  waitAgent: { title: "等待 Agent", label: "需要 Agent 完成什么" },
  waitConfirm: "确认等待",
  cancel: { title: "取消任务", message: "确认取消这个任务？", confirm: "取消任务" },
  shelve: "搁置",
  shelving: {
    title: "搁到哪天？",
    open: "一直搁置",
    until: (day: string) => `搁置到 ${day}`,
  },
  unshelve: "恢复",
  reply: { label: "回复 Agent", send: "回复", sent: "已回复，Agent 接着做时会看到" },
  /** 各区块标题。 */
  section: {
    description: "说明",
    targetDate: "计划日",
    progress: "进度",
    sessions: "执行 Session",
    acceptance: "验收标准",
    checklist: "检查项",
    relations: "任务关系",
    activity: "执行记录",
    engineering: "工程变更",
  },
  derived: (percent: number) => `派生 ${percent}%`,
  stages: (done: number, total: number, doneWeight: number, totalWeight: number) =>
    `${done}/${total} 阶段 · 权重 ${doneWeight}/${totalWeight}`,
  reported: (percent: number) => `Agent 报告：${percent}%`,
  blocker: {
    BLOCKED: "受阻",
    USER: "等你回复",
    OTHER: "等待中",
  },
  session: {
    unnamed: "未命名 Agent",
    branch: "分支",
    noGit: "非 Git",
    worktree: "Worktree",
    head: "HEAD",
    unavailable: "执行 Session 暂时不可用，任务详情仍可继续使用。",
  },
  checklist: {
    evidenceRequired: " · 需要证据",
    skipped: " · 已跳过",
    evidence: "证据",
    evidencePlaceholder: "例如：packaged smoke 11/11，或 commit ab06501",
    attachAndComplete: "附上并完成",
    addEvidence: "添加证据",
    restore: "恢复",
    skip: "跳过",
  },
  relation,
  metrics: {
    filesChanged: "修改",
    filesCreated: "新建",
    filesDeleted: "删除",
    linesAdded: "新增行",
    linesDeleted: "删除行",
    netLines: "净行数",
    sourceLines: "Source +",
    testLines: "Test +",
    dependencies: (names: readonly string[]) => `新增依赖：${names.join("、") || "无"}`,
  },
};

/** 项目页任务区的视图切换、筛选条与表头排序。 */
const controls = {
  viewsAria: "项目任务视图",
  views: { list: "列表", board: "看板", timeline: "时间线", tree: "层级", records: "记录" },
  savedViews: "保存视图",
  statusFilter: "状态筛选",
  allStatuses: "全部状态",
  assigneeFilter: "Agent 筛选",
  allAssignees: "全部负责人",
  milestoneFilter: "里程碑筛选",
  allMilestones: "全部里程碑",
  progressSourceFilter: "进度来源筛选",
  allProgressSources: "全部进度来源",
  blockedOnly: "仅阻塞",
  shelved: "已搁置",
  saveView: {
    title: "保存当前视图",
    label: "视图名称",
    placeholder: "例如：本周阻塞",
    confirm: "保存",
  },
  saveCurrent: "保存当前",
  deleteView: "删除视图",
  clearFilters: "清除筛选",
  notifySaved: "已保存当前视图",
  notifyDeleted: "已删除保存视图",
  sortAria: (column: string) => `按${column}排序`,
  sortCurrent: (ascending: boolean) => `当前${ascending ? "正序" : "倒序"}，点击切换`,
  sortHint: "点击倒序排列",
};

/** 项目页任务区的列表、看板、层级与时间线视图。 */
const views = {
  retryLoad: "重试加载",
  timeline: {
    refreshFailed: "项目时间线刷新失败，下面是上次读到的内容。",
    loadFailed: "项目时间线没能读出来。",
    emptyTitle: "没有项目事件",
    onlySystem: (count: number) => `只有 ${count} 条系统事件，勾选「显示系统事件」查看。`,
    emptyText: "任务发生变化后会显示在这里。",
  },
  /** 填进 `common.incomplete` 的句子：「已读到的部分里没有匹配的任务」。 */
  noMatchFound: "没有匹配的任务",
  emptyTitle: "没有匹配任务",
  emptyText: "调整筛选或创建任务。",
  /** 看板列不是状态名：「未开始」把 BACKLOG 与 READY 合成一列。 */
  board: { notStarted: "未开始", inProgress: "进行中", blocked: "受阻", done: "验收与完成" },
  discoveredFrom: (key: string) => `发现于 ${key}`,
  discoveredFromTitle: (key: string) => `工作中发现于 ${key}`,
  discovered: (count: number) => `发现 ${count}`,
  discoveredTitle: (count: number) => `工作中发现 ${count} 项`,
  column: {
    task: "任务",
    status: "状态",
    priority: "优先级",
    assignee: "负责人",
    level: "层级",
    blocker: "阻塞 / 等待",
    progress: "进度",
    updatedAt: "更新时间",
  },
  unassigned: "未分配",
  subtask: "子任务",
  rootTask: "根任务",
  closed: {
    title: "最近结束",
    shown: (shown: number, total: number) => `显示 ${shown} / ${total} 项`,
    failed: "已结束任务加载失败",
    remaining: (count: number) => `还有 ${count} 项已结束任务未加载`,
    loading: "正在加载…",
    loadMore: "加载更多已结束任务",
  },
};

/** 新建任务对话框。优先级选项用 `status.priority`。 */
const create = {
  title: "新建任务",
  fieldTitle: "标题",
  description: "说明",
  priority: "优先级",
  acceptance: "验收标准",
  acceptancePlaceholder: "每行一条",
  submit: "创建任务",
  created: "任务已创建",
  noObjective: "请先为项目创建活动目标",
};

/** 交出去之后：正在传、已经传到、对方几秒内会来取、等它连上。 */
export type HandoverDelivery = "sending" | "reached" | "soon" | "waiting";
const reached: Record<HandoverDelivery, string> = {
  sending: "正在传过去",
  reached: "已经传到",
  soon: "它几秒内会收到",
  waiting: "它连上后会自动收到",
};

/** 服务端的提醒末尾说给 Agent 的下一步；界面上没有 `assign`，换成 `pushAgain`。 */
export const AGENT_STEP = "：提交并推送后再发一次这个 assign，交接说明会跟着更新";

/** 交给哪台电脑做（ADR-021 §3）。 */
const computer = {
  badge: (name: string) => `由 ${name} 来做`,
  handTo: (name: string) => `交给 ${name}`,
  note: "交接说明（可不填）",
  notePlaceholder: "不填就带上最近一条进度",
  takeBack: "拿回本机",
  takenBack: "已拿回本机",
  handed: (name: string, subtasks: number, delivery: HandoverDelivery) =>
    `已交给 ${name}${subtasks > 0 ? `，连同 ${subtasks} 个子任务` : ""}，${reached[delivery]}`,
  codeAlong: "没推送的代码会随任务一起带过去。",
  noCode: (dir: string) => `没有要带的代码：${dir} 里都已提交并推送。`,
  /** 英文界面用：后面是服务端的原话。中文直接显示原话。 */
  codeLeft: "有代码没带过去。",
  pushAgain: "提交并推送后，拿回本机再交一次。",
};

export const tasks = {
  operations,
  /** 按当前状态换叫法的操作（待验收时「重新打开」叫「退回」）。 */
  operationsByStatus: {
    reopen: { VERIFYING: "退回" },
  },
  drawer,
  computer,
  controls,
  views,
  create,
};
