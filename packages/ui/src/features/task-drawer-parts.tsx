import { ArrowCounterClockwiseIcon as Restore } from "@phosphor-icons/react/dist/icons/ArrowCounterClockwise";
import { CaretRightIcon as CaretRight } from "@phosphor-icons/react/dist/icons/CaretRight";
import { PaperclipIcon as Paperclip } from "@phosphor-icons/react/dist/icons/Paperclip";
import { SkipForwardIcon as SkipForward } from "@phosphor-icons/react/dist/icons/SkipForward";
import { checklistToggleIntent, evidenceText } from "../checklist-evidence.js";
import { useI18n, type Catalog } from "../i18n/index.js";
import { compactPath, Status } from "../presentation.js";
import type { taskProgressPresentation } from "../task-progress.js";

type ChecklistInput = { item: any; status: "TODO" | "DONE" | "SKIPPED"; evidence?: unknown[] };

/** 一行进度：条、百分比、做完几项。数字怎么来的放在悬停提示里；还没有进度就不占地方。 */
export function TaskProgressLine({
  progress,
}: {
  progress: ReturnType<typeof taskProgressPresentation>;
}) {
  const { t } = useI18n();
  const d = t.tasks.drawer;
  const { reported, totalStages } = progress;
  const percent = Math.round(progress.computed);
  if (!percent && !totalStages && !reported) return null;
  const how = [
    d.derived(percent),
    (t.status.progressSource as Record<string, string>)[progress.source] ??
      t.status.progressSource.STATUS,
    ...(totalStages
      ? [d.stages(progress.doneStages, totalStages, progress.doneWeight, progress.totalWeight)]
      : []),
    ...(reported !== null && reported !== progress.computed
      ? [d.reported(Math.round(reported))]
      : []),
  ].join(" · ");
  return (
    <div className="atm-drawer-progress" title={how}>
      <div
        className="atm-progress"
        role="progressbar"
        aria-label={d.section.progress}
        aria-valuenow={percent}
        aria-valuetext={how}
      >
        <span style={{ width: `${progress.computed}%` }} />
      </div>
      <strong>{percent}%</strong>
      {totalStages ? (
        <span>
          {progress.doneStages}/{totalStages}
        </span>
      ) : null}
    </div>
  );
}

/** 检查项：一行一条；补证据、跳过是行尾的小图标，不再每条下面排两个按钮。 */
export function TaskChecklist({
  items,
  drafts,
  onDraft,
  pending,
  onChange,
}: {
  items: any[];
  /** 每个检查项写到一半的证据；没有或 null 是没展开输入框。 */
  drafts: Record<string, string | null>;
  onDraft: (id: string, text: string | null) => void;
  pending: boolean;
  onChange: (input: ChecklistInput, done?: () => void) => void;
}) {
  const { t } = useI18n();
  const c = t.tasks.drawer.checklist;
  return items.map((item) => {
    const evidence: unknown[] = item.evidence ?? [];
    const draft = drafts[item.id] ?? null;
    const field = `evidence-${item.id}`;
    // 已经在写了就回到输入框，不清空写好的。
    const write = () =>
      draft === null ? onDraft(item.id, "") : document.getElementById(field)?.focus();
    const skipped = item.status === "SKIPPED";
    return (
      <div className="atm-checkline" data-status={item.status} key={item.id}>
        <div className="atm-checkline-row">
          <label className="atm-check">
            <input
              type="checkbox"
              checked={item.status === "DONE"}
              disabled={pending}
              onChange={() => {
                const intent = checklistToggleIntent(item);
                if (intent.action === "request-evidence") write();
                else onChange({ item, status: intent.status });
              }}
            />
            <span>
              {item.title}
              {item.evidenceRequired && !evidence.length ? (
                <span className="atm-row-sub">{c.evidenceRequired}</span>
              ) : null}
              {skipped ? <span className="atm-row-sub">{c.skipped}</span> : null}
            </span>
          </label>
          <button
            className="atm-checkline-tool"
            type="button"
            aria-label={c.addEvidence}
            title={c.addEvidence}
            disabled={pending}
            onClick={write}
          >
            <Paperclip size={15} aria-hidden="true" />
          </button>
          <button
            className="atm-checkline-tool"
            type="button"
            aria-label={skipped ? c.restore : c.skip}
            title={skipped ? c.restore : c.skip}
            disabled={pending}
            onClick={() => onChange({ item, status: skipped ? "TODO" : "SKIPPED" })}
          >
            {skipped ? (
              <Restore size={15} aria-hidden="true" />
            ) : (
              <SkipForward size={15} aria-hidden="true" />
            )}
          </button>
        </div>
        {evidence.length ? (
          <ul className="atm-evidence">
            {evidence.map((entry, index) => (
              <li key={index}>{evidenceText(entry)}</li>
            ))}
          </ul>
        ) : null}
        {draft !== null ? (
          <div className="atm-field atm-evidence-form">
            <textarea
              id={field}
              aria-label={c.evidence}
              value={draft}
              readOnly={pending}
              autoFocus
              placeholder={c.evidencePlaceholder}
              onChange={(event) => onDraft(item.id, event.target.value)}
            />
            <div className="atm-actions">
              <button className="atm-button" type="button" onClick={() => onDraft(item.id, null)}>
                {t.common.cancel}
              </button>
              <button
                className="atm-button primary"
                type="button"
                disabled={!draft.trim() || pending}
                onClick={() =>
                  onChange({ item, status: "DONE", evidence: [...evidence, draft.trim()] }, () =>
                    onDraft(item.id, null),
                  )
                }
              >
                {c.attachAndComplete}
              </button>
            </div>
          </div>
        ) : null}
      </div>
    );
  });
}

/** 相关任务按关系归在一起：十个子任务只写一次「子任务」。 */
export function TaskRelations({
  relations,
}: {
  relations: ReadonlyArray<{ type: string; direction: string; taskKey: string }>;
}) {
  const names = useI18n().t.tasks.drawer.relation;
  const groups = new Map<string, string[]>();
  for (const { type, direction, taskKey } of relations) {
    const label = names[relationKind(type, direction)];
    groups.set(label, [...(groups.get(label) ?? []), taskKey]);
  }
  return (
    <dl className="atm-drawer-facts">
      {[...groups].map(([label, keys]) => (
        <div key={label}>
          <dt>{label}</dt>
          <dd>
            {keys.map((key) => (
              <span className="atm-key" key={key}>
                {key}
              </span>
            ))}
          </dd>
        </div>
      ))}
    </dl>
  );
}

/** 关系用哪种叫法：`BLOCKS` 与 `DISCOVERED_FROM` 按方向区分，认不得的类型算「相关」。 */
function relationKind(
  type: string,
  direction: string,
): keyof Catalog["tasks"]["drawer"]["relation"] {
  if (type === "PARENT" || type === "CHILD" || type === "DUPLICATES") return type;
  if (type === "BLOCKS") return direction === "INCOMING" ? "DEPENDS_ON" : "BLOCKS";
  if (type === "DISCOVERED_FROM")
    return direction === "OUTGOING" ? "DISCOVERED_FROM" : "DISCOVERED";
  return "RELATED";
}

/** 谁在哪个分支上做的、改了多少代码：平时收着，标题行右边只留增删行数。都没有就整块不画。 */
export function TaskActivity({
  sessions,
  sessionsFailed,
  metrics,
}: {
  sessions: any[];
  sessionsFailed: boolean;
  metrics: Record<string, unknown> | null;
}) {
  const i18n = useI18n();
  const { t } = i18n;
  const d = t.tasks.drawer;
  if (!sessions.length && !sessionsFailed && !metrics) return null;
  const dependencies = (metrics?.dependenciesAdded as string[] | undefined) ?? [];
  const figures: Array<[string, unknown]> = metrics
    ? [
        [d.metrics.filesChanged, metrics.filesChanged],
        [d.metrics.filesCreated, metrics.filesCreated],
        [d.metrics.filesDeleted, metrics.filesDeleted],
        [d.metrics.netLines, metrics.netLines],
        [d.metrics.sourceLines, metrics.sourceLinesAdded],
        [d.metrics.testLines, metrics.testLinesAdded],
      ]
    : [];
  return (
    <details className="atm-drawer-more">
      <summary>
        <CaretRight size={13} weight="bold" aria-hidden="true" />
        <span>{d.section.activity}</span>
        {metrics ? (
          <span className="atm-drawer-diff">
            <ins>+{String(metrics.linesAdded)}</ins>
            <del>−{String(metrics.linesDeleted)}</del>
          </span>
        ) : null}
      </summary>
      {sessions.length || sessionsFailed ? (
        <section className="atm-section">
          <h3>{d.section.sessions}</h3>
          {sessions.map((session) => (
            <article className="atm-execution-session" key={session.id}>
              <div>
                <strong>{session.displayName || session.agentId || d.session.unnamed}</strong>
                <Status value={String(session.connectionState || "UNKNOWN")} />
              </div>
              <dl className="atm-drawer-facts">
                <div>
                  <dt>{d.session.branch}</dt>
                  <dd title={session.git?.branch || ""}>
                    {session.git?.branch || d.session.noGit}
                  </dd>
                </div>
                {session.git ? (
                  <>
                    <div>
                      <dt>{d.session.worktree}</dt>
                      <dd title={session.git?.worktreeRoot || ""}>
                        {compactPath(session.git?.worktreeRoot, i18n)}
                      </dd>
                    </div>
                    <div>
                      <dt>{d.session.head}</dt>
                      <dd title={session.git?.head || ""}>
                        {String(session.git?.head || t.common.unavailable).slice(0, 12)}
                      </dd>
                    </div>
                  </>
                ) : null}
              </dl>
            </article>
          ))}
          {sessionsFailed ? <div className="atm-row-sub">{d.session.unavailable}</div> : null}
        </section>
      ) : null}
      {metrics ? (
        <section className="atm-section">
          <h3>{d.section.engineering}</h3>
          <dl className="atm-drawer-figures">
            {figures.map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd>{String(value)}</dd>
              </div>
            ))}
          </dl>
          {dependencies.length ? (
            <div className="atm-row-sub">{d.metrics.dependencies(dependencies)}</div>
          ) : null}
        </section>
      ) : null}
    </details>
  );
}
