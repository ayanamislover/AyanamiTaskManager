import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CaretDownIcon as CaretDown } from "@phosphor-icons/react/dist/icons/CaretDown";
import type { AyanamiClient } from "@ayanami-task/client";
import { useDialogs } from "../components/atm-dialogs.js";
import { statusLabels } from "../presentation.js";
import { ErrorState, LoadingRows, MutationErrorAlert } from "../components/async-state.js";
import {
  completionGateLines,
  reconcileClues,
  reconcileDispositions,
  reconcilePatchItem,
  type ReconcileDisposition,
  type ReconcileItem,
} from "../reconcile-actions.js";
import {
  formatReconciliationAge,
  reconciliationLabel,
  reconciliationSummary,
} from "../reconciliation.js";

const BADGE_TONE: Partial<Record<ReconcileItem["classification"], string>> = {
  STALLED: "danger",
  UNOWNED: "danger",
  LEASE_EXPIRED_ONLINE: "warning",
  CLOSABLE_PARENT: "success",
};

export function ProjectReconcile({
  client,
  projectCode,
  openTask,
}: {
  client: AyanamiClient;
  projectCode: string;
  openTask: (key: string) => void;
}) {
  const [collapsed, setCollapsed] = useState(true);
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const reconciliation = useQuery({
    queryKey: ["reconciliation", projectCode],
    queryFn: () => client.projects.reconciliation(projectCode),
  });
  // ATM-T-1193：没人在做的任务就地处置，处置完重新读取对账（处置后不再需要关注的那一行随之消失）。
  const dispose = useMutation({
    mutationFn: (patch: Record<string, unknown>) =>
      client.tasks.patchAsUser(projectCode, {
        opId: `ui-reconcile-${crypto.randomUUID()}`,
        items: [patch],
      }),
    onSuccess: async (_, patch) => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["reconciliation", projectCode] }),
        queryClient.invalidateQueries({ queryKey: ["tasks", projectCode] }),
        queryClient.invalidateQueries({ queryKey: ["task", projectCode, patch.taskKey] }),
        queryClient.invalidateQueries({ queryKey: ["brief", projectCode] }),
        queryClient.invalidateQueries({ queryKey: ["overview"] }),
      ]);
    },
  });
  const run = async (item: ReconcileItem, action: ReconcileDisposition) => {
    let reason: string | undefined;
    if (action.operation === "cancel") {
      const typed = await dialogs.prompt({
        title: `取消任务 ${item.taskKey}`,
        label: "取消原因",
        confirmLabel: "取消任务",
        multiline: true,
        maxLength: 2000,
        tone: "danger",
      });
      if (typed === null) return;
      reason = typed;
    }
    dispose.mutate(reconcilePatchItem(item, action.operation, reason));
  };

  return (
    <section
      className={`atm-panel atm-engineering atm-project-reconcile${collapsed ? " is-collapsed" : ""}`}
      aria-label="任务对账"
    >
      <div className="atm-panel-head">
        <button
          type="button"
          className="atm-engineering-toggle"
          aria-label={collapsed ? "展开任务对账" : "折叠任务对账"}
          aria-expanded={!collapsed}
          aria-controls="task-reconciliation-content"
          onClick={() => setCollapsed((value) => !value)}
        >
          <CaretDown size={17} aria-hidden="true" />
          <span>
            <strong>
              {reconciliation.error ? "对账检查失败" : reconciliationSummary(reconciliation.data)}
            </strong>
          </span>
        </button>
      </div>
      <div id="task-reconciliation-content" hidden={collapsed}>
        {reconciliation.isLoading ? (
          <LoadingRows count={2} />
        ) : reconciliation.error ? (
          <ErrorState error={reconciliation.error} />
        ) : reconciliation.data?.items.length ? (
          <div className="atm-list">
            <DisposeError
              error={dispose.error}
              taskKey={String(dispose.variables?.taskKey ?? "")}
              openTask={openTask}
            />
            {reconciliation.data.items.map((item) => {
              const actions = reconcileDispositions(item);
              const clues = reconcileClues(item);
              return (
                <article
                  className="atm-row atm-reconcile-row"
                  key={`${item.taskKey}:${item.classification}`}
                >
                  <button
                    type="button"
                    className="atm-reconcile-open"
                    onClick={() => openTask(item.taskKey)}
                  >
                    <div className="atm-row-title">{item.title}</div>
                    <div className="atm-row-sub">
                      {item.taskKey} · {statusLabels[item.status] ?? item.status} · 已持续{" "}
                      {formatReconciliationAge(item.ageSeconds)}
                      {clues.length ? ` · ${clues.join(" · ")}` : ""}
                    </div>
                    {item.lastProgress ? (
                      <div className="atm-row-sub atm-reconcile-note">{item.lastProgress}</div>
                    ) : null}
                    {item.session ? (
                      <div className="atm-row-sub">
                        Session：{item.session.displayName} · {item.session.connectionState}
                      </div>
                    ) : null}
                    {item.evidencePaths.length ? (
                      <div className="atm-row-sub">已发现产物：{item.evidencePaths.join("、")}</div>
                    ) : null}
                  </button>
                  <div className="atm-reconcile-side">
                    <span
                      className={`atm-badge ${BADGE_TONE[item.classification] ?? "primary"}`}
                      title={item.suggestedAction}
                    >
                      {reconciliationLabel(item.classification)}
                    </span>
                    {actions.length ? (
                      <div className="atm-actions" role="group" aria-label={`处置 ${item.taskKey}`}>
                        {actions.map((action) => (
                          <button
                            type="button"
                            key={action.operation}
                            className={`atm-button${action.tone ? ` ${action.tone}` : ""}`}
                            disabled={dispose.isPending}
                            onClick={() => void run(item, action)}
                          >
                            {action.label}
                          </button>
                        ))}
                      </div>
                    ) : null}
                  </div>
                </article>
              );
            })}
          </div>
        ) : (
          <div className="atm-panel-body">
            <div className="atm-row-title">当前没有需对账项</div>
          </div>
        )}
      </div>
    </section>
  );
}

/** 处置失败：完成闸门拒绝时列出还差什么、给出打开任务的入口；其他错误照常显示。 */
function DisposeError({
  error,
  taskKey,
  openTask,
}: {
  error: unknown;
  taskKey: string;
  openTask: (key: string) => void;
}) {
  const lines = completionGateLines(error);
  if (!lines) return <MutationErrorAlert errors={[error]} />;
  return (
    <div className="atm-inline-error atm-reconcile-gate" role="alert">
      <div>
        <strong>{taskKey} 还不能完成</strong>
        <ul>
          {lines.map((line) => (
            <li key={line}>{line}</li>
          ))}
        </ul>
      </div>
      <button type="button" className="atm-button" onClick={() => openTask(taskKey)}>
        打开任务
      </button>
    </div>
  );
}
