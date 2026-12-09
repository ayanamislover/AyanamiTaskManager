import { useEffect, useMemo, useRef, useState } from "react";
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { PlusIcon as Plus } from "@phosphor-icons/react/dist/icons/Plus";
import type { AyanamiClient, KnowledgeSaveInput } from "@ayanami-task/client";
import { Empty, ErrorState, LoadingRows, MutationErrorAlert } from "../components/async-state.js";
import type { Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { KnowledgeDetail } from "./knowledge-detail.js";
import { KnowledgeEditor } from "./knowledge-editor.js";
import { KnowledgeActions } from "./knowledge-actions.js";
import {
  emptyForm,
  formFromEntry,
  importedMarkdown,
  KNOWLEDGE_SOURCE_LIMIT,
  KnowledgeProblem,
  knowledgeErrorText,
  knowledgeNoticeText,
  mergeImportedFileSource,
  readFullEntry,
  displayList,
  slugFromName,
  type KnowledgeDraftSeed,
  type KnowledgeForm,
  type KnowledgeNotice,
  type PendingNavigation,
} from "./knowledge-support.js";
import type { KnowledgeSaveOverrides } from "./knowledge-editor.js";

export type { KnowledgeDraftSeed } from "./knowledge-support.js";

export function KnowledgePage({
  client,
  notify,
  draft,
  onDraftConsumed,
}: {
  client: AyanamiClient;
  notify: Notify;
  draft?: KnowledgeDraftSeed | null;
  onDraftConsumed?: () => void;
}) {
  const queryClient = useQueryClient();
  const i18n = useI18n();
  const t = i18n.t.knowledge;
  const [queryText, setQueryText] = useState("");
  const [tagFilter, setTagFilter] = useState("");
  const [includeArchived, setIncludeArchived] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [form, setForm] = useState<KnowledgeForm>(() => emptyForm());
  const [showHistory, setShowHistory] = useState(false);
  const [historyNotice, setHistoryNotice] = useState<KnowledgeNotice | null>(null);
  const [pendingImportedFileSource, setPendingImportedFileSource] = useState<string | null>(null);
  const [pendingNavigation, setPendingNavigation] = useState<PendingNavigation | null>(null);
  const [searchGeneration, setSearchGeneration] = useState(0);
  const saveOperation = useRef<{ fingerprint: string; opId: string } | null>(null);
  const archiveOperation = useRef<{ fingerprint: string; opId: string } | null>(null);
  const navigationEpoch = useRef(0);
  const search = client.knowledge.search;
  const entries = client.knowledge;
  const invalidateNavigation = () => {
    navigationEpoch.current += 1;
    return navigationEpoch.current;
  };
  const searchQuery = useMemo(
    () => ({
      query: queryText,
      ...(tagFilter.trim() ? { tag: tagFilter.trim() } : {}),
      includeArchived,
      limit: 50,
      maxChars: 50_000,
    }),
    [includeArchived, queryText, tagFilter],
  );
  const results = useInfiniteQuery({
    queryKey: ["knowledge", "search", queryText, tagFilter, includeArchived, searchGeneration],
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) =>
      search({ ...searchQuery, ...(pageParam === undefined ? {} : { cursor: pageParam }) }),
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
  });
  const detail = useQuery({
    queryKey: ["knowledge", "entry", selectedId],
    queryFn: () => readFullEntry(entries, selectedId!),
    enabled: Boolean(selectedId),
  });
  const history = useInfiniteQuery({
    queryKey: ["knowledge", "history", selectedId],
    initialPageParam: undefined as number | undefined,
    queryFn: ({ pageParam }) => entries.history(selectedId!, pageParam, 50),
    getNextPageParam: (lastPage) => lastPage.nextRevision ?? undefined,
    enabled: Boolean(selectedId && showHistory),
  });
  const hits = results.data?.pages.flatMap((page) => page.hits) ?? [];
  const hasSearchError = Boolean(results.error);
  const currentEntry = detail.data;
  const historyRevisions = history.data?.pages.flatMap((page) => page.revisions) ?? [];

  useEffect(() => {
    if (!selectedId || !detail.data || editing || dirty) return;
    setForm(formFromEntry(detail.data));
  }, [detail.data, dirty, editing, selectedId]);

  useEffect(() => {
    if (selectedId || !hits.length || editing) return;
    setSelectedId(hits[0]!.id);
  }, [editing, hits, selectedId]);

  const save = useMutation({
    mutationFn: (overrides: KnowledgeSaveOverrides = {}) => {
      invalidateNavigation();
      const saveForm: KnowledgeForm = { ...form, ...overrides };
      const fingerprint = JSON.stringify({
        id: saveForm.id ?? null,
        expectedVersion: saveForm.id ? saveForm.version : 0,
        expectedRevisionId: saveForm.id ? (saveForm.revisionId ?? null) : null,
        slug: saveForm.slug,
        title: saveForm.title,
        summary: saveForm.summary,
        useWhen: saveForm.useWhen,
        tags: saveForm.tags,
        aliases: saveForm.aliases,
        appliesTo: saveForm.appliesTo,
        bodyMarkdown: saveForm.bodyMarkdown,
        sourceRefs: saveForm.sourceRefs,
      });
      if (!saveOperation.current || saveOperation.current.fingerprint !== fingerprint) {
        saveOperation.current = { fingerprint, opId: `ui-knowledge-${crypto.randomUUID()}` };
      }
      const input: KnowledgeSaveInput = {
        opId: saveOperation.current.opId,
        expectedVersion: saveForm.id ? saveForm.version : 0,
        ...(saveForm.id === undefined || saveForm.revisionId === undefined
          ? {}
          : { expectedRevisionId: saveForm.revisionId }),
        ...(saveForm.id === undefined ? {} : { id: saveForm.id }),
        slug: saveForm.slug,
        title: saveForm.title,
        summary: saveForm.summary,
        useWhen: saveForm.useWhen,
        tags: saveForm.tags,
        aliases: saveForm.aliases,
        appliesTo: saveForm.appliesTo,
        bodyMarkdown: saveForm.bodyMarkdown,
        sourceRefs: saveForm.sourceRefs,
      };
      return entries.save(input);
    },
    onSuccess: async (entry) => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["knowledge", "search"] }),
        queryClient.invalidateQueries({ queryKey: ["knowledge", "entry", entry.id] }),
        queryClient.invalidateQueries({ queryKey: ["knowledge", "history", entry.id] }),
      ]);
      setSelectedId(entry.id);
      setForm(formFromEntry(entry));
      setDirty(false);
      setPendingImportedFileSource(null);
      setEditing(false);
      setHistoryNotice(null);
      saveOperation.current = null;
      notify(form.id ? t.notify.saved : t.notify.created);
    },
  });
  const archive = useMutation({
    mutationFn: () => {
      invalidateNavigation();
      if (!form.id || !form.revisionId) throw new KnowledgeProblem("missingRevision");
      const fingerprint = JSON.stringify({
        id: form.id,
        expectedVersion: form.version,
        expectedRevisionId: form.revisionId ?? null,
        archived: !form.archived,
      });
      if (!archiveOperation.current || archiveOperation.current.fingerprint !== fingerprint) {
        archiveOperation.current = {
          fingerprint,
          opId: `ui-knowledge-archive-${crypto.randomUUID()}`,
        };
      }
      return entries.archive({
        id: form.id,
        opId: archiveOperation.current.opId,
        expectedVersion: form.version,
        expectedRevisionId: form.revisionId,
        archived: !form.archived,
      });
    },
    onSuccess: async (entry) => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["knowledge", "search"] }),
        queryClient.invalidateQueries({ queryKey: ["knowledge", "entry", entry.id] }),
      ]);
      setForm(formFromEntry(entry));
      setDirty(false);
      archiveOperation.current = null;
      notify(entry.archived ? t.notify.archived : t.notify.restored);
    },
  });

  useEffect(() => {
    if (!draft || save.isPending) return;
    navigationEpoch.current += 1;
    setSelectedId(null);
    setEditing(true);
    setDirty(false);
    setPendingImportedFileSource(null);
    setHistoryNotice({ kind: "fromRecord" });
    setForm({
      ...emptyForm(),
      title: draft.title,
      slug: slugFromName(draft.title),
      summary: draft.summary,
      bodyMarkdown: draft.bodyMarkdown,
      sourceRefs: draft.sourceRefs,
    });
    onDraftConsumed?.();
  }, [draft, onDraftConsumed, save.isPending]);

  const updateField = <K extends keyof KnowledgeForm>(key: K, value: KnowledgeForm[K]) => {
    if (save.isPending) return;
    invalidateNavigation();
    setDirty(true);
    setForm((current) => ({ ...current, [key]: value }));
  };
  const selectEntryNow = (id: string) => {
    if (save.isPending) return;
    invalidateNavigation();
    setSelectedId(id);
    setEditing(false);
    setDirty(false);
    setShowHistory(false);
    setHistoryNotice(null);
  };
  const selectEntry = (id: string) => {
    if (save.isPending) return;
    if (editing && (dirty || !form.id)) {
      setPendingNavigation({ kind: "select", id });
      setHistoryNotice({ kind: "unsaved", action: "select" });
      return;
    }
    selectEntryNow(id);
  };
  const createDraft = () => {
    if (save.isPending) return;
    invalidateNavigation();
    setSelectedId(null);
    setForm(emptyForm());
    setEditing(true);
    setDirty(false);
    setPendingImportedFileSource(null);
    setShowHistory(false);
    setHistoryNotice({ kind: "newDraft" });
  };
  const startCreate = () => {
    if (save.isPending) return;
    if (editing && (dirty || !form.id)) {
      setPendingNavigation({ kind: "create" });
      setHistoryNotice({ kind: "unsaved", action: "create" });
      return;
    }
    createDraft();
  };
  const loadImportedFile = async (file: File) => {
    if (save.isPending) return;
    const operation = invalidateNavigation();
    const imported = importedMarkdown(await file.text());
    if (operation !== navigationEpoch.current || save.isPending) return;
    const metadata = imported.metadata;
    const sourceMerge = mergeImportedFileSource(metadata.sourceRefs ?? [], file.name);
    setSelectedId(null);
    setEditing(true);
    setDirty(false);
    setShowHistory(false);
    setPendingImportedFileSource(sourceMerge.outcome === "at-capacity" ? file.name : null);
    const count = sourceMerge.sourceRefs.length;
    setHistoryNotice(
      sourceMerge.outcome !== "at-capacity"
        ? { kind: "imported", outcome: sourceMerge.outcome }
        : {
            kind: "imported",
            outcome: count > KNOWLEDGE_SOURCE_LIMIT ? "overLimit" : "kept",
            count,
          },
    );
    setForm({
      ...emptyForm(),
      slug: metadata.slug ?? slugFromName(file.name),
      title: metadata.title ?? file.name.replace(/\.[^.]+$/u, ""),
      summary: metadata.summary ?? "",
      useWhen: metadata.useWhen ?? "",
      tags: metadata.tags ?? [],
      aliases: metadata.aliases ?? [],
      appliesTo: metadata.appliesTo ?? [],
      bodyMarkdown: imported.bodyMarkdown,
      sourceRefs: sourceMerge.sourceRefs,
    });
  };
  const importFile = async (file: File) => {
    if (save.isPending) return;
    if (editing && (dirty || !form.id)) {
      setPendingNavigation({ kind: "import", file });
      setHistoryNotice({ kind: "unsaved", action: "import" });
      return;
    }
    await loadImportedFile(file);
  };
  const loadRevision = async (revisionId: string) => {
    if (save.isPending) return;
    if (!currentEntry) return;
    const operation = invalidateNavigation();
    try {
      const old = await readFullEntry(entries, currentEntry.id, revisionId);
      if (operation !== navigationEpoch.current || save.isPending) return;
      setForm({
        ...formFromEntry(old),
        // Historical content is a draft, but its save must target the head that
        // was visible when the user chose it. The old revisionId is not a valid
        // optimistic-lock baseline and could reintroduce ABA after restore.
        version: currentEntry.version,
        revisionId: currentEntry.revisionId,
        archived: currentEntry.archived,
      });
      setEditing(true);
      setDirty(false);
      setShowHistory(false);
      setPendingImportedFileSource(null);
      setPendingNavigation(null);
      setHistoryNotice({ kind: "revisionLoaded", revision: old.revision });
    } catch (error) {
      notify(t.notify.revisionFailed(knowledgeErrorText(error, i18n)));
    }
  };
  const requestLoadRevision = (revisionId: string) => {
    if (save.isPending) return;
    if (editing && (dirty || !form.id)) {
      setPendingNavigation({ kind: "revision", revisionId });
      setHistoryNotice({ kind: "unsaved", action: "revision" });
      return;
    }
    void loadRevision(revisionId);
  };
  const discardAndContinue = () => {
    invalidateNavigation();
    const pending = pendingNavigation;
    setPendingNavigation(null);
    setEditing(false);
    setDirty(false);
    setPendingImportedFileSource(null);
    setHistoryNotice(null);
    if (!pending) {
      setForm(emptyForm());
      return;
    }
    if (pending.kind === "select") selectEntryNow(pending.id);
    else if (pending.kind === "create") createDraft();
    else if (pending.kind === "import") void loadImportedFile(pending.file);
    else void loadRevision(pending.revisionId);
  };
  const addPendingImportedFileSource = () => {
    if (save.isPending || !pendingImportedFileSource) return;
    const merged = mergeImportedFileSource(form.sourceRefs, pendingImportedFileSource);
    if (merged.outcome === "added") {
      updateField("sourceRefs", merged.sourceRefs);
      setPendingImportedFileSource(null);
      setHistoryNotice({ kind: "fileSourceAdded" });
    } else if (merged.outcome === "duplicate") {
      setPendingImportedFileSource(null);
      setHistoryNotice({ kind: "fileSourceDuplicate" });
    }
  };

  const noticeText = knowledgeNoticeText(historyNotice, i18n.t);

  return (
    <>
      <KnowledgeActions
        form={form}
        pending={save.isPending}
        onCreate={startCreate}
        onImport={importFile}
      />
      <div className="atm-knowledge-layout">
        <section className="atm-panel atm-knowledge-catalog" aria-label={t.catalog.aria}>
          <div className="atm-panel-head">
            <div>
              <h2>{t.catalog.title}</h2>
              <div className="atm-row-sub">{t.catalog.hint}</div>
            </div>
            <span className="atm-key">{hits.length}</span>
          </div>
          <div className="atm-panel-body atm-knowledge-search">
            <div className="atm-field">
              <label htmlFor="knowledge-search">{t.catalog.search}</label>
              <input
                id="knowledge-search"
                value={queryText}
                placeholder={t.catalog.searchPlaceholder}
                onChange={(event) => setQueryText(event.target.value)}
              />
            </div>
            <div className="atm-field">
              <label htmlFor="knowledge-tag-filter">{t.catalog.tagFilter}</label>
              <input
                id="knowledge-tag-filter"
                value={tagFilter}
                placeholder={t.catalog.tagPlaceholder}
                onChange={(event) => setTagFilter(event.target.value)}
              />
            </div>
            <label className="atm-check">
              <input
                type="checkbox"
                checked={includeArchived}
                onChange={(event) => setIncludeArchived(event.target.checked)}
              />
              <span>{t.catalog.includeArchived}</span>
            </label>
          </div>
          {results.isLoading ? (
            <LoadingRows count={5} />
          ) : results.error && !hits.length ? (
            <>
              <ErrorState error={results.error} />
              <div className="atm-panel-body">
                <button
                  className="atm-button"
                  type="button"
                  onClick={() => setSearchGeneration((generation) => generation + 1)}
                >
                  {t.catalog.retrySearch}
                </button>
              </div>
            </>
          ) : hits.length ? (
            <div className="atm-knowledge-list">
              {hits.map((hit) => (
                <button
                  className="atm-knowledge-list-item"
                  type="button"
                  data-selected={selectedId === hit.id ? "true" : "false"}
                  key={hit.id}
                  disabled={save.isPending}
                  onClick={() => selectEntry(hit.id)}
                >
                  <span className="atm-row-title">{hit.title}</span>
                  <span className="atm-row-sub">{hit.summary}</span>
                  <span className="atm-knowledge-list-meta">
                    {hit.tags.length ? displayList(hit.tags, i18n.t) : t.catalog.noTags} ·{" "}
                    {t.revision(hit.revision)}
                    {hit.archived ? ` · ${t.catalog.archived}` : ""}
                  </span>
                </button>
              ))}
              {hasSearchError ? (
                <div className="atm-panel-body">
                  <MutationErrorAlert error={results.error} prefix={t.catalog.nextPageFailed} />
                  <button
                    className="atm-button"
                    type="button"
                    onClick={() => setSearchGeneration((generation) => generation + 1)}
                  >
                    {t.catalog.restartSearch}
                  </button>
                </div>
              ) : null}
              {results.hasNextPage ? (
                <div className="atm-panel-body">
                  <button
                    className="atm-button"
                    type="button"
                    disabled={results.isFetchingNextPage}
                    onClick={() => void results.fetchNextPage()}
                  >
                    {results.isFetchingNextPage ? t.catalog.loadingMore : t.catalog.loadMore}
                  </button>
                </div>
              ) : null}
            </div>
          ) : (
            <Empty
              title={t.catalog.emptyTitle}
              text={t.catalog.emptyText}
              action={
                <button className="atm-button primary" type="button" onClick={startCreate}>
                  <Plus size={16} />
                  {t.catalog.createEntry}
                </button>
              }
            />
          )}
        </section>
        <section className="atm-panel atm-knowledge-detail" aria-label={t.detailAria}>
          {editing ? (
            <KnowledgeEditor
              form={form}
              pending={save.isPending}
              onChange={updateField}
              onDirty={() => {
                if (!save.isPending) {
                  invalidateNavigation();
                  setDirty(true);
                }
              }}
              onSave={(overrides) => save.mutate(overrides)}
              onRemoveSource={(index) => {
                updateField(
                  "sourceRefs",
                  form.sourceRefs.filter((_, sourceIndex) => sourceIndex !== index),
                );
              }}
              pendingFileSource={pendingImportedFileSource}
              onAddFileSource={addPendingImportedFileSource}
              onCancel={() => {
                if (pendingNavigation) {
                  discardAndContinue();
                  return;
                }
                if (form.id && detail.data) {
                  setForm(formFromEntry(detail.data));
                  setEditing(false);
                  setDirty(false);
                  setPendingImportedFileSource(null);
                  setHistoryNotice(null);
                } else {
                  setForm(emptyForm());
                  setEditing(false);
                  setDirty(false);
                  setPendingImportedFileSource(null);
                  setHistoryNotice(null);
                }
              }}
              error={save.error}
              notice={noticeText}
              discardPrompt={pendingNavigation !== null}
              onKeepDraft={() => {
                setPendingNavigation(null);
                setHistoryNotice({ kind: "kept" });
              }}
              onDiscardDraft={discardAndContinue}
            />
          ) : currentEntry ? (
            <KnowledgeDetail
              entry={currentEntry}
              showHistory={showHistory}
              history={historyRevisions}
              historyLoading={history.isLoading}
              historyLoadingMore={history.isFetchingNextPage}
              historyHasMore={history.hasNextPage}
              historyError={history.error}
              onEdit={() => {
                invalidateNavigation();
                setEditing(true);
                setDirty(false);
                setHistoryNotice(null);
              }}
              onArchive={() => archive.mutate()}
              onCopyReference={async () => {
                const reference = `${currentEntry.id}@${currentEntry.revisionId}`;
                try {
                  if (!navigator.clipboard) throw new KnowledgeProblem("noClipboard");
                  await navigator.clipboard.writeText(reference);
                  notify(t.notify.copied);
                } catch (error) {
                  notify(t.notify.copyFailed(knowledgeErrorText(error, i18n)));
                }
              }}
              onToggleHistory={() => {
                if (!save.isPending) setShowHistory((value) => !value);
              }}
              onLoadMoreHistory={() => {
                void history.fetchNextPage();
              }}
              onLoadRevision={requestLoadRevision}
              archivePending={archive.isPending}
              archiveError={archive.error}
              notice={noticeText}
            />
          ) : (
            <Empty title={t.selectTitle} text={t.selectText} />
          )}
        </section>
      </div>
    </>
  );
}
