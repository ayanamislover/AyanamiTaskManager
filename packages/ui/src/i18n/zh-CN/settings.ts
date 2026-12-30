import type { UpdateStatusCode } from "../error-codes.js";

/** 设置页：服务、Agent 接入、维护与 Windows、更新、MCP 连接配置（ADR-018 第 7 节第 5 批）。 */
export const settings = {
  title: "设置",
  description: "本地服务、Agent 接入、手机同步、自动备份和 Windows 启动行为。",
  saved: "设置已保存",
  service: {
    title: "服务与数据库",
    local: "本地服务",
    localHint: "仅绑定 127.0.0.1，并要求本地令牌",
    failedProjects: (count: number) => `${count} 个项目库未通过检查`,
    sqlite: "SQLite",
    /** 技术名词，两种语言相同。 */
    sqliteFeatures: (fts5: string, trigram: string, wal: string) =>
      `FTS5 ${fts5} · trigram ${trigram} · WAL ${wal}`,
    projects: "项目",
    projectsHint: "全部项目在同一个数据库里，启动时通过 quick_check",
  },
  integrations: {
    title: "Agent 接入",
    scope: "只管理 ATM 的 MCP、全局规则 block 与三个 Skill；写入前备份，不覆盖其他内容。",
    memoryTitle: "完整工具面（core + memory）",
    memoryHint:
      "默认开启完整工具面。关闭会移除 memory 这个静态 Profile，只保留 core（任务、进度与记录都在 core 里），但关闭后将失去 atm_search、atm_knowledge_search、atm_knowledge_get、atm_knowledge_save 四个工具。切换后请重载或重启 Agent 客户端。",
    memoryFailed: (message: string) => `切换失败，偏好未保存：${message}`,
    memorySynced: (count: number) => `已同步 ${count} 个 Agent 配置；请重载或重启客户端生效。`,
    memorySyncing: "正在同步",
    previewReady: (client: string) => `${client} 修改预览已生成`,
    changed: (client: string, uninstalled: boolean) =>
      `${client} Agent 接入已${uninstalled ? "卸载" : "更新"}`,
    previewTitle: (client: string) => `${client} 规则修改预览`,
    browserTitle: "浏览器预览模式",
    browserText: "Agent 自动安装仅在桌面应用内可用。",
  },
  maintenance: {
    title: "维护与 Windows",
    dailyBackup: "每日首次空闲时自动备份活动项目",
    dailyBackupHint:
      "内容与上一份完全一致时沿用旧备份，不会多占空间；超出保留份数的旧备份在维护时删除。",
    dailyKeep: "每日备份保留数",
    weeklyKeep: "每周备份保留数",
    otherKeep: "手动与操作前备份保留数",
    loadFailed: "备份与通知设置没能读出来，暂时无法显示或修改。",
    autoLaunch: "登录时启动",
    autoLaunchHint: "登录后随机延迟 8–45 秒启动，并常驻托盘",
  },
  notification: {
    title: "系统通知",
    groupAria: "系统通知级别",
    modes: {
      ALL: {
        label: "全部通知",
        description: "等待、受阻、完成、搁置到期、任务做到一半没人了、另一台电脑交来任务和维护失败",
      },
      CRITICAL: {
        label: "仅严重事件",
        description: "等你回复、受阻、搁置到期、任务做到一半没人了和维护失败",
      },
      OFF: { label: "不通知", description: "保持后台运行，不弹出系统通知" },
    },
  },
  update: {
    title: "自动更新",
    loading: "正在读取最近结果…",
    never: "尚无更新检查记录",
    line: (message: string, time: string, action: string | null) =>
      `${message} · ${time}${action ? `；${action}` : ""}`,
    badge: {
      failed: "失败",
      ready: "可更新",
      installing: "安装中",
      done: "已完成",
      checking: "检查中",
      none: "无更新",
    },
    apply: "立即更新",
    check: "立即检查",
    checkStarted: "更新检查已启动",
    installStarted: "正在安装更新",
    /** 宿主没给说明（说明被码顶替）时按码取；中文界面平时照旧显示宿主写下的说明。 */
    messages: {
      CHECK_FAILED: () => "更新检查失败",
      DOWNLOAD_FAILED: () => "更新包下载失败",
      VERIFY_FAILED: (version: string | null) => `${version ?? "新版本"} 的安装包不完整`,
      INSTALL_FAILED: () => "更新没有装上",
      UPDATE_SOURCE_MISSING: () => "当前没有待安装的本地更新",
      UPDATE_SOURCE_CONSUMED: () => "本地更新已安装完毕",
      UPDATE_RUNNER_MISSING: () => "找不到安装程序",
      UPDATE_UNSUPPORTED: () => "便携版与源码运行不参与自动更新",
      CHECKING: () => "正在检查本地更新",
      UPDATE_AVAILABLE: (version: string | null) =>
        version ? `已发现 ${version}，正在下载并校验` : "已发现新版本，正在下载并校验",
      UP_TO_DATE: () => "当前已是最新版本",
      UPDATE_READY: (version: string | null) =>
        `${version ?? "新版本"} 已就绪，点击「立即更新」重启生效`,
      INSTALLING: (version: string | null) => `正在安装 ${version ?? "更新"}，完成后会自动重新打开`,
      UPDATE_INSTALLED: (version: string | null) => `已更新到 ${version ?? "最新版本"}`,
    } satisfies Record<UpdateStatusCode, (version: string | null) => string>,
    /** 与宿主 `jobs/src/update.rs` 的 `action_for` 同义。 */
    actions: {
      CHECK_FAILED: "请检查本地更新目录中的安装包清单（atm-*.json）与安装包是否完整。",
      DOWNLOAD_FAILED: "请确认更新包仍在本地更新目录中，并稍后重试。",
      VERIFY_FAILED: "更新包不完整，请重新生成并投递完整安装包。",
      INSTALL_FAILED: "更新没有装上，当前版本仍可使用；安装日志在安装目录的 state\\setup.log。",
      UPDATE_SOURCE_MISSING: "当前没有待安装的本地更新，无需处理。",
      UPDATE_SOURCE_CONSUMED: "本地更新已经装好，旧安装包已清理。",
      UPDATE_RUNNER_MISSING: "找不到安装程序，请运行开始菜单里的「ATM 修复」。",
      UPDATE_UNSUPPORTED: "便携版与源码运行不参与自动更新。",
      CHECKING: "正在检查本地更新。",
      UPDATE_AVAILABLE: "已发现新版本，正在下载并校验。",
      UP_TO_DATE: "当前已是最新版本。",
      UPDATE_READY: "新版本已就绪，点击「立即更新」重启生效。",
      INSTALLING: "正在安装更新，完成后会自动重新打开。",
      UPDATE_INSTALLED: "已更新到最新版本。",
    } satisfies Record<UpdateStatusCode, string>,
    unknownAction: "当前版本仍可使用；请打开更新日志排查后重试。",
    unknown: (code: string) => `更新状态：${code}`,
  },
  mcp: {
    title: "MCP 连接配置",
    hint: "Streamable HTTP 含本次运行的临时 endpoint/token；长期接入请使用 stdio 或通用配置。",
    configs: {
      streamableHttp: { label: "Streamable HTTP 配置", copy: "复制本次运行 HTTP" },
      stdio: { label: "stdio 配置", copy: "复制 stdio" },
      generic: { label: "通用 MCP 配置", copy: "生成通用配置" },
      agentRule: { label: "Agent 最短规则", copy: "复制 Agent 最短规则" },
    },
    copied: (label: string) => `${label}已复制`,
    test: "运行连接测试",
    testPassed: "连接测试通过",
    browserText: "MCP 配置仅在桌面应用内可用。",
  },
};
