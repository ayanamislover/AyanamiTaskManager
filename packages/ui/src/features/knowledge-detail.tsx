import { ArchiveIcon as Archive } from "@phosphor-icons/react/dist/icons/Archive";
import { ArrowCounterClockwiseIcon as Restore } from "@phosphor-icons/react/dist/icons/ArrowCounterClockwise";
import { ClockCounterClockwiseIcon as History } from "@phosphor-icons/react/dist/icons/ClockCounterClockwise";
import { PencilSimpleIcon as Pencil } from "@phosphor-icons/react/dist/icons/PencilSimple";
import type { KnowledgeEntry, KnowledgeRevision } from "@ayanami-task/client";
import { LoadingRows, MutationErrorAlert } from "../components/async-state.js";
import { useI18n } from "../i18n/index.js";
import {
  displayList,
  KnowledgeProblem,
  knowledgeErrorText,
  sourceLabel,
} from "./knowledge-support.js";
import { formatTime } from "../presentation.js";

/** 写入失败的提示：界面自己发现的问题取目录文字，其余与 `MutationErrorAlert` 相同。 */
export function KnowledgeErrorAlert({ error }: { error: unknown }) {
  const i18n = useI18n();
  if (!(error instanceof KnowledgeProblem)) return <MutationErrorAlert error={error} />;
  return (
    <div className="atm-inline-error" role="alert">
      {knowledgeErrorText(error, i18n)}
    </div>
  );
}

export function KnowledgeDetail({
  entry,
  showHistory,
  history,
  historyLoading,
  historyLoadingMore,
  historyHasMore,
  historyError,
  onEdit,
  onArchive,
  onCopyReference,
  onToggleHistory,
  onLoadMoreHistory,
  onLoadRevision,
  archivePending,
  archiveError,
  notice,
}: {
  entry: KnowledgeEntry & { toc?: Array<{ id: string; title: string; level: number }> };
  showHistory: boolean;
  history: Array<Omit<KnowledgeRevision, "bodyMarkdown">>;
  historyLoading: boolean;
  historyLoadingMore: boolean;
  historyHasMore: boolean;
  historyError: unknown;
  onEdit: () => void;
  onArchive: () => void;
  onCopyReference: () => void | Promise<void>;
  onToggleHistory: () => void;
  onLoadMoreHistory: () => void | Promise<void>;
  onLoadRevision: (revisionId: string) => void | Promise<void>;
  archivePending: boolean;
  archiveError: unknown;
  notice: string;
}) {
  const i18n = useI18n();
  const all = i18n.t.knowledge;
  const t = all.detail;
  return (
    <>
      <div className="atm-panel-head atm-knowledge-detail-head">
        <div>
          <div className="atm-knowledge-detail-kicker">
            <span className="atm-key">{entry.slug}</span>
            <span className={`atm-badge ${entry.archived ? "warning" : "success"}`}>
              {entry.archived ? t.archived : t.published}
            </span>
          </div>
          <h2>{entry.title}</h2>
          <div className="atm-row-sub">
            {t.meta(entry.revision, formatTime(entry.createdAt, i18n))}
          </div>
        </div>
        <div className="atm-actions">
          <button className="atm-button" type="button" onClick={onEdit}>
            <Pencil size={16} />
            {t.edit}
          </button>
          <button className="atm-button" type="button" onClick={() => void onCopyReference()}>
            {t.copyReference}
          </button>
          <button className="atm-button" type="button" onClick={onToggleHistory}>
            <History size={16} />
            {showHistory ? t.hideHistory : t.history}
          </button>
          <button
            className={`atm-button ${entry.archived ? "" : "danger"}`}
            type="button"
            disabled={archivePending}
            onClick={onArchive}
          >
            {entry.archived ? <Restore size={16} /> : <Archive size={16} />}
            {entry.archived ? t.restore : t.archive}
          </button>
        </div>
      </div>
      <div className="atm-panel-body atm-knowledge-detail-body">
        {notice ? (
          <div className="atm-inline-warning" role="status">
            {notice}
          </div>
        ) : null}
        <div className="atm-knowledge-summary-grid">
          <div>
            <div className="atm-row-title">{all.fields.summary}</div>
            <p>{entry.summary}</p>
          </div>
          <div>
            <div className="atm-row-title">{all.fields.useWhen}</div>
            <p>{entry.useWhen || t.notFilled}</p>
          </div>
        </div>
        <div className="atm-knowledge-meta-grid">
          <div>
            <span>{all.fields.tags}</span>
            <strong>{displayList(entry.tags, i18n.t) || t.none}</strong>
          </div>
          <div>
            <span>{all.fields.appliesTo}</span>
            <strong>{displayList(entry.appliesTo, i18n.t) || t.notFilled}</strong>
          </div>
          <div>
            <span>{all.fields.aliases}</span>
            <strong>{displayList(entry.aliases, i18n.t) || t.none}</strong>
          </div>
        </div>
        {entry.sourceRefs.length ? (
          <div className="atm-knowledge-sources">
            <div className="atm-row-title">{all.fields.sources}</div>
            {entry.sourceRefs.map((source) => (
              <div className="atm-row-sub" key={`${source.type}:${source.reference}`}>
                {sourceLabel(source, i18n.t)}
              </div>
            ))}
          </div>
        ) : null}
        {entry.toc?.length ? (
          <details className="atm-knowledge-toc">
            <summary>{t.toc(entry.toc.length)}</summary>
            <div>
              {entry.toc.map((heading) => (
                <div key={heading.id} style={{ paddingLeft: Math.max(0, heading.level - 1) * 14 }}>
                  {heading.title}
                </div>
              ))}
            </div>
          </details>
        ) : null}
        <pre className="atm-knowledge-markdown">{entry.bodyMarkdown}</pre>
        {showHistory ? (
          <section className="atm-knowledge-history">
            <h3>{t.history}</h3>
            {historyLoading ? <LoadingRows count={2} /> : null}
            {historyError ? <MutationErrorAlert error={historyError} /> : null}
            {!historyLoading && !historyError && !history.length ? (
              <div className="atm-row-sub">{t.noEarlier}</div>
            ) : null}
            {history.map((revision) => (
              <div className="atm-knowledge-history-row" key={revision.revision}>
                <div>
                  <strong>
                    {all.revision(revision.revision)} · {revision.title}
                  </strong>
                  <span>
                    {revision.summary} · {formatTime(revision.createdAt, i18n)}
                  </span>
                </div>
                <button
                  className="atm-button"
                  type="button"
                  onClick={() => void onLoadRevision(revision.revisionId)}
                >
                  {t.loadRevision}
                </button>
              </div>
            ))}
            {historyHasMore ? (
              <button
                className="atm-button"
                type="button"
                disabled={historyLoadingMore}
                onClick={() => void onLoadMoreHistory()}
              >
                {historyLoadingMore ? t.loadingEarlier : t.loadEarlier}
              </button>
            ) : null}
          </section>
        ) : null}
        <KnowledgeErrorAlert error={archiveError} />
      </div>
    </>
  );
}
