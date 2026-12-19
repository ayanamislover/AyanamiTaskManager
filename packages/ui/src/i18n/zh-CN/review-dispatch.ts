/** 评审派单（ATM-T-1286）：设置页面板与任务抽屉里的复核状态。 */
export const reviewDispatch = {
  title: "自动评审",
  hostWithout: "这个 ATM 宿主没有启用评审派单。",
  loadFailed: "评审派单设置没能读出来，暂时无法显示或修改。",
  toggle: "自动派评审",
  toggleHint: "Agent 发起复核后，ATM 派给评审方并代为提交结论",
  toggling: "正在切换",
  turnedOn: "自动评审已开启",
  turnedOff: "自动评审已关闭",
  saved: "评审派单设置已保存",
  engines: { codex: "Codex", claude: "Claude Code" },
  found: "已找到",
  notFound: "未找到",
  notFoundDetail: (engine: string) => `找不到 ${engine} 命令行；安装后重启 ATM`,
  fields: {
    engine: "评审方",
    timeout: "时限",
    model: "模型",
    effort: "推理强度",
  },
  modelDefault: { codex: "gpt-6.3-astra（默认）", claude: "跟随 Claude Code 默认" },
  effortDefault: { codex: "xhigh（默认）", claude: "默认" },
  minutes: (n: number) => `${n} 分钟`,
  /** 任务抽屉：复核轮次与派单进展。 */
  drawer: {
    title: "复核",
    /** REVIEW 任务：这是第几轮。 */
    round: (n: number) => `第 ${n} 轮`,
    /** 被审任务：已经结束了几轮。 */
    done: (n: number) => `已复核 ${n} 轮`,
    state: {
      QUEUED: "排队中",
      RUNNING: "评审中",
      FAILED: "派单失败",
      SUCCEEDED: "已提交",
    },
  },
};
