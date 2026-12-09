import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { Empty, ErrorState, LoadingRows, PageHead } from "../components/async-state.js";
import { useI18n, useT } from "../i18n/index.js";
import {
  isSystemTimelineEvent,
  presentTimelineEvent,
  timelineActorLabel,
  visibleSubjectKey,
} from "../timeline-events.js";

/**
 * 一条事件两行：正文一句话说清发生了什么，下面一行是项目、业务键、谁、什么时候。
 *
 * 以前一条占四行，同一件事说三遍——「创建任务」「创建任务 X-T-1「…」」「任务已创建」，
 * 还带着对人没有意义的「序列 N」和 ULID。
 */
export function TimelineEventRow({ event }: { event: Record<string, unknown> }) {
  const i18n = useI18n();
  const item = presentTimelineEvent(event, i18n);
  const project = item.projectName ?? item.projectCode;
  const subjectKey = visibleSubjectKey(item);
  const actor = timelineActorLabel(item.actor, i18n.t);
  return (
    <article
      className="atm-event"
      data-event-type={item.type}
      data-sequence={item.sequence ?? undefined}
    >
      <div className="atm-row-title atm-event-summary">
        {item.sentence ?? item.detail ?? item.title}
      </div>
      <div className="atm-row-sub atm-event-meta">
        {project ? <span>{project}</span> : null}
        {subjectKey ? <strong>{subjectKey}</strong> : null}
        {actor ? <span>{actor}</span> : null}
        {item.occurredAt ? (
          <time dateTime={item.occurredAt}>{i18n.format.time(item.occurredAt)}</time>
        ) : null}
      </div>
    </article>
  );
}

export function SystemEventsToggle({
  checked,
  onChange,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  const t = useT();
  return (
    <label className="atm-filter atm-filter-check">
      <input
        type="checkbox"
        checked={checked}
        onChange={(event) => onChange(event.target.checked)}
      />
      {t.timeline.showSystem}
    </label>
  );
}

/** 默认隐藏系统事件；勾选后原样显示全部。 */
export function useTimelineEvents(events: Record<string, unknown>[]) {
  const [showSystem, setShowSystem] = useState(false);
  const visible = showSystem ? events : events.filter((event) => !isSystemTimelineEvent(event));
  return { showSystem, setShowSystem, visible, hiddenCount: events.length - visible.length };
}

export function GlobalTimelinePage({ client }: { client: AyanamiClient }) {
  const i18n = useI18n();
  const g = i18n.t.timeline.global;
  const query = useQuery({ queryKey: ["overview"], queryFn: () => client.overview() });
  const timeline = useTimelineEvents((query.data?.recentEvents ?? []) as Record<string, unknown>[]);
  return (
    <>
      <PageHead
        title={g.title}
        description={g.description}
        actions={
          <SystemEventsToggle checked={timeline.showSystem} onChange={timeline.setShowSystem} />
        }
      />
      <section className="atm-panel">
        {query.isLoading ? (
          <LoadingRows />
        ) : query.error ? (
          <ErrorState error={query.error} />
        ) : !timeline.visible.length ? (
          <Empty
            title={g.emptyTitle}
            text={timeline.hiddenCount ? g.onlySystem(timeline.hiddenCount) : g.emptyText}
          />
        ) : (
          <div className="atm-timeline">
            {timeline.visible.map((event) => {
              const item = presentTimelineEvent(event, i18n);
              return <TimelineEventRow event={event} key={item.id} />;
            })}
          </div>
        )}
      </section>
    </>
  );
}
