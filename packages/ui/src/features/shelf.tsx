import { useMemo, useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient, RegisteredProject } from "@ayanami-task/client";
import { useDialogs } from "../components/atm-dialogs.js";
import { AtmSelect } from "../components/atm-select.js";
import {
  CursorLoadStatus,
  Empty,
  IncompleteEmpty,
  LoadingRows,
  MutationErrorAlert,
  PageHead,
} from "../components/async-state.js";
import { taskRowInteractionProps } from "../components/keyboard-interactions.js";
import type { Notify } from "../contracts.js";
import { useFirstScreen } from "../hooks/use-first-screen.js";
import { useI18n } from "../i18n/index.js";
import { Status, formatTime } from "../presentation.js";
import { useAllProjectTasks } from "./overview.js";
import { runShelfAction, type ShelfAction, type ShelfTask } from "./shelf-actions.js";

/** 搁置（ATM-T-1336、ATM-T-1337）：全部项目里先放一边的任务，多选后一次处置。 */
export function ShelfPage({
  client,
  projects,
  onTask,
  notify,
}: {
  client: AyanamiClient;
  projects: RegisteredProject[];
  onTask: (project: string, key: string) => void;
  notify: Notify;
}) {
  const i18n = useI18n();
  const { t } = i18n;
  const s = t.overview.shelf;
  const columns = t.overview.across.columns;
  const dialogs = useDialogs();
  const queryClient = useQueryClient();
  const collection = useAllProjectTasks(client, projects);
  const entries = Object.values(collection.entries);
  const [project, setProject] = useState("");
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());

  const all = useMemo(
    () =>
      entries
        .flatMap((entry) =>
          entry.items
            .filter((task: any) => task.shelvedAt)
            .map((task: any): ShelfTask => ({ ...task, project: entry.key })),
        )
        .sort((left, right) => String(right.updatedAt).localeCompare(String(left.updatedAt))),
    [entries],
  );
  const shown = project ? all.filter((task) => task.project === project) : all;
  // 只算眼下看得见的：换了筛选、处置完消失了的，不留在「已选」里。
  const chosen = shown.filter((task) => picked.has(task.key));
  const nameOf = (code: string) => projects.find((entry) => entry.code === code)?.name ?? code;

  const run = useMutation({
    mutationFn: (input: { action: ShelfAction; tasks: ShelfTask[]; reason?: string }) =>
      runShelfAction(client, input.action, input.tasks, input.reason),
    onSuccess: async ({ done, failed }) => {
      setPicked(new Set(failed.map((entry) => entry.task.key)));
      await Promise.all(
        ["tasks", "task", "reconciliation", "brief", "overview"].map((key) =>
          queryClient.invalidateQueries({ queryKey: [key] }),
        ),
      );
      if (done) notify(s.done(done));
    },
  });
  const act = async (action: ShelfAction) => {
    let reason: string | undefined;
    if (action === "complete") {
      const sure = await dialogs.confirm({
        title: s.completeConfirm.title(chosen.length),
        message: s.completeConfirm.message,
        confirmLabel: s.complete,
      });
      if (!sure) return;
    }
    if (action === "cancel") {
      const typed = await dialogs.prompt({
        title: s.cancelPrompt.title(chosen.length),
        label: s.cancelPrompt.label,
        confirmLabel: s.cancel,
        multiline: true,
        maxLength: 2000,
        tone: "danger",
      });
      if (typed === null) return;
      reason = typed;
    }
    run.mutate({ action, tasks: chosen, ...(reason === undefined ? {} : { reason }) });
  };

  const loading = entries.some((entry) => entry.isLoading);
  const failure = entries.find((entry) => entry.error);
  const firstScreen = useFirstScreen(!loading || Boolean(failure));
  const reading = loading || entries.some((entry) => entry.isFetchingNextPage);
  const unread = entries.some((entry) => entry.hasMore);
  const codes = [...new Set(all.map((task) => task.project))];
  const everyShown = shown.length > 0 && chosen.length === shown.length;

  return (
    <>
      <PageHead title={t.shell.nav.shelf} description={s.description} />
      {loading && !firstScreen ? (
        <LoadingRows count={6} />
      ) : (
        <>
          <CursorLoadStatus
            loadedCount={entries.reduce((total, entry) => total + entry.loadedCount, 0)}
            matchedCount={all.length}
            hasMore={unread}
            loading={reading}
            error={failure?.error}
            onRetry={() => {
              for (const entry of entries) if (entry.error) void collection.retry(entry.key);
            }}
          />
          <section className="atm-panel atm-shelf">
            {!all.length ? (
              reading || unread || failure ? (
                <IncompleteEmpty loading={reading} error={Boolean(failure)} found={s.found} />
              ) : (
                <Empty title={s.emptyTitle} text={s.emptyText} />
              )
            ) : (
              <>
                <div className="atm-panel-head atm-shelf-bar">
                  <label className="atm-filter atm-filter-check">
                    <input
                      type="checkbox"
                      checked={everyShown}
                      ref={(box) => {
                        if (box) box.indeterminate = chosen.length > 0 && !everyShown;
                      }}
                      onChange={() =>
                        setPicked(new Set(everyShown ? [] : shown.map((task) => task.key)))
                      }
                    />
                    {chosen.length ? s.selected(chosen.length) : s.selectAll(shown.length)}
                  </label>
                  {codes.length > 1 ? (
                    <AtmSelect
                      ariaLabel={s.projectFilter}
                      className="medium"
                      value={project}
                      options={[
                        { value: "", label: s.allProjects },
                        ...codes.map((code) => ({ value: code, label: nameOf(code) })),
                      ]}
                      onChange={setProject}
                    />
                  ) : null}
                  <div className="atm-actions">
                    {(["unshelve", "complete", "cancel"] as const).map((action) => (
                      <button
                        type="button"
                        key={action}
                        className={`atm-button${action === "cancel" ? " danger" : ""}`}
                        disabled={!chosen.length || run.isPending}
                        onClick={() => void act(action)}
                      >
                        {s[action]}
                      </button>
                    ))}
                  </div>
                </div>
                <MutationErrorAlert errors={[run.error]} />
                {run.data?.failed.length ? (
                  <div className="atm-inline-error atm-shelf-failed" role="alert">
                    <strong>{s.failed(run.data.failed.length)}</strong>
                    <ul>
                      {run.data.failed.map(({ task, error }) => (
                        <li key={task.key}>
                          <span className="atm-key">{task.key}</span> {i18n.errorText(error)}
                        </li>
                      ))}
                    </ul>
                  </div>
                ) : null}
                <table className="atm-table">
                  <colgroup>
                    <col style={{ width: "48px" }} />
                    <col />
                    <col style={{ width: "20%" }} />
                    <col style={{ width: "14%" }} />
                    <col style={{ width: "16%" }} />
                  </colgroup>
                  <thead>
                    <tr>
                      <th aria-label={s.pick} />
                      <th>{columns.task}</th>
                      <th>{columns.project}</th>
                      <th>{columns.status}</th>
                      <th>{columns.updatedAt}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {shown.map((task) => (
                      <tr
                        key={task.key}
                        {...taskRowInteractionProps(
                          t.common.openTaskAria(task.key, task.title),
                          () => onTask(task.project, task.key),
                        )}
                      >
                        <td
                          onClick={(event) => event.stopPropagation()}
                          onKeyDown={(event) => event.stopPropagation()}
                        >
                          <input
                            type="checkbox"
                            aria-label={s.pickTask(task.key, task.title)}
                            checked={picked.has(task.key)}
                            onChange={() =>
                              setPicked((before) => {
                                const next = new Set(before);
                                if (!next.delete(task.key)) next.add(task.key);
                                return next;
                              })
                            }
                          />
                        </td>
                        <td>
                          <div className="atm-row-title">{task.title}</div>
                          <span className="atm-key">{task.key}</span>
                        </td>
                        <td>{nameOf(task.project)}</td>
                        <td>
                          <Status value={task.status} />
                        </td>
                        <td className="atm-key">{formatTime(task.updatedAt, i18n)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </>
            )}
          </section>
        </>
      )}
    </>
  );
}
