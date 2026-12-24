/** 对账分类的叫法（键与 `ReconciliationClassification` 一致，`reconciliation.ts` 按该类型核对覆盖）。 */
const classification = {
  ACTIVE: "正常",
  LEASE_EXPIRED_ONLINE: "在线但领取过期",
  STALLED: "任务停滞",
  CLOSABLE_PARENT: "可以收口",
  UNOWNED: "没人在做",
  POSSIBLY_COMPLETE: "可能已完成",
};

/**
 * 每个分类的处置建议。中文界面照旧显示服务端给的 `suggestedAction`（与这里逐字相同）；
 * 英文界面按分类取这里的文字（ADR-018 第 4 节：界面按结构化标识取文字）。
 */
const suggested: typeof classification = {
  ACTIVE: "无需对账，按当前任务状态继续。",
  LEASE_EXPIRED_ONLINE: "先确认 Agent 是否仍在工作；需要接管时再显式释放或接管领取。",
  STALLED: "检查最后进度与证据后，由用户显式释放或由新 Session 接管。",
  CLOSABLE_PARENT: "子任务都已结束：核对验收后完成它；不再需要就取消并写明原因。",
  UNOWNED:
    "没人在做：看最后进度与证据——做完了就转验证或完成，没做完就退回 READY 或由新会话接手，不做了就取消并写明原因。",
  POSSIBLY_COMPLETE: "人工核对产物内容与验收条件；确认无误后再正常领取、验收并完成。",
};

/** reconcile：任务对账（项目页诊断区）。ADR-018 第 7 节第 3 批。 */
export const reconcile = {
  aria: "任务对账",
  toggle: (collapsed: boolean) => (collapsed ? "展开任务对账" : "折叠任务对账"),
  checkFailed: "对账检查失败",
  checking: "正在检查需对账项…",
  nothing: "无需对账",
  attention: (count: number) => `需对账 ${count} 项`,
  empty: "当前没有需对账项",
  classification,
  suggested,
  age: {
    justNow: "刚刚",
    minutes: (count: number) => `${count} 分钟`,
    hours: (count: number) => `${count} 小时`,
    days: (count: number) => `${count} 天`,
  },
  lasted: (age: string) => `已持续 ${age}`,
  clues: {
    progress: (percent: number) => `进度 ${percent}%`,
    evidence: "有证据",
  },
  session: (name: string, state: string) => `Session：${name} · ${state}`,
  evidencePaths: (paths: string[]) => `已发现产物：${paths.join("、")}`,
  actionsAria: (taskKey: string) => `处置 ${taskKey}`,
  actions: {
    verify: "转验证",
    release: "退回待办",
    complete: "完成",
    cancel: "取消",
  },
  cancelPrompt: {
    title: (taskKey: string) => `取消任务 ${taskKey}`,
    label: "取消原因",
    confirm: "取消任务",
  },
  gate: {
    title: (taskKey: string) => `${taskKey} 还不能完成`,
    openTask: "打开任务",
    checklist: (count: number) => `还有 ${count} 条检查项没完成`,
    evidence: (count: number) => `${count} 条必证检查项缺证据`,
    child: (key: string) => `子任务 ${key} 还没结束`,
    blocker: (key: string) => `阻塞 ${key} 还没解除`,
    dependency: (key: string, cancelled: boolean) =>
      `前置 ${key} ${cancelled ? "已取消" : "还没完成"}`,
    omitted: {
      children: (count: number) => `另有 ${count} 个子任务还没结束，没列出`,
      blockers: (count: number) => `另有 ${count} 个阻塞还没解除，没列出`,
      dependencies: (count: number) => `另有 ${count} 个前置还没完成，没列出`,
    },
    verificationRequired: "这个任务要求先验证",
    stateInvalid: "当前状态不能直接完成",
    unmet: "还有完成条件没满足",
    separator: "；",
  },
};
