import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { XIcon as X } from "@phosphor-icons/react/dist/icons/X";
import type { AyanamiClient } from "@ayanami-task/client";
import { AtmSelect } from "../components/atm-select.js";
import { Empty, MutationErrorAlert } from "../components/async-state.js";
import type { PresenceRootProps } from "../components/presence.js";
import type { Notify } from "../contracts.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { useI18n } from "../i18n/index.js";
import { statusLabel } from "../presentation.js";

/** 健康度选项，叫法取 `status.other`。 */
const HEALTH = ["UNKNOWN", "ON_TRACK", "AT_RISK", "OFF_TRACK"] as const;

export function ProjectUpdateModal({
  client,
  project,
  close,
  notify,
  ...presenceRootProps
}: {
  client: AyanamiClient;
  project: string;
  close: () => void;
  notify: Notify;
} & PresenceRootProps) {
  const queryClient = useQueryClient();
  const i18n = useI18n();
  const { t } = i18n;
  const u = t.project.update;
  const dialogRef = useDialogAccessibility(close, presenceRootProps["data-presence"] !== "closing");
  const history = useQuery({
    queryKey: ["project-updates", project],
    queryFn: () => client.projects.updates(project),
  });
  const [draft, setDraft] = useState<Record<string, any> | null>(null);
  const [health, setHealth] = useState("UNKNOWN");
  const [summary, setSummary] = useState("");
  const generate = useMutation({
    mutationFn: () => client.projects.draftUpdate(project, `ui-draft-${crypto.randomUUID()}`),
    onSuccess: (value) => {
      setDraft(value);
      setHealth(String(value.health));
      setSummary(String(value.summary));
    },
  });
  const publish = useMutation({
    mutationFn: () =>
      client.projects.publishUpdate(project, {
        opId: `ui-publish-${crypto.randomUUID()}`,
        draftId: draft?.id,
        health,
        summary,
        completed: draft?.completed ?? [],
        risks: draft?.risks ?? [],
        next: draft?.next ?? [],
      }),
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["project-updates", project] }),
        queryClient.invalidateQueries({ queryKey: ["overview"] }),
        queryClient.invalidateQueries({ queryKey: ["brief", project] }),
      ]);
      notify(u.notifyPublished);
      close();
    },
  });
  return (
    <div {...presenceRootProps} className="atm-modal-backdrop">
      <section
        ref={dialogRef}
        className="atm-modal wide"
        role="dialog"
        aria-modal="true"
        aria-labelledby="project-update-title"
        tabIndex={-1}
      >
        <header className="atm-modal-head">
          <h2 id="project-update-title">{u.title}</h2>
          <button
            className="atm-button atm-icon-button"
            onClick={close}
            aria-label={t.common.close}
          >
            <X size={17} />
          </button>
        </header>
        <div className="atm-modal-body atm-form">
          {!draft ? (
            <section className="atm-panel">
              <Empty
                title={u.draftTitle}
                text={u.draftText}
                action={
                  <button
                    className="atm-button primary"
                    disabled={generate.isPending}
                    onClick={() => generate.mutate()}
                  >
                    {generate.isPending ? u.generating : u.generate}
                  </button>
                }
              />
            </section>
          ) : (
            <>
              <div className="atm-field">
                <label htmlFor="project-health">{u.health}</label>
                <AtmSelect
                  id="project-health"
                  ariaLabel={u.health}
                  value={health}
                  options={HEALTH.map((value) => ({ value, label: statusLabel(value, i18n) }))}
                  onChange={setHealth}
                />
              </div>
              <div className="atm-field">
                <label htmlFor="project-update-summary">{u.summary}</label>
                <textarea
                  id="project-update-summary"
                  value={summary}
                  onChange={(event) => setSummary(event.target.value)}
                />
              </div>
              <div className="atm-form-grid">
                <div className="atm-panel-body">
                  <strong>{u.completed}</strong>
                  {(draft.completed as string[]).length ? (
                    (draft.completed as string[]).map((item) => (
                      <div className="atm-row-sub" key={item}>
                        · {item}
                      </div>
                    ))
                  ) : (
                    <div className="atm-row-sub">{u.noCompleted}</div>
                  )}
                </div>
                <div className="atm-panel-body">
                  <strong>{u.risks}</strong>
                  {(draft.risks as string[]).length ? (
                    (draft.risks as string[]).map((item) => (
                      <div className="atm-row-sub" key={item}>
                        · {item}
                      </div>
                    ))
                  ) : (
                    <div className="atm-row-sub">{u.noRisks}</div>
                  )}
                </div>
              </div>
              <div className="atm-panel-body">
                <strong>{u.next}</strong>
                {(draft.next as string[]).map((item) => (
                  <div className="atm-row-sub" key={item}>
                    · {item}
                  </div>
                ))}
              </div>
            </>
          )}
          {history.data?.some((item) => item.status === "PUBLISHED") ? (
            <section className="atm-section atm-scroll-list">
              <h3>{u.recent}</h3>
              {history.data
                .filter((item) => item.status === "PUBLISHED")
                .map((item) => (
                  <div className="atm-row" key={item.id}>
                    <div>
                      <div className="atm-row-title">{item.summary}</div>
                      <div className="atm-row-sub">
                        {i18n.format.time(item.publishedAt)} · {statusLabel(item.health, i18n)}
                      </div>
                    </div>
                  </div>
                ))}
            </section>
          ) : null}
          <MutationErrorAlert errors={[generate.error, publish.error]} />
        </div>
        <footer className="atm-modal-foot">
          <button className="atm-button" onClick={close}>
            {t.common.cancel}
          </button>
          {draft ? (
            <button
              className="atm-button primary"
              disabled={!summary.trim() || publish.isPending}
              onClick={() => publish.mutate()}
            >
              {u.publish}
            </button>
          ) : null}
        </footer>
      </section>
    </div>
  );
}
