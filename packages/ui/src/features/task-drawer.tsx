import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { CaretRightIcon as CaretRight } from "@phosphor-icons/react/dist/icons/CaretRight";
import { CheckCircleIcon as CheckCircle } from "@phosphor-icons/react/dist/icons/CheckCircle";
import type { WorkItemStatus } from "@ayanami-task/protocol";
import { checklistToggleIntent, evidenceText } from "../checklist-evidence.js";
import { useDialogs } from "../components/atm-dialogs.js";
import { ErrorState, LoadingRows, MutationErrorAlert } from "../components/async-state.js";
import type { PresenceRootProps } from "../components/presence.js";
import type { Notify } from "../contracts.js";
import { useCursorCollection } from "../cursor-collection.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { defaultI18n, useI18n, type Catalog, type I18n } from "../i18n/index.js";
import { compactPath, Status } from "../presentation.js";
import { workItemUiActions } from "../task-actions.js";
import { phaseBadgeLabel, taskProgressPresentation } from "../task-progress.js";
import { TaskDispatchBadge, TaskDispatchButton } from "./task-dispatch.js";
import { TaskReplyForm, useReplyDraft } from "./task-reply.js";
import { TaskReviewSection } from "./task-review.js";

export function TaskDrawer({
  client,
  project,
  taskKey,
  close,
  notify,
  ...presenceRootProps
}: {
  client: AyanamiClient;
  project: string;
  taskKey: string;
  close: () => void;
  notify: Notify;
} & PresenceRootProps) {
  const queryClient = useQueryClient();
  const dialogRef = useDialogAccessibility(close, presenceRootProps["data-presence"] !== "closing");
  const dialogs = useDialogs();
  const i18n = useI18n();
  const { t } = i18n;
  const d = t.tasks.drawer;
  // 正在为哪个检查项补证据；null 表示没有展开的输入框。
  const [draft, setDraft] = useReplyDraft(taskKey);
  const [evidenceDraft, setEvidenceDraft] = useState<{ id: string; text: string } | null>(null);
  const query = useQuery({
    queryKey: ["task", project, taskKey, "full"],
    queryFn: async () => {
      const [view, metadata] = await Promise.all([
        client.tasks.get(project, taskKey, "full"),
        client.tasks.getForUi(project, taskKey),
      ]);
      // 计划日只在 UI 读模型里，full 视图没有；抽屉要显示就得自己带上。
      return { ...metadata, ...view, targetDate: metadata.targetDate ?? null };
    },
  });
  // 工程变更那一路要跑 git，重且慢；先让正文出来，别跟正文抢同一个 daemon。
  const engineering = useQuery({
    queryKey: ["engineering-metrics", project, taskKey],
    queryFn: () => client.projects.engineeringMetrics(project, taskKey),
    enabled: Boolean(query.data),
  });
  const executionSessionCollection = useCursorCollection(
    ["task", project, taskKey, "execution-sessions"],
    (cursor) => client.projects.agentPage(project, 100, cursor, taskKey),
    Boolean(query.data),
  );
  const executionSessions = executionSessionCollection.items as any[];
  const patch = useMutation({
    mutationFn: async (input: Record<string, unknown>) =>
      client.tasks.patchAsUser(project, {
        opId: `ui-patch-${crypto.randomUUID()}`,
        items: [{ taskKey, expectedVersion: Number(query.data!.version), ...input }],
      }),
    onSuccess: async (_, input) => {
      await Promise.all([
        // 总览、搁置页的列表跨项目，键里没有单个项目。
        queryClient.invalidateQueries({ queryKey: ["tasks", "all"] }),
        queryClient.invalidateQueries({ queryKey: ["tasks", project] }),
        queryClient.invalidateQueries({ queryKey: ["task", project, taskKey] }),
        queryClient.invalidateQueries({ queryKey: ["reconciliation", project] }),
        queryClient.invalidateQueries({ queryKey: ["brief", project] }),
        queryClient.invalidateQueries({ queryKey: ["overview"] }),
      ]);
      notify(input.operation === "reply" ? d.reply.sent : d.notifyUpdated);
    },
    // 回复没收下多半是 Agent 换了问题：读回新的问题，草稿留着。
    onError: (_, input) =>
      input.operation === "reply"
        ? queryClient.invalidateQueries({ queryKey: ["task", project, taskKey] })
        : undefined,
  });
  const check = useMutation({
    mutationFn: async (input: {
      item: any;
      status: "TODO" | "DONE" | "SKIPPED";
      evidence?: unknown[];
    }) =>
      client.tasks.checklistAsUser(project, input.item.id, {
        opId: `ui-check-${crypto.randomUUID()}`,
        checklistId: input.item.id,
        expectedVersion: input.item.version,
        status: input.status,
        evidence: input.evidence ?? input.item.evidence ?? [],
      }),
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["tasks", "all"] }),
        queryClient.invalidateQueries({ queryKey: ["task", project, taskKey] }),
        queryClient.invalidateQueries({ queryKey: ["tasks", project] }),
        queryClient.invalidateQueries({ queryKey: ["reconciliation", project] }),
        queryClient.invalidateQueries({ queryKey: ["brief", project] }),
        queryClient.invalidateQueries({ queryKey: ["overview"] }),
      ]);
      setEvidenceDraft(null);
    },
    // 失败必须可见：证据闸门是最常见的拒绝原因，静默会让人以为勾选框坏了。
    onError: (error) => notify(d.checklistFailed(i18n.errorText(error))),
  });
  const runAction = async (operation: string) => {
    const input: Record<string, unknown> = { operation };
    if (operation === "block") {
      const reason = await dialogs.prompt({
        title: d.block.title,
        label: d.block.label,
        placeholder: d.block.placeholder,
        confirmLabel: d.block.confirm,
        multiline: true,
        maxLength: 2000,
      });
      if (reason === null) return;
      input.blockedReason = reason;
    }
    if (operation === "wait_user" || operation === "wait_agent") {
      const wait = operation === "wait_user" ? d.waitUser : d.waitAgent;
      const waitingFor = await dialogs.prompt({
        title: wait.title,
        label: wait.label,
        confirmLabel: d.waitConfirm,
        multiline: true,
        maxLength: 2000,
      });
      if (waitingFor === null) return;
      input.waitingFor = waitingFor;
    }
    if (
      operation === "cancel" &&
      !(await dialogs.confirm({
        title: d.cancel.title,
        message: d.cancel.message,
        confirmLabel: d.cancel.confirm,
        tone: "danger",
      }))
    )
      return;
    patch.mutate(input);
  };
  const progress = query.data ? taskProgressPresentation(query.data, i18n) : null;
  const shelved = Boolean((query.data as Record<string, unknown> | undefined)?.shelvedAt);
  const closed = ["DONE", "CANCELLED"].includes(String(query.data?.status));
  const phaseBadge =
    progress && query.data ? phaseBadgeLabel(progress, String(query.data.status)) : null;
  return (
    <div
      {...presenceRootProps}
      className="atm-drawer-backdrop"
      role="presentation"
      onMouseDown={close}
    >
      <aside
        ref={dialogRef}
        className="atm-drawer"
        role="dialog"
        aria-modal="true"
        aria-label={d.dialogAria}
        tabIndex={-1}
        onMouseDown={(event) => event.stopPropagation()}
      >
        <header className="atm-drawer-head">
          <button
            type="button"
            className="atm-drawer-collapse"
            onClick={close}
            aria-label={d.collapse}
            title={d.collapse}
          >
            <CaretRight size={18} weight="bold" aria-hidden="true" />
          </button>
          <div>
            {query.data ? (
              <>
                <span className="atm-key">{taskKey}</span>
                <h2 style={{ margin: "6px 0 0", fontSize: 19 }}>{String(query.data.title)}</h2>
              </>
            ) : (
              <span>{d.loading}</span>
            )}
          </div>
        </header>
        {query.isLoading ? (
          <LoadingRows />
        ) : query.error ? (
          <ErrorState error={query.error} />
        ) : (
          <div className="atm-drawer-body">
            <div className="atm-drawer-status">
              <span className="atm-drawer-status-label">{d.status}</span>
              <Status value={String(query.data!.status)} />
              {phaseBadge ? <span className="atm-badge">{phaseBadge}</span> : null}
              {shelved ? <span className="atm-badge">{t.tasks.controls.shelved}</span> : null}
              <TaskDispatchBadge client={client} project={project} taskKey={taskKey} />
            </div>
            <div className="atm-actions atm-drawer-actions">
              {workItemUiActions(
                {
                  status: String(query.data!.status) as WorkItemStatus,
                  actor: "USER",
                  claimOwner:
                    typeof (query.data as Record<string, unknown>).assigneeAgentId === "string"
                      ? String((query.data as Record<string, unknown>).assigneeAgentId)
                      : null,
                  claimStale: Boolean(
                    (query.data as Record<string, unknown>).claimLeaseUntil &&
                      Date.parse(String((query.data as Record<string, unknown>).claimLeaseUntil)) <=
                        Date.now(),
                  ),
                },
                i18n,
              ).map(({ operation, label }) => (
                <button
                  className={`atm-button ${["start", "verify", "complete"].includes(operation) ? "primary" : operation === "cancel" ? "danger" : ""}`}
                  disabled={patch.isPending}
                  key={operation}
                  onClick={() => void runAction(operation)}
                >
                  {label}
                </button>
              ))}
              {closed ? null : (
                <button
                  type="button"
                  className="atm-button"
                  disabled={patch.isPending}
                  onClick={() => patch.mutate({ operation: shelved ? "unshelve" : "shelve" })}
                >
                  {shelved ? d.unshelve : d.shelve}
                </button>
              )}
              <TaskDispatchButton
                client={client}
                project={project}
                taskKey={taskKey}
                task={{
                  status: String(query.data!.status),
                  claimedBySessionId: (query.data as Record<string, unknown>).claimedBySessionId,
                  claimLeaseUntil: (query.data as Record<string, unknown>).claimLeaseUntil,
                }}
                notify={notify}
              />
            </div>
            <MutationErrorAlert errors={[patch.error, check.error]} />
            {query.data!.description ? (
              <section className="atm-section">
                <h3>{d.section.description}</h3>
                <div className="atm-description">{String(query.data!.description)}</div>
              </section>
            ) : null}
            <TaskReviewSection
              task={query.data as Parameters<typeof TaskReviewSection>[0]["task"]}
            />
            {/*
              计划日只有真设了才出现。任务列表里原来常驻一整列，可实际上一条都没设过，
              整列全是「—」，白占一列宽度。字段本身 MCP 还能写，所以留在这里。
            */}
            {query.data!.targetDate ? (
              <section className="atm-section">
                <h3>{d.section.targetDate}</h3>
                <div className="atm-row-sub">{String(query.data!.targetDate)}</div>
              </section>
            ) : null}
            <section className="atm-section">
              <h3>{d.section.progress}</h3>
              <div className="atm-progress">
                <span style={{ width: `${progress!.computed}%` }} />
              </div>
              <div className="atm-row-sub">
                {d.derived(Math.round(progress!.computed))}
                {" · "}
                {(t.status.progressSource as Record<string, string>)[progress!.source] ??
                  t.status.progressSource.STATUS}
                {progress!.totalStages
                  ? ` · ${d.stages(progress!.doneStages, progress!.totalStages, progress!.doneWeight, progress!.totalWeight)}`
                  : ""}
              </div>
              {progress!.reported !== null && progress!.reported !== progress!.computed ? (
                <div className="atm-row-sub">{d.reported(Math.round(progress!.reported))}</div>
              ) : null}
              {progress!.blocker ? (
                // 等你回复不是出错：Agent 问的话用等待色，红色只留给受阻。
                <div
                  className={
                    progress!.blocker.kind === "BLOCKED" ? "atm-inline-error" : "atm-inline-warning"
                  }
                >
                  {d.blocker[progress!.blocker.kind](progress!.blocker.text)}
                </div>
              ) : null}
              {query.data!.status === "WAITING_USER" || draft ? (
                <TaskReplyForm
                  task={taskKey}
                  question={String(query.data!.waitingFor ?? "")}
                  draft={draft}
                  onDraft={setDraft}
                  pending={patch.isPending}
                  onSend={({ text, question }, settle) =>
                    patch.mutate(
                      { operation: "reply", reply: text.trim(), waitingFor: question },
                      settle,
                    )
                  }
                />
              ) : null}
            </section>
            <section className="atm-section">
              <h3>{d.section.sessions}</h3>
              {executionSessionCollection.isLoading &&
              executionSessionCollection.loadedCount === 0 ? (
                <LoadingRows count={1} />
              ) : executionSessions.length ? (
                <div className="atm-list">
                  {executionSessions.map((session) => (
                    <article className="atm-row atm-execution-session" key={session.id}>
                      <div className="atm-execution-session-copy">
                        <div className="atm-row-title">
                          {session.displayName || session.agentId || d.session.unnamed}
                        </div>
                        <div className="atm-row-sub">
                          <Status value={String(session.connectionState || "UNKNOWN")} />
                          {" · "}
                          {d.session.branch}
                          <span title={session.git?.branch || ""}>
                            {session.git?.branch || d.session.noGit}
                          </span>
                        </div>
                        <div className="atm-row-sub" title={session.git?.worktreeRoot || ""}>
                          {d.session.worktree}
                          {compactPath(session.git?.worktreeRoot, i18n)}
                        </div>
                        <div className="atm-row-sub" title={session.git?.head || ""}>
                          {d.session.head}
                          {String(session.git?.head || t.common.unavailable).slice(0, 12)}
                        </div>
                      </div>
                    </article>
                  ))}
                </div>
              ) : executionSessionCollection.error ? (
                <div className="atm-row-sub">{d.session.unavailable}</div>
              ) : (
                <div className="atm-row-sub">{d.session.none}</div>
              )}
            </section>
            {(query.data!.acceptance as string[]).length ? (
              <section className="atm-section">
                <h3>{d.section.acceptance}</h3>
                {(query.data!.acceptance as string[]).map((item) => (
                  <div className="atm-check" key={item}>
                    <CheckCircle size={17} color="var(--atm-success)" />
                    <span>{item}</span>
                  </div>
                ))}
              </section>
            ) : null}
            {(query.data!.checklist as any[]).length ? (
              <section className="atm-section">
                <h3>{d.section.checklist}</h3>
                {(query.data!.checklist as any[]).map((item) => {
                  const evidence: unknown[] = item.evidence ?? [];
                  const draft = evidenceDraft?.id === item.id ? evidenceDraft : null;
                  return (
                    <div className="atm-checkline" key={item.id}>
                      <label className="atm-check">
                        <input
                          type="checkbox"
                          checked={item.status === "DONE"}
                          disabled={check.isPending}
                          onChange={() => {
                            const intent = checklistToggleIntent(item);
                            if (intent.action === "request-evidence") {
                              setEvidenceDraft({ id: item.id, text: "" });
                              return;
                            }
                            check.mutate({ item, status: intent.status });
                          }}
                        />
                        <span>
                          {item.title}
                          {item.evidenceRequired ? (
                            <span className="atm-row-sub">{d.checklist.evidenceRequired}</span>
                          ) : null}
                          {item.status === "SKIPPED" ? (
                            <span className="atm-row-sub">{d.checklist.skipped}</span>
                          ) : null}
                        </span>
                      </label>
                      {evidence.length ? (
                        <ul className="atm-evidence">
                          {evidence.map((entry, index) => (
                            <li key={index}>{evidenceText(entry)}</li>
                          ))}
                        </ul>
                      ) : null}
                      {draft ? (
                        <div className="atm-field atm-evidence-form">
                          <label htmlFor={`evidence-${item.id}`}>{d.checklist.evidence}</label>
                          <textarea
                            id={`evidence-${item.id}`}
                            value={draft.text}
                            autoFocus
                            placeholder={d.checklist.evidencePlaceholder}
                            onChange={(event) =>
                              setEvidenceDraft({ id: item.id, text: event.target.value })
                            }
                          />
                          <div className="atm-actions">
                            <button
                              className="atm-button"
                              type="button"
                              disabled={!draft.text.trim() || check.isPending}
                              onClick={() =>
                                check.mutate({
                                  item,
                                  status: "DONE",
                                  evidence: [...evidence, draft.text.trim()],
                                })
                              }
                            >
                              {d.checklist.attachAndComplete}
                            </button>
                            <button
                              className="atm-button"
                              type="button"
                              onClick={() => setEvidenceDraft(null)}
                            >
                              {t.common.cancel}
                            </button>
                          </div>
                        </div>
                      ) : (
                        <div className="atm-actions atm-evidence-actions">
                          <button
                            className="atm-button"
                            type="button"
                            disabled={check.isPending}
                            onClick={() => setEvidenceDraft({ id: item.id, text: "" })}
                          >
                            {d.checklist.addEvidence}
                          </button>
                          {item.status === "SKIPPED" ? (
                            <button
                              className="atm-button"
                              type="button"
                              disabled={check.isPending}
                              onClick={() => check.mutate({ item, status: "TODO" })}
                            >
                              {d.checklist.restore}
                            </button>
                          ) : (
                            <button
                              className="atm-button"
                              type="button"
                              disabled={check.isPending}
                              onClick={() => check.mutate({ item, status: "SKIPPED" })}
                            >
                              {d.checklist.skip}
                            </button>
                          )}
                        </div>
                      )}
                    </div>
                  );
                })}
              </section>
            ) : null}
            {query.data!.relations.length ? (
              <section className="atm-section">
                <h3>{d.section.relations}</h3>
                <div className="atm-actions">
                  {query.data!.relations.map((relation) => {
                    const label = d.relation[relationKind(relation.type, relation.direction)];
                    return (
                      <span
                        className={`atm-badge ${relation.type === "DISCOVERED_FROM" ? "primary" : ""}`}
                        key={`${relation.type}-${relation.direction}-${relation.taskKey}`}
                      >
                        {label} {relation.taskKey}
                      </span>
                    );
                  })}
                </div>
              </section>
            ) : null}
            {missingDetails(query.data!, i18n).length ? (
              <section className="atm-section atm-drawer-missing" aria-label={d.section.missing}>
                <h3>{d.section.missing}</h3>
                <div className="atm-actions">
                  {missingDetails(query.data!, i18n).map((label) => (
                    <span className="atm-badge" key={label}>
                      {label}
                    </span>
                  ))}
                </div>
              </section>
            ) : null}
            {engineering.data?.available && engineering.data.workItem?.metrics ? (
              <section className="atm-section">
                <h3>{d.section.engineering}</h3>
                <div className="atm-engineering-kpis compact">
                  <div>
                    <span>{d.metrics.filesChanged}</span>
                    <strong>{engineering.data.workItem.metrics.filesChanged}</strong>
                  </div>
                  <div>
                    <span>{d.metrics.filesCreated}</span>
                    <strong>{engineering.data.workItem.metrics.filesCreated}</strong>
                  </div>
                  <div>
                    <span>{d.metrics.filesDeleted}</span>
                    <strong>{engineering.data.workItem.metrics.filesDeleted}</strong>
                  </div>
                  <div>
                    <span>{d.metrics.linesAdded}</span>
                    <strong>+{engineering.data.workItem.metrics.linesAdded}</strong>
                  </div>
                  <div>
                    <span>{d.metrics.linesDeleted}</span>
                    <strong>-{engineering.data.workItem.metrics.linesDeleted}</strong>
                  </div>
                  <div>
                    <span>{d.metrics.netLines}</span>
                    <strong>{engineering.data.workItem.metrics.netLines}</strong>
                  </div>
                  <div>
                    <span>{d.metrics.sourceLines}</span>
                    <strong>{engineering.data.workItem.metrics.sourceLinesAdded}</strong>
                  </div>
                  <div>
                    <span>{d.metrics.testLines}</span>
                    <strong>{engineering.data.workItem.metrics.testLinesAdded}</strong>
                  </div>
                </div>
                <div className="atm-row-sub">
                  {d.metrics.dependencies(
                    (engineering.data.workItem.metrics.dependenciesAdded as string[]) ?? [],
                  )}
                </div>
              </section>
            ) : null}
          </div>
        )}
      </aside>
    </div>
  );
}

/** 关系徽标用哪种叫法：`BLOCKS` 与 `DISCOVERED_FROM` 按方向区分，认不得的类型算「相关」。 */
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

/** 空着的详情不各占一块写「未设置」，收成一行「尚未填写」。 */
export function missingDetails(
  task: {
    description?: unknown;
    acceptance?: unknown;
    checklist?: unknown;
    relations?: unknown;
  },
  i18n: I18n = defaultI18n,
): string[] {
  const { section } = i18n.t.tasks.drawer;
  const empty = (value: unknown) => !Array.isArray(value) || value.length === 0;
  return [
    ...(task.description ? [] : [section.description]),
    ...(empty(task.acceptance) ? [section.acceptance] : []),
    ...(empty(task.checklist) ? [section.checklist] : []),
    ...(empty(task.relations) ? [section.relations] : []),
  ];
}
