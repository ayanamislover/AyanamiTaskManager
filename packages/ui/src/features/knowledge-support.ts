import type {
  AyanamiClient,
  KnowledgeEntry,
  KnowledgeGetPage,
  KnowledgeSource,
} from "@ayanami-task/client";
import type { Catalog, I18n } from "../i18n/index.js";

export type KnowledgeDraftSeed = {
  title: string;
  summary: string;
  bodyMarkdown: string;
  sourceRefs: KnowledgeSource[];
};

export type KnowledgeForm = {
  id?: string;
  version: number;
  revisionId?: string;
  archived: boolean;
  slug: string;
  title: string;
  summary: string;
  useWhen: string;
  tags: string[];
  aliases: string[];
  appliesTo: string[];
  bodyMarkdown: string;
  sourceRefs: KnowledgeSource[];
};

/**
 * 界面自己发现的问题（不是服务端错误）：带目录里的 key，显示时按当前语言取文字，
 * 不把中文句子塞进 `Error.message` 再交给 `errorText`（英文下会变成不带内容的兜底）。
 */
export class KnowledgeProblem extends Error {
  constructor(readonly problem: keyof Catalog["knowledge"]["problems"]) {
    super(problem);
    this.name = "KnowledgeProblem";
  }
}

/** 知识库页面显示错误：界面自己发现的问题取目录，其余经 `errorText`。 */
export function knowledgeErrorText(error: unknown, i18n: I18n): string {
  return error instanceof KnowledgeProblem
    ? i18n.t.knowledge.problems[error.problem]
    : i18n.errorText(error);
}

/**
 * 编辑器与详情顶部的提示条。状态里存描述、不存译好的句子（ADR-018 第 1 节），
 * 切换语言后跟着变。
 */
export type KnowledgeNotice =
  | { kind: "fromRecord" | "newDraft" | "fileSourceAdded" | "fileSourceDuplicate" | "kept" }
  | { kind: "unsaved"; action: PendingNavigation["kind"] }
  | { kind: "imported"; outcome: "added" | "duplicate" }
  | { kind: "imported"; outcome: "overLimit" | "kept"; count: number }
  | { kind: "revisionLoaded"; revision: number };

export function knowledgeNoticeText(notice: KnowledgeNotice | null, t: Catalog): string {
  if (!notice) return "";
  const text = t.knowledge.notice;
  switch (notice.kind) {
    case "unsaved":
      return text.unsaved[notice.action];
    case "imported":
      if (notice.outcome === "overLimit") {
        return text.imported.overLimit(notice.count, KNOWLEDGE_SOURCE_LIMIT);
      }
      if (notice.outcome === "kept") return text.imported.kept(notice.count);
      return text.imported[notice.outcome];
    case "revisionLoaded":
      return text.revisionLoaded(notice.revision);
    default:
      return text[notice.kind];
  }
}

export type PendingNavigation =
  | { kind: "select"; id: string }
  | { kind: "create" }
  | { kind: "import"; file: File }
  | { kind: "revision"; revisionId: string };

export const emptyForm = (): KnowledgeForm => ({
  version: 0,
  archived: false,
  slug: "",
  title: "",
  summary: "",
  useWhen: "",
  tags: [],
  aliases: [],
  appliesTo: [],
  bodyMarkdown: "",
  sourceRefs: [],
});

export function formFromEntry(entry: KnowledgeEntry): KnowledgeForm {
  return {
    id: entry.id,
    version: entry.version,
    revisionId: entry.revisionId,
    archived: entry.archived,
    slug: entry.slug,
    title: entry.title,
    summary: entry.summary,
    useWhen: entry.useWhen,
    tags: entry.tags,
    aliases: entry.aliases,
    appliesTo: entry.appliesTo,
    bodyMarkdown: entry.bodyMarkdown,
    sourceRefs: entry.sourceRefs,
  };
}

export function listValue(value: string): string[] {
  return value
    .split(/[\n,，、]/u)
    .map((item) => item.trim())
    .filter(Boolean);
}

export function displayList(values: string[], t: Catalog): string {
  return values.join(t.knowledge.listSeparator);
}

export const KNOWLEDGE_SOURCE_LIMIT = 30;

export type ImportedFileSourceOutcome = "added" | "duplicate" | "at-capacity";

function fileReferenceName(reference: string): string {
  return reference.split(/[\\/]/u).at(-1) ?? reference;
}

/**
 * Add the imported file as provenance without ever dropping the metadata that
 * was already in the draft. A full list is returned unchanged and the caller
 * can show an explicit repair hint instead of creating an invalid 31-source
 * payload or silently trimming an existing source.
 */
export function mergeImportedFileSource(
  sourceRefs: KnowledgeSource[],
  fileName: string,
): { sourceRefs: KnowledgeSource[]; outcome: ImportedFileSourceOutcome } {
  const duplicate = sourceRefs.some(
    (source) => source.type === "file" && fileReferenceName(source.reference) === fileName,
  );
  if (duplicate) return { sourceRefs: [...sourceRefs], outcome: "duplicate" };
  if (sourceRefs.length >= KNOWLEDGE_SOURCE_LIMIT) {
    return { sourceRefs: [...sourceRefs], outcome: "at-capacity" };
  }
  return {
    sourceRefs: [...sourceRefs, { type: "file", reference: fileName }],
    outcome: "added",
  };
}

export function slugFromName(name: string): string {
  const withoutExtension = name.replace(/\.[^.]+$/u, "").trim();
  return withoutExtension
    .toLocaleLowerCase()
    .replace(/[^\p{Letter}\p{Number}\u4e00-\u9fff]+/gu, "-")
    .replace(/^-+|-+$/gu, "")
    .slice(0, 160);
}

export function exportMarkdown(form: KnowledgeForm): void {
  // JSON front matter keeps newlines, colons, quotes and `---` in user text
  // round-trippable. File references are reduced to their visible basename;
  // the browser cannot expose a local path and exports must not invent one.
  const sourceRefs = form.sourceRefs.map((source) =>
    source.type === "file"
      ? { ...source, reference: source.reference.split(/[\\/]/u).at(-1) ?? source.reference }
      : source,
  );
  const metadata = {
    title: form.title,
    slug: form.slug,
    summary: form.summary,
    useWhen: form.useWhen,
    tags: form.tags,
    aliases: form.aliases,
    appliesTo: form.appliesTo,
    sourceRefs,
  };
  const frontMatter = `---json\n${JSON.stringify(metadata, null, 2)}\n---\n\n`;
  const blob = new Blob([frontMatter, form.bodyMarkdown], {
    type: "text/markdown;charset=utf-8",
  });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = `${form.slug || "knowledge"}.md`;
  anchor.click();
  URL.revokeObjectURL(url);
}

export function validSourceRefs(value: unknown): KnowledgeSource[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((candidate): KnowledgeSource[] => {
    if (!candidate || typeof candidate !== "object" || Array.isArray(candidate)) return [];
    const source = candidate as Record<string, unknown>;
    if (
      !["project_record", "file", "url", "manual"].includes(String(source.type)) ||
      typeof source.reference !== "string" ||
      !source.reference.trim()
    )
      return [];
    const type = source.type as KnowledgeSource["type"];
    const common = { type, reference: source.reference } as KnowledgeSource;
    if (type === "project_record") {
      if (
        typeof source.projectId !== "string" ||
        typeof source.recordId !== "string" ||
        !Number.isInteger(source.sourceVersion) ||
        Number(source.sourceVersion) < 0
      )
        return [];
      return [
        {
          ...common,
          projectId: source.projectId,
          recordId: source.recordId,
          sourceVersion: Number(source.sourceVersion),
        },
      ];
    }
    if (
      source.sourceVersion !== undefined &&
      (!Number.isInteger(source.sourceVersion) || Number(source.sourceVersion) < 0)
    )
      return [];
    return [
      {
        ...common,
        ...(typeof source.sourceVersion === "number"
          ? { sourceVersion: source.sourceVersion }
          : {}),
        ...(typeof source.projectId === "string" ? { projectId: source.projectId } : {}),
        ...(typeof source.recordId === "string" ? { recordId: source.recordId } : {}),
      },
    ];
  });
}

export function importedMarkdown(content: string): {
  metadata: Partial<
    Pick<
      KnowledgeForm,
      "title" | "slug" | "summary" | "useWhen" | "tags" | "aliases" | "appliesTo" | "sourceRefs"
    >
  >;
  bodyMarkdown: string;
} {
  const match = /^---json\s*\n([\s\S]*?)\n---\s*(?:\n|$)/u.exec(content);
  if (!match) return { metadata: {}, bodyMarkdown: content };
  try {
    const raw = JSON.parse(match[1]!) as Record<string, unknown>;
    const list = (value: unknown): string[] | undefined =>
      Array.isArray(value) && value.every((item) => typeof item === "string") ? value : undefined;
    const tags = list(raw.tags);
    const aliases = list(raw.aliases);
    const appliesTo = list(raw.appliesTo);
    return {
      metadata: {
        ...(typeof raw.title === "string" ? { title: raw.title } : {}),
        ...(typeof raw.slug === "string" ? { slug: raw.slug } : {}),
        ...(typeof raw.summary === "string" ? { summary: raw.summary } : {}),
        ...(typeof raw.useWhen === "string" ? { useWhen: raw.useWhen } : {}),
        ...(tags === undefined ? {} : { tags }),
        ...(aliases === undefined ? {} : { aliases }),
        ...(appliesTo === undefined ? {} : { appliesTo }),
        ...(Array.isArray(raw.sourceRefs) ? { sourceRefs: validSourceRefs(raw.sourceRefs) } : {}),
      },
      bodyMarkdown: content.slice(match[0].length),
    };
  } catch {
    // Invalid metadata is just Markdown; never discard user content on import.
    return { metadata: {}, bodyMarkdown: content };
  }
}

export function sourceLabel(source: KnowledgeSource, t: Catalog): string {
  if (source.type === "project_record") {
    return `${source.projectId ?? t.knowledge.sourceProject} · ${source.reference}${source.sourceVersion === undefined ? "" : ` · ${t.knowledge.revision(source.sourceVersion)}`}`;
  }
  return `${source.type} · ${source.reference}`;
}

export async function readFullEntry(
  entries: AyanamiClient["knowledge"],
  id: string,
  revisionId?: string,
): Promise<KnowledgeGetPage> {
  let page = await entries.get(id, {
    maxChars: 600_000,
    ...(revisionId === undefined ? {} : { revisionId }),
  });
  const firstPage = page;
  const fixedRevision = firstPage.revision;
  const fixedRevisionId = firstPage.revisionId;
  const fixedId = firstPage.id;
  const body = [page.bodyMarkdown];
  const seen = new Set<string>();
  while (page.nextCursor) {
    if (seen.has(page.nextCursor)) throw new KnowledgeProblem("cursorRepeated");
    seen.add(page.nextCursor);
    page = await entries.get(id, { cursor: page.nextCursor, maxChars: 600_000 });
    if (
      page.id !== fixedId ||
      page.revision !== fixedRevision ||
      page.revisionId !== fixedRevisionId
    )
      throw new KnowledgeProblem("inconsistentPage");
    body.push(page.bodyMarkdown);
  }
  return { ...firstPage, bodyMarkdown: body.join(""), truncated: false, nextCursor: null };
}
