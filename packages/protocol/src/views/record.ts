export type RecordView = {
  id: string;
  key: string;
  kind: string;
  title: string;
  summary: string;
  detail: string;
  importance: string;
  scope: string;
  workItemKey: string | null;
  supersedes: string | null;
  status: "ACTIVE" | "SUPERSEDED" | "RETRACTED";
  topic: string | null;
  subjectKey: string | null;
  relatedRecords: string[];
  opId: string | null;
  sourceType: "USER" | "AGENT" | "SYSTEM" | "IMPORT";
  sourceActorId: string | null;
  sourceSessionId: string | null;
  sourceRef: string | null;
  createdAt: string;
  updatedAt: string;
};

export type RecordPage = {
  items: RecordView[];
  nextCursor: string | null;
  hasMore: boolean;
};
