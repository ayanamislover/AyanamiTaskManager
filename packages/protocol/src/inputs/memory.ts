import type { RecordKind } from "../domain.js";
import type { Priority } from "../work-item.js";

export type RecordInput = {
  project: string;
  session: string;
  opId: string;
  kind: RecordKind;
  title: string;
  summary: string;
  detail?: string | undefined;
  importance?: Priority | undefined;
  scope?: string | undefined;
  workItemKey?: string | null | undefined;
  supersedes?: string | null | undefined;
  topic?: string | null | undefined;
  subjectKey?: string | null | undefined;
};

export type SearchHit = {
  entityType: string;
  entityKey: string;
  title: string;
  snippet: string;
  updatedAt: string;
  project?: string | null | undefined;
};

export type SearchPage = {
  hits: SearchHit[];
  nextCursor: string | null;
  hasMore: boolean;
};
