import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { XIcon as X } from "@phosphor-icons/react/dist/icons/X";
import type { AyanamiClient } from "@ayanami-task/client";
import { AtmSelect } from "../components/atm-select.js";
import { MutationErrorAlert } from "../components/async-state.js";
import type { PresenceRootProps } from "../components/presence.js";
import type { Notify } from "../contracts.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { useT } from "../i18n/index.js";

/** 没有活动目标时 mutationFn 抛出的内部码；界面按它显示目录里的提示，不显示码本身。 */
const NO_ACTIVE_OBJECTIVE = "TASK_NO_ACTIVE_OBJECTIVE";

export function CreateTaskModal({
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
  const dialogRef = useDialogAccessibility(close, presenceRootProps["data-presence"] !== "closing");
  const t = useT();
  const c = t.tasks.create;
  const priorityOptions = Object.entries(t.status.priority).map(([value, label]) => ({
    value,
    label,
  }));
  const context = useQuery({
    queryKey: ["objectives", project],
    queryFn: () => client.projects.objectives(project),
  });
  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [priority, setPriority] = useState("NORMAL");
  const [acceptance, setAcceptance] = useState("");
  const mutation = useMutation({
    mutationFn: async () => {
      const objective = context.data?.find((item) => item.status === "ACTIVE") ?? context.data?.[0];
      if (!objective) throw new Error(NO_ACTIVE_OBJECTIVE);
      return client.tasks.createAsUser(project, {
        opId: `ui-create-${crypto.randomUUID()}`,
        items: [
          {
            clientRef: "ui-task",
            objectiveId: objective.id,
            title,
            description,
            type: "TASK",
            priority,
            status: "READY",
            acceptance: acceptance
              .split(/\r?\n/u)
              .map((item) => item.trim())
              .filter(Boolean),
            checklist: [],
            dependsOn: [],
            dependsOnRefs: [],
            weight: 1,
            verificationRequired: false,
          },
        ],
      });
    },
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["tasks", project] }),
        queryClient.invalidateQueries({ queryKey: ["reconciliation", project] }),
        queryClient.invalidateQueries({ queryKey: ["brief", project] }),
        queryClient.invalidateQueries({ queryKey: ["overview"] }),
      ]);
      notify(c.created);
      close();
    },
  });
  return (
    <div {...presenceRootProps} className="atm-modal-backdrop">
      <section
        ref={dialogRef}
        className="atm-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="create-task-title"
        tabIndex={-1}
      >
        <header className="atm-modal-head">
          <h2 id="create-task-title">{c.title}</h2>
          <button
            className="atm-button atm-icon-button"
            onClick={close}
            aria-label={t.common.close}
          >
            <X size={17} />
          </button>
        </header>
        <div className="atm-modal-body">
          <div className="atm-form">
            <div className="atm-field">
              <label htmlFor="task-title">{c.fieldTitle}</label>
              <input
                id="task-title"
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                data-dialog-autofocus
              />
            </div>
            <div className="atm-field">
              <label htmlFor="task-description">{c.description}</label>
              <textarea
                id="task-description"
                value={description}
                onChange={(e) => setDescription(e.target.value)}
              />
            </div>
            <div className="atm-field">
              <label htmlFor="task-priority">{c.priority}</label>
              <AtmSelect
                id="task-priority"
                ariaLabel={c.priority}
                value={priority}
                options={priorityOptions}
                onChange={setPriority}
              />
            </div>
            <div className="atm-field">
              <label htmlFor="task-acceptance">{c.acceptance}</label>
              <textarea
                id="task-acceptance"
                value={acceptance}
                onChange={(e) => setAcceptance(e.target.value)}
                placeholder={c.acceptancePlaceholder}
              />
            </div>
            {mutation.error instanceof Error && mutation.error.message === NO_ACTIVE_OBJECTIVE ? (
              <div className="atm-inline-error" role="alert">
                {c.noObjective}
              </div>
            ) : (
              <MutationErrorAlert error={mutation.error} />
            )}
          </div>
        </div>
        <footer className="atm-modal-foot">
          <button className="atm-button" onClick={close}>
            {t.common.cancel}
          </button>
          <button
            className="atm-button primary"
            disabled={!title.trim() || mutation.isPending || context.isLoading}
            onClick={() => mutation.mutate()}
          >
            {c.submit}
          </button>
        </footer>
      </section>
    </div>
  );
}
