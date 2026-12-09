import { useEffect, useState } from "react";
import { useI18n } from "../i18n/index.js";
import { KnowledgeErrorAlert } from "./knowledge-detail.js";
import {
  displayList,
  KNOWLEDGE_SOURCE_LIMIT,
  listValue,
  sourceLabel,
  type KnowledgeForm,
} from "./knowledge-support.js";

export type KnowledgeSaveOverrides = Partial<Pick<KnowledgeForm, "tags" | "aliases" | "appliesTo">>;

export function KnowledgeEditor({
  form,
  pending,
  onChange,
  onDirty,
  onSave,
  onRemoveSource,
  pendingFileSource,
  onAddFileSource,
  onCancel,
  error,
  notice,
  discardPrompt,
  onKeepDraft,
  onDiscardDraft,
}: {
  form: KnowledgeForm;
  pending: boolean;
  onChange: <K extends keyof KnowledgeForm>(key: K, value: KnowledgeForm[K]) => void;
  onDirty: () => void;
  onSave: (overrides: KnowledgeSaveOverrides) => void;
  onRemoveSource: (index: number) => void;
  pendingFileSource?: string | null;
  onAddFileSource?: () => void;
  onCancel: () => void;
  error: unknown;
  notice: string;
  discardPrompt: boolean;
  onKeepDraft: () => void;
  onDiscardDraft: () => void;
}) {
  const i18n = useI18n();
  const all = i18n.t.knowledge;
  const t = all.editor;
  const catalog = i18n.t;
  const list = (values: string[]) => displayList(values, catalog);
  const [listDrafts, setListDrafts] = useState({
    tags: list(form.tags),
    aliases: list(form.aliases),
    appliesTo: list(form.appliesTo),
  });
  useEffect(() => {
    setListDrafts((current) => {
      const next = { ...current };
      if (listValue(current.tags).join("\u0000") !== form.tags.join("\u0000")) {
        next.tags = displayList(form.tags, catalog);
      }
      if (listValue(current.aliases).join("\u0000") !== form.aliases.join("\u0000")) {
        next.aliases = displayList(form.aliases, catalog);
      }
      if (listValue(current.appliesTo).join("\u0000") !== form.appliesTo.join("\u0000")) {
        next.appliesTo = displayList(form.appliesTo, catalog);
      }
      return next.tags === current.tags &&
        next.aliases === current.aliases &&
        next.appliesTo === current.appliesTo
        ? current
        : next;
    });
  }, [catalog, form.aliases, form.appliesTo, form.tags]);
  const updateListDraft = (key: keyof typeof listDrafts, value: string) => {
    onDirty();
    setListDrafts((current) => ({ ...current, [key]: value }));
  };
  const commitListDraft = (key: keyof typeof listDrafts) => {
    onChange(key, listValue(listDrafts[key]));
  };
  const saveOverrides: KnowledgeSaveOverrides = {
    tags: listValue(listDrafts.tags),
    aliases: listValue(listDrafts.aliases),
    appliesTo: listValue(listDrafts.appliesTo),
  };

  return (
    <>
      <div className="atm-panel-head">
        <div>
          <h2>{form.id ? t.editTitle : t.draftTitle}</h2>
          <div className="atm-row-sub">{form.id ? t.editHint(form.version) : t.draftHint}</div>
        </div>
      </div>
      <fieldset disabled={pending} className="atm-panel-body atm-form atm-knowledge-editor-form">
        {notice ? (
          <div className="atm-inline-warning" role="status">
            {notice}
          </div>
        ) : null}
        {discardPrompt ? (
          <div className="atm-inline-warning atm-knowledge-discard-prompt" role="alert">
            <strong>{t.discardTitle}</strong>
            <span>{t.discardText}</span>
            <div className="atm-actions">
              <button className="atm-button" type="button" onClick={onKeepDraft}>
                {t.keepEditing}
              </button>
              <button className="atm-button danger" type="button" onClick={onDiscardDraft}>
                {t.discard}
              </button>
            </div>
          </div>
        ) : null}
        <div className="atm-form-grid">
          <div className="atm-field">
            <label htmlFor="knowledge-title">{all.fields.title}</label>
            <input
              id="knowledge-title"
              value={form.title}
              onChange={(event) => onChange("title", event.target.value)}
              autoFocus
            />
          </div>
          <div className="atm-field">
            <label htmlFor="knowledge-slug">{all.fields.slug}</label>
            <input
              id="knowledge-slug"
              value={form.slug}
              onChange={(event) => onChange("slug", event.target.value)}
            />
          </div>
        </div>
        <div className="atm-field">
          <label htmlFor="knowledge-summary">{all.fields.summary}</label>
          <textarea
            id="knowledge-summary"
            rows={3}
            value={form.summary}
            onChange={(event) => onChange("summary", event.target.value)}
          />
        </div>
        <div className="atm-field">
          <label htmlFor="knowledge-use-when">{all.fields.useWhen}</label>
          <textarea
            id="knowledge-use-when"
            rows={2}
            value={form.useWhen}
            onChange={(event) => onChange("useWhen", event.target.value)}
          />
        </div>
        <div className="atm-form-grid">
          <div className="atm-field">
            <label htmlFor="knowledge-tags">{all.fields.tags}</label>
            <input
              id="knowledge-tags"
              value={listDrafts.tags}
              placeholder={t.tagsPlaceholder}
              onChange={(event) => updateListDraft("tags", event.target.value)}
              onBlur={() => commitListDraft("tags")}
            />
          </div>
          <div className="atm-field">
            <label htmlFor="knowledge-applies-to">{all.fields.appliesTo}</label>
            <input
              id="knowledge-applies-to"
              value={listDrafts.appliesTo}
              placeholder={t.appliesToPlaceholder}
              onChange={(event) => updateListDraft("appliesTo", event.target.value)}
              onBlur={() => commitListDraft("appliesTo")}
            />
          </div>
        </div>
        <div className="atm-field">
          <label htmlFor="knowledge-aliases">{all.fields.aliases}</label>
          <input
            id="knowledge-aliases"
            value={listDrafts.aliases}
            placeholder={t.aliasesPlaceholder}
            onChange={(event) => updateListDraft("aliases", event.target.value)}
            onBlur={() => commitListDraft("aliases")}
          />
        </div>
        <div className="atm-field">
          <label htmlFor="knowledge-body">{all.fields.body}</label>
          <textarea
            id="knowledge-body"
            className="atm-knowledge-body-editor"
            rows={18}
            value={form.bodyMarkdown}
            onChange={(event) => onChange("bodyMarkdown", event.target.value)}
            spellCheck={false}
          />
          <small>{t.bodyHint}</small>
        </div>
        <div className="atm-knowledge-sources">
          <div className="atm-row-title">
            {t.sourcesCount(form.sourceRefs.length, KNOWLEDGE_SOURCE_LIMIT)}
          </div>
          {form.sourceRefs.length ? (
            form.sourceRefs.map((source, index) => (
              <div
                className="atm-knowledge-source-row"
                key={`${source.type}:${source.reference}:${index}`}
              >
                <span className="atm-row-sub">{sourceLabel(source, i18n.t)}</span>
                <button
                  className="atm-button"
                  type="button"
                  aria-label={t.removeSourceAria(sourceLabel(source, i18n.t))}
                  onClick={() => onRemoveSource(index)}
                >
                  {t.removeSource}
                </button>
              </div>
            ))
          ) : (
            <div className="atm-row-sub">{t.noSources}</div>
          )}
          {form.sourceRefs.length > KNOWLEDGE_SOURCE_LIMIT ? (
            <div className="atm-inline-warning" role="alert">
              {t.overLimit(KNOWLEDGE_SOURCE_LIMIT)}
            </div>
          ) : null}
          {pendingFileSource ? (
            <div className="atm-inline-warning" role="alert">
              <span>
                {form.sourceRefs.length > KNOWLEDGE_SOURCE_LIMIT
                  ? t.pendingOverLimit(
                      form.sourceRefs.length,
                      KNOWLEDGE_SOURCE_LIMIT,
                      pendingFileSource,
                    )
                  : t.pendingKept(pendingFileSource)}
              </span>
              <button
                className="atm-button"
                type="button"
                disabled={form.sourceRefs.length >= KNOWLEDGE_SOURCE_LIMIT}
                onClick={() => onAddFileSource?.()}
              >
                {t.addFileSource}
              </button>
            </div>
          ) : null}
        </div>
        <KnowledgeErrorAlert error={error} />
      </fieldset>
      <footer className="atm-knowledge-actions">
        <button className="atm-button" type="button" onClick={onCancel} disabled={pending}>
          {t.cancel}
        </button>
        <button
          className="atm-button primary"
          type="button"
          disabled={
            pending ||
            form.sourceRefs.length > KNOWLEDGE_SOURCE_LIMIT ||
            !form.slug.trim() ||
            !form.title.trim() ||
            !form.summary.trim()
          }
          onClick={() => onSave(saveOverrides)}
        >
          {pending ? t.saving : t.save}
        </button>
      </footer>
    </>
  );
}
