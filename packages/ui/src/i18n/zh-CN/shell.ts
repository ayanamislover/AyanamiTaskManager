/** shell：外壳（侧栏、顶栏、服务状态灯、全局搜索）与路由页头（ADR-018 第 7 节第 1 批）。 */
export const shell = {
  nav: {
    primaryAria: "主导航",
    workspace: "工作区",
    overview: "总览",
    projects: "项目",
    knowledge: "知识库",
    my: "活动任务",
    quick: "临时任务",
    blockers: "阻塞与等待",
    shelf: "搁置",
    agents: "Agent",
    timeline: "全局时间线",
    settings: "设置",
    /** 侧栏「活动项目」一组的标题，同时是那个导航区的读屏名（发布脚本按它定位）。 */
    activeProjects: "活动项目",
  },
  search: "搜索任务、记录和项目",
  /** 快捷键提示：两种语言相同。 */
  shortcuts: { search: "Ctrl K", create: "Ctrl N" },
  shortcutsMac: { search: "⌘ K", create: "⌘ N" },
  theme: {
    toDark: "切换至暗黑模式",
    toLight: "切换至亮色模式",
  },
  create: {
    task: "新建任务",
  },
  service: {
    connecting: "连接中",
    ok: "正常",
    error: "异常",
    nameAria: "本地服务",
    unreadable: (message: string) => `无法读取项目列表：${message}`,
  },
  copied: (label: string) => `${label}已复制`,
  recordSourceFailed: (message: string) => `无法载入 Record 来源：${message}`,
  projectNotFound: "找不到这个项目，可能已被移除或路径发生变化。",
  palette: {
    aria: "全局搜索",
    placeholder: "搜索项目、任务、记录和临时任务",
    project: "项目",
    emptyTitle: "没有搜索结果",
    emptyText: "换一个更短或更具体的关键词。",
  },
  /**
   * 界面自己的分页读取失败（`cursor-collection.ts`）。和服务端的 message 一样只作为中文原文写进错误：
   * 中文界面原样显示，英文界面按错误码与 `details.reason` 渲染（ADR-018 第 3 节）。
   */
  pagination: {
    drainLimit: "分页读取达到安全上限，请使用 resume cursor 继续",
    invalidPage: "分页返回了无效分页响应",
    missingNextCursor: "分页声明 hasMore=true 但未返回 nextCursor",
    repeatedCursor: "分页返回了重复 cursor",
  },
};
