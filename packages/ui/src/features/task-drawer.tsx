import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { CaretRightIcon as CaretRight } from "@phosphor-icons/react/dist/icons/CaretRight";
import { CheckCircleIcon as CheckCircle } from "@phosphor-icons/react/dist/icons/CheckCircle";
import type { WorkItemStatus } from "@ayanami-task/protocol";
import { useDialogs } from "../components/atm-dialogs.js";
import { ErrorState, LoadingRows, MutationErrorAlert } from "../components/async-state.js";
import type { PresenceRootProps } from "../components/presence.js";
import type { Notify } from "../contracts.js";
import { useCursorCollection } from "../cursor-collection.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { useI18n } from "../i18n/index.js";
import { Status } from "../presentation.js";
import { workItemUiActions } from "../task-actions.js";
import { phaseBadgeLabel, taskProgressPresentation } from "../task-progress.js";
import { TaskComputerBadge, TaskHandover } from "./task-computer.js";
import { TaskDispatchBadge, TaskDispatchButton } from "./task-dispatch.js";
import {
  TaskActivity,
  TaskChecklist,
  TaskProgressLine,
  TaskRelations,
} from "./task-drawer-parts.js";
import { TaskReplyForm, useReplyDraft } from "./task-reply.js";
import { TaskReviewSection } from "./task-review.js";

/** 往前推进的操作：用主按钮，排在最前。 */
const PRIMARY: ReadonlySet<string> = new Set(["start", "verify", "complete"]);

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
  // 开着确认框时点了别的任务的通知：抽屉换成那个任务，问的还是原来这个，不能接着确认。
  const shown = useRef(`${project}:${taskKey}`);
  useEffect(() => {
    if (shown.current === `${project}:${taskKey}`) return;
    shown.current = `${project}:${taskKey}`;
    dialogs.dismiss();
  }, [dialogs, project, taskKey]);
  const [draft, setDraft] = useReplyDraft(taskKey);
  // 写到一半的证据，按检查项放。留在抽屉里：详情读失败时检查项会整块换掉。
  const [evidence, setEvidence] = useState<Record<string, string | null>>({});
  const query = useQuery({
    queryKey: ["task", project, taskKey, "full"],
    queryFn: async () => {
      const [view, metadata] = await Promise.all([
        client.tasks.get(project, taskKey, "full"),
        client.tasks.getForUi(project, taskKey),
      ]);
      // 计划日只在 UI 读模型里，full 视图没有；归哪台电脑，full 视图里只有给 Agent 看的名字。
      return {
        ...metadata,
        ...view,
        targetDate: metadata.targetDate ?? null,
        assignedTo: metadata.assignedTo ?? null,
      };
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
  const refreshTask = () =>
    Promise.all([
      // 总览、搁置页的列表跨项目，键里没有单个项目。
      queryClient.invalidateQueries({ queryKey: ["tasks", "all"] }),
      queryClient.invalidateQueries({ queryKey: ["tasks", project] }),
      queryClient.invalidateQueries({ queryKey: ["task", project, taskKey] }),
      queryClient.invalidateQueries({ queryKey: ["reconciliation", project] }),
      queryClient.invalidateQueries({ queryKey: ["brief", project] }),
      queryClient.invalidateQueries({ queryKey: ["overview"] }),
    ]);
  const patch = useMutation({
    mutationFn: async (input: Record<string, unknown>) =>
      client.tasks.patchAsUser(project, {
        opId: `ui-patch-${crypto.randomUUID()}`,
        items: [{ taskKey, expectedVersion: Number(query.data!.version), ...input }],
      }),
    onSuccess: async (_, input) => {
      await refreshTask();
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
    onSuccess: refreshTask,
    // 失败必须可见：证据闸门是最常见的拒绝原因，静默会让人以为勾选框坏了。
    onError: (error) => notify(d.checklistFailed(i18n.errorText(error))),
  });
  const runAction = async (operation: string) => {
    const input: Record<string, unknown> = { operation };
    if (operation === "shelve") {
      const picked = await dialogs.day({
        title: d.shelving.title,
        confirmLabel: (day) => (day ? d.shelving.until(i18n.format.day(day)) : d.shelving.open),
      });
      if (!picked) return;
      if (picked.day) input.until = picked.day;
    }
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
  const shelvedUntil = (query.data as Record<string, unknown> | undefined)?.shelvedUntil;
  const closed = ["DONE", "CANCELLED"].includes(String(query.data?.status));
  const phaseBadge =
    progress && query.data ? phaseBadgeLabel(progress, String(query.data.status)) : null;
  const task = query.data as (Record<string, any> & { status: WorkItemStatus }) | undefined;
  const asking = task?.status === "WAITING_USER" || draft !== null;
  const blocker = progress?.blocker ?? null;
  // Agent 自己接着做了、草稿还没发：不再说「等你回复」。
  const askTitle = blocker
    ? d.blocker[blocker.kind]
    : task?.status === "WAITING_USER"
      ? d.blocker.USER
      : d.reply.label;
  const askText = blocker?.text ?? draft?.question;
  const actions = task
    ? workItemUiActions(
        {
          status: task.status,
          actor: "USER",
          claimOwner: typeof task.assigneeAgentId === "string" ? task.assigneeAgentId : null,
          claimStale: Boolean(
            task.claimLeaseUntil && Date.parse(String(task.claimLeaseUntil)) <= Date.now(),
          ),
        },
        i18n,
      )
    : [];
  const actionButton = ({ operation, label }: (typeof actions)[number]) => (
    <button
      className={`atm-button ${PRIMARY.has(operation) ? "primary" : operation === "cancel" ? "danger" : ""}`}
      disabled={patch.isPending}
      key={operation}
      onClick={() => void runAction(operation)}
    >
      {label}
    </button>
  );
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
          <div className="atm-drawer-status">
            <span className="atm-key">{taskKey}</span>
            {task ? <Status value={task.status} /> : null}
            {phaseBadge ? <span className="atm-badge">{phaseBadge}</span> : null}
            {shelved ? (
              <span className="atm-badge">
                {shelvedUntil
                  ? d.shelving.until(i18n.format.day(String(shelvedUntil)))
                  : t.tasks.controls.shelved}
              </span>
            ) : null}
            {task?.targetDate ? (
              <span className="atm-badge">
                {d.section.targetDate} {String(task.targetDate)}
              </span>
            ) : null}
            <TaskComputerBadge assignedTo={task?.assignedTo} />
            <TaskDispatchBadge client={client} project={project} taskKey={taskKey} />
          </div>
          <h2>{task ? String(task.title) : query.isLoading ? d.loading : taskKey}</h2>
        </header>
        {!task ? (
          query.error ? (
            <ErrorState error={query.error} />
          ) : (
            <LoadingRows />
          )
        ) : query.error ? (
          <ErrorState error={query.error} />
        ) : (
          <div className="atm-drawer-body">
            {/* 往前推的在左，取消单独靠右：不和常用的挨着。 */}
            <div className="atm-actions atm-drawer-actions">
              {actions.filter(({ operation }) => PRIMARY.has(operation)).map(actionButton)}
              {actions
                .filter(({ operation }) => !PRIMARY.has(operation) && operation !== "cancel")
                .map(actionButton)}
              {closed ? null : (
                <button
                  type="button"
                  className="atm-button"
                  disabled={patch.isPending}
                  onClick={() => void runAction(shelved ? "unshelve" : "shelve")}
                >
                  {shelved ? d.unshelve : d.shelve}
                </button>
              )}
              <TaskDispatchButton
                client={client}
                project={project}
                taskKey={taskKey}
                task={{
                  status: task.status,
                  claimedBySessionId: task.claimedBySessionId,
                  claimLeaseUntil: task.claimLeaseUntil,
                  assignedTo: task.assignedTo,
                }}
                notify={notify}
              />
              {closed ? null : (
                <TaskHandover
                  key={`${project}:${taskKey}`}
                  client={client}
                  project={project}
                  taskKey={taskKey}
                  computers={task.computers ?? []}
                  assignedTo={task.assignedTo ?? null}
                  onChanged={refreshTask}
                  notify={notify}
                />
              )}
              {actions.filter(({ operation }) => operation === "cancel").map(actionButton)}
            </div>
            <MutationErrorAlert errors={[patch.error, check.error]} />
            {blocker || asking ? (
              // 整页唯一的一张色卡：卡在哪、要你答什么，回复就写在问题下面。
              <section
                className="atm-drawer-ask"
                data-kind={blocker?.kind ?? "USER"}
                aria-label={askTitle}
              >
                <h3>{askTitle}</h3>
                {askText ? <p>{askText}</p> : null}
                {asking ? (
                  <TaskReplyForm
                    task={taskKey}
                    question={String(task.waitingFor ?? "")}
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
            ) : null}
            {closed ? null : <TaskProgressLine progress={progress!} />}
            {task.description ? (
              <section className="atm-section">
                <h3>{d.section.description}</h3>
                <div className="atm-description">{String(task.description)}</div>
              </section>
            ) : null}
            {(task.acceptance as string[]).length ? (
              <section className="atm-section">
                <h3>{d.section.acceptance}</h3>
                <ul className="atm-drawer-acceptance" data-met={task.status === "DONE"}>
                  {(task.acceptance as string[]).map((item) => (
                    <li key={item}>
                      {task.status === "DONE" ? <CheckCircle size={16} aria-hidden="true" /> : null}
                      <span>{item}</span>
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
            {(task.checklist as any[]).length ? (
              <section className="atm-section">
                <h3>{d.section.checklist}</h3>
                <TaskChecklist
                  items={task.checklist}
                  drafts={evidence}
                  onDraft={(id, text) => setEvidence((all) => ({ ...all, [id]: text }))}
                  pending={check.isPending}
                  onChange={(input, done) => check.mutate(input, done ? { onSuccess: done } : {})}
                />
              </section>
            ) : null}
            <TaskReviewSection task={task as Parameters<typeof TaskReviewSection>[0]["task"]} />
            {task.relations.length ? (
              <section className="atm-section">
                <h3>{d.section.relations}</h3>
                <TaskRelations relations={task.relations} />
              </section>
            ) : null}
            <TaskActivity
              sessions={executionSessions}
              sessionsFailed={Boolean(executionSessionCollection.error)}
              metrics={
                engineering.data?.available ? (engineering.data.workItem?.metrics ?? null) : null
              }
            />
          </div>
        )}
      </aside>
    </div>
  );
}
