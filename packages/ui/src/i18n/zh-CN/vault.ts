/** 「密钥库」页、项目页的授权开关与范围弹窗（ATM-D-797、ATM-D-810）。 */
export const vault = {
  title: "密钥库",
  syncing: "同步中",
  hostWithout: "这个 ATM 宿主没有密钥库。",
  loadFailed: "读不到密钥库，暂时无法显示。",
  unavailable: "密钥库当前不可用",
  unavailableTip:
    "密钥只有这台电脑的这个 Windows 账户解得开，重装系统或换账户后打不开，要从你另存的那份重新录入。密钥库不会退回明文，修复之前什么都不改。",
  tabs: { items: "密钥", access: "项目授权" },
  editor: {
    create: "新建密钥",
    edit: "编辑密钥",
    tip: "值加密后只存在本机；开着多台电脑同步时，再加密一层传到另一台电脑，由那台电脑解开后用自己的钥匙存好。",
    name: "名称",
    namePlaceholder: "例如：OPENAI_API_KEY",
    value: "值",
    unchanged: "留空则不变",
    save: "保存",
    saving: "保存中",
  },
  groups: {
    label: "分组",
    all: "全部",
    none: "未分组",
    create: "新分组…",
    name: "分组名称",
    move: "移到分组",
    moveHere: "移过去",
    rename: (group: string) => `重命名「${group}」`,
    renameConfirm: "重命名",
    dissolve: (group: string) => `解散「${group}」`,
    dissolveText: (count: number) =>
      `里面的 ${count} 项密钥会变成未分组，不会删除；能用它们的项目照旧能用。`,
    dissolveConfirm: "解散",
  },
  items: {
    empty: "还没有密钥",
    emptyText: "在这里新建，或者让 Agent 用 atm secret set 自己存。",
    noMatch: "没有符合的密钥",
    search: "搜索密钥",
    selectAll: "选中列出的全部密钥",
    selected: (count: number) => `已选 ${count} 项`,
    clear: "取消选择",
    synced: "已同步",
    pending: "待上传",
    local: "仅本机",
    from: (machine: string) => `来自 ${machine}`,
    file: "文件",
    show: (name: string) => `显示 ${name}`,
    hide: (name: string) => `隐藏 ${name}`,
    copy: (name: string) => `复制 ${name}`,
    edit: (name: string) => `编辑 ${name}`,
    remove: (name: string) => `删除 ${name}`,
  },
  confirmRemove: {
    title: "删除密钥",
    message: (name: string) =>
      `删除「${name}」？开着同步时，另一台电脑上的也会删除。旧值留在本机历史里。`,
    confirm: "删除",
  },
  access: {
    title: "哪些项目能取用",
    tip: "打开后，这个项目的 Agent 跑命令时可以带上选定的密钥，不再逐次询问，直到关掉；每次都有使用记录。输出里的值会遮掉，但挡不住有意的读取，只开给信得过的项目。",
    toggle: (project: string) => `允许 ${project} 取用密钥`,
    change: (project: string) => `选择 ${project} 能取用的密钥`,
    scope: (access: { scope: "ALL" | "SELECTED"; itemIds: string[]; groups: string[] }) => {
      const { groups, itemIds } = access;
      if (access.scope === "ALL") return "全部";
      if (!groups.length) return `${itemIds.length} 项`;
      return itemIds.length ? `${groups.length} 组 + ${itemIds.length} 项` : `${groups.length} 组`;
    },
    empty: "还没有项目",
  },
  scope: {
    title: (project: string) => `${project} 能取用的密钥`,
    aria: "范围",
    choices: { ALL: "全部", SELECTED: "仅选中的" },
    allText: (count: number) => `现有的 ${count} 项，以及以后新加的。`,
    wholeGroup: (group: string) => `整组：${group}`,
    later: "包括以后进组的",
    allow: "授权",
    save: "保存",
  },
  notify: {
    allowed: "已授权",
    revoked: "已关闭授权",
    saved: "已保存",
    removed: "已删除",
    moved: (group: string) => `已移到「${group}」`,
    ungrouped: "已移出分组",
    copied: (seconds: number) => `已复制，${seconds} 秒后从剪贴板清除`,
  },
};
