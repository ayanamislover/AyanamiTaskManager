/**
 * 多台电脑同步：设置页「多台电脑」面板（ADR-019 WI-11 最小，局域网直连见 ADR-021）。项目代码、电脑名、地址、码是数据，
 * 原样显示。补充说明一律放进 info 图标的悬停提示（`*Tip`），面板上不放常驻的说明段落。
 */
export const deskSync = {
  title: "多台电脑",
  lamp: {
    off: "未开启",
    waiting: "等待连接",
    ok: "正常",
    away: "对方不在线",
    connecting: "连接中",
    error: "出错",
    paused: "已暂停",
  },
  hostWithout: "这个 ATM 宿主没有启用多台电脑同步。",
  loadFailed: "同步状态没能读出来，暂时无法显示或修改。",
  /** Windows：按 Mac 上显示的地址和码连过去。 */
  connect: {
    title: "连到 Mac",
    tip: "在 Mac 的「设置 → 多台电脑」里点「让另一台电脑连到这台」，就会显示地址和码。这台电脑的项目会传过去，Mac 上原有的项目只留在 Mac。",
    address: "Mac 上显示的地址",
    addressPlaceholder: "mac-mini.local",
    code: "Mac 上显示的码",
    codePlaceholder: "XXXXX-XXXXX-XXXXX-XXXXX",
    missing: "先填地址和码",
  },
  /** Mac：当主机，等另一台连过来。 */
  host: {
    intro: "和 Windows 电脑接力做同一批任务",
    tip: "那台电脑的项目会传过来，这台原有的项目只留在这台。两台要在同一个网络里，这台要一直开着 ATM。",
    fill: "在另一台电脑的「设置 → 多台电脑」里填地址和码",
    address: "地址",
    /** 那台电脑认不出名字时，改填 IP 地址。 */
    otherAddresses: (addresses: string) => `连不上时改填 ${addresses}`,
    code: "码",
    copy: "复制",
    copyAddress: "复制地址",
    copyCode: "复制码",
    copiedAddress: "地址已复制",
    copiedCode: "码已复制",
  },
  /** 自建中继：开启与加入。 */
  setup: {
    summary: "改用自建中继",
    enableTitle: "开启同步",
    enableTip:
      "在这台电脑上新建同步空间并上传现有项目，再把配对码给另一台电脑。中继沿用「手机同步」里保存的那一个。",
    relayMissing: "先在「手机同步」里保存中继地址和 token",
    joinTitle: "加入",
    joinTip: "在已经开启同步的电脑上点「获取配对码」，复制过来粘贴。本机原有的项目只留在本机。",
    codeLabel: "配对码",
    codePlaceholder: "atmd1:…",
    codeMissing: "先粘贴配对码",
  },
  actions: {
    connect: "连接",
    connecting: "正在连接",
    host: "让另一台电脑连到这台",
    hosting: "正在准备",
    stop: "停止",
    showCode: "查看地址和码",
    hideCode: "收起地址和码",
    address: "修改地址",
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
    peer: "另一台电脑",
    noPeer: "还没有加入",
    link: "连接方式",
    lastSeen: "上次在线",
    /** 主机重启之后，对方还没来过。 */
    notSeen: "还没连上",
    lastSync: "最近同步",
    pending: "等待中的修改",
  },
  link: {
    host: "局域网 · 本机是主机",
    lan: (address: string) => `局域网 · ${address}`,
    relay: "自建中继",
  },
  nameSeparator: "、",
  /** 名册还没读到时怎么称呼对方。 */
  otherComputer: "另一台电脑",
  delivery: {
    delivered: (name: string) => `${name} 已收到全部修改，可以关掉这台电脑`,
    sending: (name: string, count: number) => `还有 ${count} 处修改正在传给 ${name}`,
    waiting: (name: string, count: number) =>
      `还有 ${count} 处修改没传到 ${name}，它连上后会自动传`,
    away: (name: string) => `现在连不上 ${name}`,
    awayTip:
      "它没开机、没开 ATM，或者不在同一个网络里时都是这样，回来后会自动接着传。它的地址变了就点「修改地址」。",
    uploaded: "全部修改已上传，可以关掉这台电脑",
    uploading: (count: number) => `还有 ${count} 处修改没传上去`,
  },
  pendingTip:
    "已经收到、暂时还用不上的修改（例如两台电脑在同一个项目里用了同一个编号，要等另一边的修改先到）。之后的同步会自动处理。",
  site: (site: number) => `${site} 号机`,
  result: {
    ok: (uploaded: number, received: number) => `上传 ${uploaded} · 收到 ${received}`,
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
    "通常是恢复过一份开着同步的整库备份，密钥文件没跟着回来。先退出同步再重新连接，本机数据会原样保留。",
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
    title: "这些没有同步，两台各是各的：",
    reason: {
      SAME_ID_LOCAL: "本机已有同一个项目",
      SAME_CODE_OTHER_ID: "两台各有一个同代码的项目；这台的不要了就永久删除，会自动接上另一台的",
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
  editAddress: {
    title: "修改地址",
    label: "Mac 上现在显示的地址",
    confirm: "保存",
  },
  confirmLeave: {
    title: "退出同步",
    message: "退出后这台电脑不再收发修改，本机数据原样保留。以后可以重新连接。",
    hostMessage:
      "退出后另一台电脑连不上这台，两台的数据都原样保留。以后可以重新开启，到时会换一个新码。",
    confirm: "退出同步",
  },
  confirmStop: {
    title: "停止等待",
    message: "停止后现在这个码就作废了。以后可以重新开启，到时会换一个新码。",
    confirm: "停止",
  },
  notify: {
    connected: "已连接",
    addressChanged: "地址已更新",
    stopped: "已停止等待",
    enabled: "已开启多台电脑同步",
    joined: "已加入同步",
    left: "已退出同步",
    synced: "同步完成",
    resumed: "已继续同步",
  },
  copyFailed: (message: string) => `复制失败：${message}`,
};
