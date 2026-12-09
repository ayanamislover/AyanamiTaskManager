/** 派单（Claude 自动开工）：设置页面板与任务抽屉的「交给 Claude」（ADR-018 第 7 节第 5 批）。 */
export const dispatch = {
  title: "Claude 自动开工",
  hostWithoutDispatch: "这个 ATM 宿主没有启用 Claude 派单（独立 daemon 或旧版本）。",
  loadFailed: "派单状态没能读出来，暂时无法显示或修改。",
  intro:
    "只处理你明确交给 Claude 的任务，不会自己挑任务。手机上勾选「交给 Claude」或在任务详情里点「交给 Claude」后，ATM 在项目目录里拉起一个 Claude Code 会话：领取任务、完善目标，然后开工。",
  autoStart: "自动开工",
  autoStartHint: "默认关闭；关闭后手机上的「交给 Claude」会被拒绝",
  toggle: { pending: "正在切换", on: "已开启", off: "已关闭" },
  turnedOn: "Claude 自动开工已开启",
  turnedOff: "Claude 自动开工已关闭",
  saved: "自动开工设置已保存",
  save: "保存设置",
  claude: {
    name: "Claude Code",
    notFound: "未找到",
    notFoundDetail: "没有找到 claude 命令行；安装 Claude Code 后重启 ATM 才能派单",
    notLoggedIn: "未登录",
    found: (version: string | null) => (version ? `已找到 · ${version}` : "已找到"),
    loggedIn: (path: string, method: string) => `${path} · 已登录（${method}）`,
  },
  login: {
    /** 句中嵌命令（`<code>`），按「前 / 后」拆开。 */
    line: {
      before: "Claude Code 未登录或登录已过期：在这台电脑的终端运行 ",
      after: "，派单才能开工",
    },
    token: {
      before: "想长期免登录：运行 ",
      middle: " 生成一年期令牌，设为用户环境变量 ",
      after: " 后重启 ATM",
    },
    copy: "复制命令",
    copied: "命令已复制，到终端里粘贴运行",
  },
  fields: {
    permissionMode: "权限模式",
    concurrency: "同时运行",
    concurrencyAria: "同时运行的会话上限",
    model: "模型",
    modelPlaceholder: "跟随 Claude Code 默认",
    effort: "Effort",
  },
  permission: {
    auto: {
      label: "自动（推荐）",
      description: "由 Claude Code 判断哪些操作可以直接做，拿不准的会停下。",
    },
    acceptEdits: {
      label: "自动接受编辑",
      description: "改文件不再确认；运行命令仍按 Claude Code 的权限规则。",
    },
    bypassPermissions: {
      label: "跳过全部确认",
      description: "有风险：会话可以不经确认执行任何命令、改任何文件。只在你信任的仓库里用。",
    },
    plan: { label: "只做计划", description: "只读代码、完善任务目标和计划，不改文件。" },
  },
  modeNote: (label: string, description: string) => `${label}：${description}`,
  effortDefault: "跟随默认",
  concurrency: (count: number, recommended: boolean) =>
    recommended ? `${count} 个（推荐）` : `${count} 个`,
  modelProblem: "模型名只能用字母、数字和 . _ -",
  confirmBypass: {
    title: "跳过全部确认",
    message:
      "派出去的 Claude 会话将可以不经确认执行任何命令、改任何文件。只在你信任的仓库里这样设置。",
    confirm: "仍然使用",
  },
  state: {
    queued: "排队中",
    running: "进行中",
    succeeded: "已完成",
    failed: "失败",
    cancelled: "已取消",
  },
  origin: { mobile: "手机", desktop: "桌面" },
  runs: {
    title: "最近派单",
    from: (origin: string, window: string) => `来自${origin} · ${window}`,
    started: (time: string) => `开始 ${time}`,
    submitted: (time: string) => `提交 ${time}`,
    ended: (start: string, time: string) => `${start} · 结束 ${time}`,
    /** 「会话 <code>id</code> · …」，按「前 / 后」拆开。 */
    session: { before: "会话 ", after: " · 可用 claude -r 接着对话" },
    copySession: "复制会话 ID",
    copySessionAria: (key: string) => `复制 ${key} 的会话 ID`,
    sessionCopied: (command: string) => `会话 ID 已复制；在项目目录运行 ${command} 可以接着对话`,
    cancel: "结束",
    cancelled: "派单已结束",
    cancelFailed: "结束派单失败：",
    confirmCancel: {
      title: "结束这次派单",
      message: (key: string) =>
        `会结束 ${key} 的 Claude 会话。已经写进 ATM 的进度会保留，之后仍可用 claude -r 接着这个会话。`,
      confirm: "结束会话",
    },
    empty: "还没有派单。在任务详情里点「交给 Claude」，或在手机上新建任务时勾选「交给 Claude」。",
  },
  ledger: {
    unavailable:
      "电脑上的手机派单记录暂时读不出来（文件权限或磁盘问题）：为防同一条命令被执行两次，手机上的「交给 Claude」暂时都会被拒绝，读得出来后自动恢复；在电脑上直接派单不受影响。",
    lost: (before: string, until: string | null) =>
      `电脑上的手机派单记录损坏过：${before} 及之前从手机发出、而电脑上已查不到记录的派单，无法确认是否执行过，已一律拒绝。需要的话在手机上重新「交给 Claude」即可${
        until ? `；这条提示到 ${until} 自动消失` : ""
      }。`,
  },
  task: {
    badge: (state: string) => `Claude ${state}`,
    handOff: "交给 Claude",
    handingOff: "正在交给 Claude",
    handedOff: (key: string) => `${key} 已交给 Claude`,
    failed: "交给 Claude 失败：",
  },
};
