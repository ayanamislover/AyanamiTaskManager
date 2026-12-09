import type { Messages } from "../types.js";
import type { records as zh } from "../zh-CN/records.js";

export const records: Messages<typeof zh> = {
  kind: {
    DECISION: "Decision",
    CONSTRAINT: "Constraint",
    FACT: "Fact",
    RISK: "Risk",
    REFERENCE: "Reference",
    LESSON: "Lesson",
    VERIFICATION: "Verification",
    WAIVER: "Waiver",
  },
  source: { USER: "User", AGENT: "Agent", IMPORT: "Import", SYSTEM: "System" },
  topic: (topic) => `Topic: ${topic}`,
  subjectKey: (key) => `Subject key: ${key}`,
  related: (keys) => `Related records: ${keys.join(", ")}`,
  showDetail: "Show details",
  extractKnowledge: "Draft a shared knowledge entry",
  emptyTitle: "No project records yet",
  emptyText: "Save decisions, constraints, risks and verifications as lasting context.",
  create: {
    title: "New project record",
    kind: "Kind",
    kindAria: "Record kind",
    importance: "Importance",
    importanceAria: "Record importance",
    topic: "Topic (optional, helps find related records)",
    topicPlaceholder: "e.g. release/1.0.16 or review/candidate-a",
    subjectKey: "Subject key (optional)",
    subjectKeyPlaceholder: "e.g. candidate:release-v1",
    fieldTitle: "Title",
    summary: "Summary",
    detail: "Details",
    submit: "Save record",
    saved: "Project record saved",
  },
};
