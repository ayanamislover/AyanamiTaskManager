export type KnowledgeSource = {
  type: "project_record" | "file" | "url" | "manual";
  reference: string;
  sourceVersion?: number | undefined;
  projectId?: string | undefined;
  recordId?: string | undefined;
};

export type KnowledgeContent = {
  slug: string;
  title: string;
  summary: string;
  useWhen?: string | undefined;
  tags?: string[] | undefined;
  aliases?: string[] | undefined;
  appliesTo?: string[] | undefined;
  bodyMarkdown: string;
  sourceRefs?: KnowledgeSource[] | undefined;
};

export type KnowledgeSaveInput = KnowledgeContent & {
  opId: string;
  id?: string | undefined;
  expectedVersion: number;
  expectedRevisionId?: string | undefined;
};

export type KnowledgeArchiveInput = {
  opId: string;
  id: string;
  expectedVersion: number;
  expectedRevisionId: string;
  archived: boolean;
};

export type KnowledgeSearchInput = {
  query?: string | undefined;
  tag?: string | undefined;
  includeArchived?: boolean | undefined;
  limit?: number | undefined;
  maxChars?: number | undefined;
  cursor?: string | undefined;
};

export type KnowledgeGetInput = {
  id: string;
  forEdit?: boolean | undefined;
  revisionId?: string | undefined;
  section?: string | undefined;
  maxChars?: number | undefined;
  cursor?: string | undefined;
};

export type KnowledgeRevision = {
  id: string;
  revision: number;
  revisionId: string;
  slug: string;
  title: string;
  summary: string;
  useWhen: string;
  tags: string[];
  aliases: string[];
  appliesTo: string[];
  bodyMarkdown: string;
  sourceRefs: KnowledgeSource[];
  createdAt: string;
  publishedBy?:
    | { type: "AGENT"; agentId: string; sessionId: string; projectId: string }
    | undefined;
};

export type KnowledgeEntry = KnowledgeRevision & {
  version: number;
  archived: boolean;
};

export type KnowledgeHit = Omit<KnowledgeEntry, "bodyMarkdown" | "sourceRefs" | "aliases">;

export type KnowledgeSearchPage = {
  hits: KnowledgeHit[];
  hasMore: boolean;
  nextCursor: string | null;
};

export type KnowledgeGetPage = KnowledgeEntry & {
  toc: Array<{ id: string; title: string; level: number }>;
  truncated: boolean;
  nextCursor: string | null;
};
