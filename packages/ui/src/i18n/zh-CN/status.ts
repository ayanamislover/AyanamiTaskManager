import type { WorkItemStatus } from "@ayanami-task/protocol";

/**
 * 状态与枚举的叫法（ADR-018 第 1 节）。任务状态的中文以协议层为准统一成一套：
 * 待整理 / 可开始 / 已领取 / 进行中 / 受阻 / 等待用户 / 等待其他 Agent / 待验收 / 已完成 / 已取消。
 */
const workItem: Record<WorkItemStatus, string> = {
  BACKLOG: "待整理",
  READY: "可开始",
  CLAIMED: "已领取",
  IN_PROGRESS: "进行中",
  BLOCKED: "受阻",
  WAITING_AGENT: "等待其他 Agent",
  WAITING_USER: "等待用户",
  VERIFYING: "待验收",
  DONE: "已完成",
  CANCELLED: "已取消",
};

export const status = {
  workItem,
  /** 工作项状态之外、界面上按枚举值显示的其余叫法（项目生命周期、健康度、会话、角色、协作模式）。 */
  other: {
    OPEN: "待处理",
    PROMOTED: "已晋升",
    ARCHIVED: "已归档",
    TRASHED: "垃圾箱",
    ACTIVE: "活动",
    ON_TRACK: "正常",
    AT_RISK: "有风险",
    OFF_TRACK: "偏离计划",
    UNKNOWN: "未知",
    ONLINE: "在线",
    REMOTE: "在另一台电脑",
    CLOSED: "已关闭",
    PRIMARY: "主 Agent",
    SUBAGENT: "子 Agent",
    REVIEWER: "审阅者",
    OBSERVER: "观察者",
    SOLO: "单 Agent",
    AUTO: "自动判断",
    MULTI: "多 Agent",
  },
  priority: { LOW: "低", NORMAL: "普通", HIGH: "高", CRITICAL: "紧急" },
  progressSource: {
    NONE: "尚无进度",
    CHECKLIST: "检查项计算",
    CHILDREN: "子任务汇总",
    REPORTED: "人工报告",
    STATUS: "状态计算",
  },
  backupKind: {
    MANUAL: "手动备份",
    DAILY: "每日备份",
    WEEKLY: "每周备份",
    PRE_RESTORE: "恢复前的备份",
    PRE_ARCHIVE: "归档项目前的备份",
    PRE_TRASH: "删除项目前的备份",
    PRE_MIGRATION: "升级前的备份",
  },
  /** Agent 会话手上的工作状态（`agent_sessions.work_state`），Agent 页每个会话右上角。 */
  sessionWork: { PLANNING: "规划中", WORKING: "工作中", WAITING: "等待中", IDLE: "空闲" },
  integration: {
    NOT_INSTALLED: "未安装",
    INSTALLED: "已安装",
    NEEDS_UPDATE: "需要更新",
    MODIFIED: "内容被修改",
  },
  /** 任务正在等谁（`waitingOn`），与状态不是一回事。 */
  waitingOn: {
    AGENT: "等待 Agent",
    USER: "等待用户",
    EXTERNAL: "等待外部条件",
  },
  waitingOnOther: (who: string) => `等待 ${who}`,
  phaseWithWaiting: (phase: string, waiting: string) => `${phase} · ${waiting}`,
};
