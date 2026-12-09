import type { ReactNode } from "react";

/** data：备份、导入导出、数据源与库损坏（ADR-018 第 7 节第 5 批）。 */
export const data = {
  /** 备份列表里共用的说法（知识库备份、项目备份）。 */
  backup: {
    /** 一行备份的标题：整库备份带前缀；`reason` 是备份登记里的原文。 */
    rowTitle: (store: boolean, reason: string, kb: string) =>
      `${store ? "整库备份 · " : ""}${reason} · ${kb} KB`,
    verified: "已验证",
    unverified: "未验证",
    create: "立即备份",
    restore: "恢复",
    emptyText: "创建首个手动备份后会显示在这里。",
  },
  /** 设置页「知识库备份」面板。 */
  knowledgeBackup: {
    title: "知识库备份",
    hint: "备份包含本地共享知识库，恢复时只替换知识库，不依赖项目是否存在。",
    creating: "备份中…",
    created: "备份已创建并校验",
    restored: "知识库已从备份恢复",
    manual: "手动备份",
    confirmRestore: {
      title: "恢复知识库",
      message: "恢复会先备份当前知识库，然后替换为所选快照。继续吗？",
    },
    showAll: "显示全部备份",
    loadMore: "加载更多备份",
    emptyTitle: "没有知识库备份",
    legacy: {
      title: "2.x 知识库备份",
      hint: "旧版本留下的备份，只读。导入时合并进知识库，已有的条目保持不变。",
      rowTitle: (reason: string, kb: string) => `${reason} · ${kb} KB`,
      fallbackReason: "2.x 备份",
      merge: "合并进知识库",
      confirmTitle: "导入 2.x 知识库备份",
      confirmMessage: (fresh: number, existing: number) =>
        `将新增 ${fresh} 条知识；${existing} 条已在知识库里，保持不变。继续吗？`,
      confirm: "导入",
      merged: (inserted: number, skipped: number) =>
        `知识库已合并：新增 ${inserted} 条，跳过 ${skipped} 条`,
    },
  },
  /** 项目页「备份、恢复与数据交换」对话框。 */
  projectData: {
    title: "备份、恢复与数据交换",
    backups: "项目备份",
    backupsHint: "使用 SQLite Online Backup 创建一致性快照，并校验 SHA-256。",
    created: "项目备份已创建并校验",
    restored: "项目已从备份恢复",
    confirmRestore: {
      title: "恢复项目",
      message: "恢复会先备份当前项目，然后以所选快照替换项目数据。继续吗？",
    },
    emptyTitle: "没有项目备份",
    export: {
      title: "导出项目",
      hint: ".aytproj 含数据库一致性快照和校验清单；JSON/CSV 用于只读检查。",
      aytproj: "导出 .aytproj",
      json: "导出 JSON",
      csv: "导出 CSV",
      done: (path: string) => `导出完成：${path}`,
    },
    packages: {
      title: "导入项目包",
      hint: "导出目录里的 .aytproj（含 2.0 的导出）和 2.x 的项目备份会导入为新项目，现有项目不受影响。",
      packageSub: (legacy: boolean, time: string, kb: string) =>
        `${legacy ? "2.x 导出 · " : ""}${time} · ${kb} KB`,
      legacyTitle: (project: string | null, reason: string) =>
        `2.x 项目备份${project ? ` · ${project}` : ""} · ${reason}`,
      sizeSub: (time: string, kb: string) => `${time} · ${kb} KB`,
      preview: "预览",
      emptyTitle: "没有可导入的项目包",
      emptyText: "导出的 .aytproj 放在数据目录的 exports 文件夹里，会显示在这里。",
      summary: (code: string, name: string, tasks: number | null, attachments: number) =>
        `${code} · ${name}${tasks === null ? "" : ` · 任务 ${tasks}`} · 附件 ${attachments}`,
      codeTaken: (code: string) => `项目代码 ${code} 已被占用，已填入一个空着的代码。`,
      code: "导入后的项目代码",
      apply: "导入为新项目",
      imported: (code: string) => `已导入为新项目 ${code}`,
    },
    agentTask: {
      title: "导入旧 agenttask.md",
      file: "选择 Markdown 文件",
      preview: "生成预览",
      apply: "确认导入",
      alreadyImported: "已经导入",
      notifyAlready: "该文件已经导入过",
      imported: "旧任务账本已导入",
      summary: (objectives: number, milestones: number, tasks: number, records: number) =>
        `目标 ${objectives} · 里程碑 ${milestones} · 任务 ${tasks} · 参考记录 ${records}`,
      warning: (text: string) => `注意：${text}`,
    },
  },
  /** 数据源冲突页（07 §7）。`cause` 是宿主给的码。 */
  sourceChoice: {
    starting: "正在按你的选择启动",
    startingHint: "选好的数据来源正在载入，完成后自动回到原来的页面。",
    title: "需要选择数据来源",
    description: (cause: string) =>
      `${cause}选择之前，ATM 不读写任何项目数据，Agent 也暂时连不上；两边的数据都会保留。`,
    causes: {
      CHANGED: "转换到 3.0 之后，2.x 的数据又有了修改。",
      UNREADABLE: "2.x 的数据现在读不出来，无法确认转换到 3.0 之后它有没有被修改。",
      LEGACY_GONE: "上次退回到了 2.x，但 2.x 的数据目录现在不在了。",
      OTHER_SOURCE: "3.0 的数据是从另一个 2.x 数据目录转换来的，和现在的不是同一个。",
      RECORD: "3.0 记录的数据来源对不上，没法自己判断该用哪一边。",
    },
    which: "用哪一边的数据",
    groupAria: "数据来源",
    options: {
      KEEP_V3: {
        label: "沿用 3.0",
        description: "继续用 3.0 里的数据；2.x 期间的修改不会带过来，2.x 的数据原样留着。",
        confirm: "沿用 3.0 里的数据。2.x 期间的修改不会带过来，2.x 的数据原样留着。",
      },
      RECONVERT: {
        label: "从 2.x 重新转换",
        description: "以 2.x 的数据为准重新转换；当前 3.0 的数据封存起来，不会删除。",
        confirm: "以 2.x 的数据为准重新转换。当前 3.0 的数据封存起来，不会删除。",
      },
    },
    keepBlocked: "数据目录换过，3.0 的数据绑不到现在这个目录，沿用不了。",
    reconvertBlocked: "2.x 的数据目录不在，没有可转换的数据。",
    confirmTitle: (label: string) => `${label}？`,
    previousFailedPrefix: "上一次的选择没有做成：",
    /** 上一次没做成：后面是宿主启动失败的原话（诊断文本，英文界面放进 data-diagnostic）。 */
    previousFailed: (detail: string): ReactNode => `上一次的选择没有做成：${detail}`,
    reason: "原因（原文）",
    since: "发现于",
    submitting: "正在提交…",
    continue: (label: string) => `${label}，继续`,
    pick: "先选一边",
  },
  /** 坏库恢复页（W8f-3）。 */
  damaged: {
    title: "数据库读不出，需要从备份恢复",
    description:
      "ATM 这次没能打开 3.0 的数据库。为了不丢数据，ATM 没有改动它，也没有新建空库；恢复之前 Agent 暂时连不上。",
    restore: "从备份恢复",
    stepQuit: "从托盘菜单选「完全退出」，关掉 ATM。恢复时 ATM 不能开着。",
    /** 第二步句中嵌 `<code>quarantine</code>`，按「前 / 后」拆开。 */
    stepRun: {
      before:
        "打开 PowerShell（开始菜单搜索「PowerShell」），运行下面这条命令。它会选最近一份可用的整库备份，输入它显示的备份 ID 确认后开始恢复；当前的数据库整体移进 ",
      after: "，不会删除。备份之后的修改不会回来。",
    },
    stepReopen: "恢复完成后重新打开 ATM。",
    copyLabel: "恢复命令",
    copy: "复制恢复命令",
    hint: {
      before: "命令报告没有可用的备份时，在命令末尾加 ",
      middle: " 可以看每一份备份的问题；要用下面列表里别的一份，在命令末尾加 ",
      after: " 和它的 ID。",
    },
    reason: "原因（原文）",
    dataDir: "数据目录",
    generation: "数据版本",
    backups: "整库备份",
    /** 列不出备份：后面是存储层给出的原话（诊断文本）。 */
    listFailed: (detail: string): ReactNode => `列不出备份：${detail}`,
    noBackupsTitle: "没有找到整库备份",
    noBackupsText:
      "数据目录的 backups 里没有整库备份，恢复命令找不到可用的来源。请不要删除数据目录；可以先把它整个复制一份留存。",
    id: "ID",
    chosen: "恢复命令默认用这一份",
    usable: "可用",
    unusable: "不能用",
  },
  /** 项目页「从历史备份恢复已删除项目」。 */
  deletedRecovery: {
    aria: "历史备份恢复",
    title: "从历史备份恢复已删除项目",
    hint: "导入为新项目，不覆盖现有项目",
    noBackups: "没有整库备份",
    noProjects: "这份备份里没有已删除的项目",
    importedAs: (code: string) => ` · 已导入为 ${code}`,
    codeTaken: " · 代码已占用",
    apply: "导入为新项目",
    imported: (code: string) => `已从历史备份导入为新项目 ${code}`,
    prompt: {
      title: (name: string) => `导回 ${name}`,
      label: (code: string) => `原代码 ${code} 已被占用，请输入新代码`,
      confirm: "继续",
    },
    confirm: {
      title: "从旧备份导入项目",
      message: (name: string, code: string) => `将 ${name} 导入为新项目 ${code}，不覆盖现有项目。`,
      confirm: "导入新项目",
    },
  },
};
