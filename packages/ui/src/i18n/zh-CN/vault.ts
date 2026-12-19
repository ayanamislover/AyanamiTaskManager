/** 设置页「密钥库」（ATM-D-797 的最小界面）。 */
export const vault = {
  title: "密钥库",
  syncing: "同步中",
  hostWithout: "这个 ATM 宿主没有密钥库。",
  loadFailed: "读不到密钥库，暂时无法显示。",
  unavailable: "密钥库当前不可用",
  unavailableTip:
    "Windows 数据保护或本机钥匙不可用（例如换了 Windows 账户）。密钥库不会退回明文，修复之前什么都不改。",
  create: {
    title: "新建",
    tip: "值加密后只存在本机；开着多台电脑同步时，再加密一层传到另一台电脑，由那台电脑解开后用自己的钥匙存好。",
    name: "名称",
    namePlaceholder: "例如：OPENAI_API_KEY",
    value: "值",
    save: "保存",
    saving: "保存中",
    missing: "先填好名称和值",
  },
  items: {
    title: "条目",
    empty: "还没有条目",
    synced: "已同步",
    pending: "待上传",
    local: "仅本机",
    from: (machine: string) => `来自 ${machine}`,
    kind: { env: "环境变量", file: "文件" } as Record<string, string>,
    show: (name: string) => `显示 ${name}`,
    hide: (name: string) => `隐藏 ${name}`,
    copy: (name: string) => `复制 ${name}`,
    remove: (name: string) => `删除 ${name}`,
  },
  confirmRemove: {
    title: "删除条目",
    message: (name: string) =>
      `删除「${name}」？开着同步时，另一台电脑上的也会删除。旧值留在本机历史里。`,
    confirm: "删除",
  },
  notify: {
    created: "已保存",
    removed: "已删除",
    copied: (seconds: number) => `已复制，${seconds} 秒后从剪贴板清除`,
  },
};
