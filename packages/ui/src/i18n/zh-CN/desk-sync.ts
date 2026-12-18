/**
 * 多台电脑同步：设置页「多台电脑」面板（ADR-019 WI-11 最小）。项目代码、本机名、配对码是数据，原样显示。
 * 补充说明一律放进 info 图标的悬停提示（`*Tip`），面板上不放常驻的说明段落。
 */
export const deskSync = {
  title: "多台电脑",
  lamp: { off: "未开启", ok: "正常", connecting: "连接中", error: "出错", paused: "已暂停" },
  hostWithout: "这个 ATM 宿主没有启用多台电脑同步。",
  loadFailed: "同步状态没能读出来，暂时无法显示或修改。",
  setup: {
    enableTitle: "开启同步",
    enableTip:
      "在这台电脑上新建同步空间并上传现有项目，再把配对码给另一台电脑。中继沿用「手机同步」里保存的那一个。",
    relayMissing: "先在「手机同步」里保存中继地址和 token",
    joinTitle: "加入",
    joinTip: "在已经开启同步的电脑上点「获取配对码」，复制过来粘贴。本机原有的项目只留在本机。",
    codeLabel: "配对码",
    codePlaceholder: "atmd1:…",
    codeMissing: "先粘贴配对码",
    left: "这台电脑退出过同步，暂时不能重新加入",
  },
  actions: {
    enable: "开启同步",
    enabling: "正在开启",
    join: "加入",
    joining: "正在加入",
    syncNow: "立即同步",
    syncing: "正在同步",
    pairing: "获取配对码",
    leave: "退出同步",
    resume: "继续同步",
    resuming: "正在继续",
  },
  facts: {
    machine: "本机",
    lastSync: "最近同步",
    result: "结果",
    pending: "等待中的修改",
  },
  pendingTip:
    "还没传上去的修改，加上已经收到、暂时还用不上的修改（例如两台电脑在同一个项目里用了同一个编号，要等另一边的修改先到）。之后的同步会自动处理。",
  site: (site: number) => `${site} 号机`,
  result: {
    ok: (uploaded: number, received: number) => `成功 · 上传 ${uploaded} · 收到 ${received}`,
    failed: "失败",
    none: "还没有同步过",
  },
  roundFailed: (reason: string) => `最近一次同步失败：${reason}`,
  quotaFull: "云端存储已满，本机的修改暂时传不上去",
  quotaFullTip: "请在中继上清理旧数据或扩容，然后点「立即同步」。",
  cloudNearFull: (percent: number) => `云端存储已用 ${percent}%，快到中继的上限了`,
  cloudAtLimit: "云端存储已满：已到中继的上限，新的修改会传不上去",
  cloudNearFullTip:
    "多台电脑同步还不会自动清理云端的旧记录，用量只增不减。请在中继的 relay.env 里调高 ATM_RELAY_MAX_DOCUMENTS（文档数）或 ATM_RELAY_MAX_APP_BYTES（字节数）后重建中继；写满后电脑和手机都传不上去。",
  credentialsMissing: "这台电脑在同步空间里，但找不到同步密钥，暂时无法同步",
  credentialsMissingTip:
    "通常是恢复过一份开着同步的整库备份，密钥文件没跟着回来。可以先退出同步，本机数据会原样保留。",
  paused: "检测到库被外部修改，已暂停上传",
  pausedTip:
    "继续同步会把本机当前内容作为新修改发出；与另一台电脑重叠的修改按较新的为准，另一版保留在冲突记录里。",
  projects: {
    title: "同步中的项目",
    empty: "还没有项目在同步",
    kb: "知识库",
    vault: "密钥库",
    vaultState: (items: number) => `同步中 · ${items}`,
    state: { ACTIVE: "同步中", DETACHED: "只在本机", LEFT: "已退出" } as Record<string, string>,
  },
  skipped: {
    title: "这些只保留在本机，没有加入同步：",
    reason: {
      SAME_ID_LOCAL: "本机已有同一个项目",
      SAME_CODE_OTHER_ID: "本机有同代码的另一个项目",
      KB_NOT_EMPTY: "本机知识库已有内容",
    } as Record<string, string>,
  },
  pairing: {
    label: "配对码",
    copy: "复制",
    copied: "配对码已复制，粘贴到另一台电脑后请清空剪贴板",
    regenerate: "重新获取",
    countdown: (time: string) => `${time} 后隐藏`,
    tip: "配对码里有中继 token 和同步密钥，只在自己的电脑上用。24 小时内有效。",
  },
  confirmLeave: {
    title: "退出同步",
    message:
      "退出后这台电脑不再收发修改，本机数据原样保留。当前版本退出后暂时不能重新加入同一个同步空间。",
    confirm: "退出同步",
  },
  notify: {
    enabled: "已开启多台电脑同步",
    joined: "已加入同步",
    left: "已退出同步",
    synced: "同步完成",
    resumed: "已继续同步",
  },
  copyFailed: (message: string) => `复制失败：${message}`,
};
