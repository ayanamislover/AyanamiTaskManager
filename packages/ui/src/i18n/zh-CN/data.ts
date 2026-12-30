import type { ReactNode } from "react";

/** data：备份、导入导出、旧数据与库损坏（ADR-018 第 7 节第 5 批）。 */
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
    confirmRestore: {
      title: "恢复知识库",
      message: "恢复会先备份当前知识库，然后替换为所选快照。继续吗？",
    },
    showAll: "显示全部备份",
    loadMore: "加载更多备份",
    emptyTitle: "没有知识库备份",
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
      hint: "导出目录里的 .aytproj 会导入为新项目，现有项目不受影响。",
      packageSub: (time: string, kb: string) => `${time} · ${kb} KB`,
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
  /** 只有 2.x 数据的说明页（ATM-D-806）。`version` 是最后一个能转换的版本，宿主给。 */
  legacyData: {
    title: "需要先转换 2.x 的数据",
    description:
      "这台电脑上只有 2.x 的数据，这个版本不能转换它。旧数据没有改动；转换之前 Agent 暂时连不上。",
    convert: (version: string) => `用 ATM ${version} 转换`,
    stepInstall: (version: string) => `下载 ATM ${version} 的安装包并运行，它会先关掉现在的 ATM。`,
    stepOpen: (version: string) => `打开 ATM ${version}，等它转换完、看到原来的项目。`,
    stepUpgrade: "再安装这个版本。",
    copyLabel: "下载地址",
    copy: "复制下载地址",
    dataDir: "旧数据目录",
  },
  /** 坏库恢复页（W8f-3）。 */
  damaged: {
    title: "数据库读不出，需要从备份恢复",
    description:
      "ATM 这次没能打开 3.0 的数据库。为了不丢数据，ATM 没有改动它，也没有新建空库；恢复之前 Agent 暂时连不上。",
    restore: "从备份恢复",
    stepQuit: "从托盘菜单选「完全退出」，关掉 ATM。恢复时 ATM 不能开着。",
    stepQuitMac: "从菜单栏的 ATM 图标退出 ATM。恢复时 ATM 不能开着。",
    /** 第二步句中嵌 `<code>quarantine</code>`，按「前 / 后」拆开。 */
    stepRun: {
      beforeMac:
        "打开「终端」，运行下面这条命令。它会选最近一份可用的整库备份，输入它显示的备份 ID 确认后开始恢复；当前的数据库整体移进 ",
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
