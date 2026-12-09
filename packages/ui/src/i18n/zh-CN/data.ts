/** data：备份、导入导出、数据源与库损坏（ADR-018 第 7 节第 5 批）。 */
export const data = {
  /** 设置页「知识库备份」面板。 */
  knowledgeBackup: {
    title: "知识库备份",
    hint: "备份包含本地共享知识库，恢复时只替换知识库，不依赖项目是否存在。",
    create: "立即备份",
    creating: "备份中…",
    created: "备份已创建并校验",
    restored: "知识库已从备份恢复",
    /** 一行备份的标题：整库备份带前缀；`reason` 是备份登记里的原文。 */
    rowTitle: (store: boolean, reason: string, kb: string) =>
      `${store ? "整库备份 · " : ""}${reason} · ${kb} KB`,
    manual: "手动备份",
    verified: "已验证",
    unverified: "未验证",
    restore: "恢复",
    confirmRestore: {
      title: "恢复知识库",
      message: "恢复会先备份当前知识库，然后替换为所选快照。继续吗？",
      confirm: "恢复",
    },
    showAll: "显示全部备份",
    loadMore: "加载更多备份",
    emptyTitle: "没有知识库备份",
    emptyText: "创建首个手动备份后会显示在这里。",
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
};
