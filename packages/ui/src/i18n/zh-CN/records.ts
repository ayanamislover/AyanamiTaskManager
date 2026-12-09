import type { RecordKind } from "@ayanami-task/protocol";

/** 项目记录（ADR-018 第 7 节第 2 批）：记录列表与新建记录对话框。重要性选项用 `status.priority`。 */
const kind: Record<RecordKind, string> = {
  DECISION: "决策",
  CONSTRAINT: "约束",
  FACT: "事实",
  RISK: "风险",
  REFERENCE: "参考",
  LESSON: "经验",
  VERIFICATION: "验证",
  WAIVER: "豁免",
};

export const records = {
  kind,
  /** 记录由谁写下（`sourceType`）；认不得的按系统算。 */
  source: { USER: "用户", AGENT: "Agent", IMPORT: "导入", SYSTEM: "系统" },
  topic: (topic: string) => `主题：${topic}`,
  subjectKey: (key: string) => `主题标识：${key}`,
  related: (keys: readonly string[]) => `相关记录：${keys.join("、")}`,
  showDetail: "查看详情",
  extractKnowledge: "提炼为共享知识草稿",
  emptyTitle: "还没有项目记录",
  emptyText: "把决策、约束、风险和验证保存为持久上下文。",
  create: {
    title: "新建项目记录",
    kind: "类型",
    kindAria: "记录类型",
    importance: "重要性",
    importanceAria: "记录重要性",
    topic: "主题（可选，用于发现相关记录）",
    topicPlaceholder: "例如：release/1.0.16 或 review/candidate-a",
    subjectKey: "主题标识（可选）",
    subjectKeyPlaceholder: "例如：candidate:release-v1",
    fieldTitle: "标题",
    summary: "摘要",
    detail: "详细内容",
    submit: "保存记录",
    saved: "项目记录已保存",
  },
};
