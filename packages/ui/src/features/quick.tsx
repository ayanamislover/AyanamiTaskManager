import { useEffect, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CheckCircleIcon as CheckCircle } from "@phosphor-icons/react/dist/icons/CheckCircle";
import { PlayIcon as Play } from "@phosphor-icons/react/dist/icons/Play";
import { PlusIcon as Plus } from "@phosphor-icons/react/dist/icons/Plus";
import type { AyanamiClient } from "@ayanami-task/client";
import { AtmSelect } from "../components/atm-select.js";
import {
  Empty,
  ErrorState,
  LoadingRows,
  MutationErrorAlert,
  PageHead,
} from "../components/async-state.js";
import type { Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { Status, formatTime } from "../presentation.js";

export function QuickPage({ client, notify }: { client: AyanamiClient; notify: Notify }) {
  const i18n = useI18n();
  const t = i18n.t.overview.quickPage;
  const queryClient = useQueryClient();
  const [title, setTitle] = useState("");
  const [targetProject, setTargetProject] = useState("");
  const query = useQuery({ queryKey: ["quick"], queryFn: () => client.quick.list() });
  const projects = useQuery({ queryKey: ["projects"], queryFn: () => client.projects.list() });
  useEffect(() => {
    if (!targetProject)
      setTargetProject(
        projects.data?.find((project) => project.lifecycle === "ACTIVE")?.code ?? "",
      );
  }, [projects.data, targetProject]);
  const create = useMutation({
    mutationFn: () => client.quick.create({ title, note: "", actor: "USER" }),
    onSuccess: async () => {
      setTitle("");
      await queryClient.invalidateQueries({ queryKey: ["quick"] });
      await queryClient.invalidateQueries({ queryKey: ["overview"] });
      notify(t.added);
    },
  });
  const patch = useMutation({
    mutationFn: ({ id, status, version }: { id: string; status: string; version: number }) =>
      client.quick.patch(id, { status, expectedVersion: version, actor: "USER" }),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ["quick"] }),
  });
  const promote = useMutation({
    mutationFn: (task: any) =>
      client.quick.promote(task.id, {
        expectedVersion: task.version,
        targetProjectCode: targetProject,
        actor: "USER",
      }),
    onSuccess: async () => {
      await queryClient.invalidateQueries();
      notify(t.promoted(targetProject));
    },
  });
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (title.trim()) create.mutate();
  };
  return (
    <>
      <PageHead
        title={t.title}
        description={t.description}
        actions={
          <AtmSelect
            className="wide"
            ariaLabel={t.targetAria}
            value={targetProject}
            options={[
              { value: "", label: t.targetPlaceholder },
              ...(projects.data ?? [])
                .filter((project) => project.lifecycle === "ACTIVE")
                .map((project) => ({
                  value: project.code,
                  label: `${project.code} · ${project.name}`,
                })),
            ]}
            onChange={setTargetProject}
          />
        }
      />
      <section className="atm-panel" style={{ marginBottom: 16 }}>
        <form className="atm-panel-body" onSubmit={submit} style={{ display: "flex", gap: 9 }}>
          <input
            className="atm-filter"
            style={{ flex: 1 }}
            aria-label={t.titleAria}
            placeholder={t.titlePlaceholder}
            value={title}
            onChange={(event) => setTitle(event.target.value)}
          />
          <button className="atm-button primary" disabled={!title.trim() || create.isPending}>
            <Plus size={16} />
            {t.add}
          </button>
        </form>
      </section>
      <section className="atm-panel">
        {query.isLoading ? (
          <LoadingRows />
        ) : query.error ? (
          <ErrorState error={query.error} />
        ) : query.data!.length === 0 ? (
          <Empty title={t.emptyTitle} text={i18n.t.overview.quick.emptyText} />
        ) : (
          <div className="atm-list">
            {query.data!.map((task: any) => (
              <div className="atm-row" key={task.id}>
                <div>
                  <div className="atm-row-title">{task.title}</div>
                  <div className="atm-row-sub">
                    {task.key} · {t.updated(formatTime(task.updatedAt, i18n))}
                  </div>
                </div>
                <div className="atm-actions">
                  <Status value={task.status} />
                  {["OPEN", "IN_PROGRESS", "BLOCKED"].includes(task.status) ? (
                    <button
                      className="atm-button"
                      disabled={!targetProject || promote.isPending}
                      onClick={() => promote.mutate(task)}
                    >
                      {t.promote}
                    </button>
                  ) : null}
                  {task.status === "OPEN" ? (
                    <button
                      className="atm-button atm-icon-button"
                      aria-label={t.startAria}
                      onClick={() =>
                        patch.mutate({ id: task.id, status: "IN_PROGRESS", version: task.version })
                      }
                    >
                      <Play size={16} />
                    </button>
                  ) : null}
                  {["OPEN", "IN_PROGRESS", "BLOCKED"].includes(task.status) ? (
                    <button
                      className="atm-button atm-icon-button"
                      aria-label={t.completeAria}
                      onClick={() =>
                        patch.mutate({ id: task.id, status: "DONE", version: task.version })
                      }
                    >
                      <CheckCircle size={17} />
                    </button>
                  ) : null}
                </div>
              </div>
            ))}
          </div>
        )}
      </section>
      <MutationErrorAlert
        errors={[create.error, patch.error, promote.error]}
        style={{ marginTop: 12 }}
      />
    </>
  );
}
