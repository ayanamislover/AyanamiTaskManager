/** 跨功能区的通用词。拿不准是否通用的先放自己的命名空间（ADR-018 第 1 节）。 */
export const common = {
  ok: "确定",
  cancel: "取消",
  close: "关闭",
  retry: "重试",
  none: "暂无",
  unavailable: "不可用",
  unknown: "未知",
  unselected: "未选择",
  loadFailed: "载入失败",
  backup: "备份",
  /** 用户本人：任务负责人是 `USER`、时间线里的主体是 `USER` 时的叫法。 */
  desktopUser: "桌面用户",
  /** 单个临时任务（新建按钮、搜索结果里没有项目的那一行）。 */
  quickTask: "临时任务",
  copyFailed: (message: string) => `没有复制成功：${message}`,
  /** 打开一条任务的读屏名（总览、任务列表）。 */
  openTaskAria: (key: string, title: string) => `打开任务 ${key}：${title}`,
  /** 开关按钮上的当前状态。 */
  toggle: { on: "已开启", off: "已关闭" },
  saveSettings: "保存设置",
  /** 诊断原话的标题：后面是宿主或存储层原样给出的原因，不翻译。 */
  reasonVerbatim: "原因（原文）",
  /** 填进 `incomplete.title` 的范围词。 */
  scopeProjects: "项目",
  scopeTasks: "任务",
  incomplete: {
    title: (loading: boolean, scope: string) => (loading ? `还有${scope}没读完` : "结果还不完整"),
    text: (found: string, error: boolean, loading: boolean) =>
      `已读到的部分里${found}；${
        error
          ? "重试后才能确定。"
          : loading
            ? "全部读完后才能确定。"
            : "还有没读取的部分，结果可能不全。"
      }`,
  },
  projectsUnavailable: "项目列表没能读出来，暂时无法判断这里有什么。",
  cursor: {
    loadedFailed: (count: number) => `已加载 ${count} 项，后续分页加载失败。`,
    loadedLoading: (count: number) => `已加载 ${count} 项，正在加载后续…`,
    loadedMore: (count: number) => `已加载 ${count} 项`,
    loadedAll: (count: number) => `已加载 ${count} 项，已全部加载`,
    matchedFailed: (count: number) => `已找到 ${count} 项，部分任务读取失败，可能还有没列出的。`,
    matchedLoading: (count: number) => `已找到 ${count} 项，正在加载后续…`,
    matchedMore: (count: number) => `已找到 ${count} 项，还有任务未加载`,
    matchedAll: (count: number) => `共 ${count} 项`,
  },
  /** 侧栏项目名的悬停提示：很长的纯 ASCII 名称建议改用中文（英文界面下长 ASCII 名称是常态，不提示）。 */
  sidebarHint: (name: string, longAscii: boolean) =>
    longAscii ? `${name}\n名称较长，建议改用简洁中文名称。` : name,
  window: {
    controls: "窗口控制",
    minimize: "最小化窗口",
    maximize: "最大化窗口",
    restore: "还原窗口",
    close: "关闭窗口并保留托盘运行",
  },
  dayPicker: { previousMonth: "上个月", nextMonth: "下个月" },
};
