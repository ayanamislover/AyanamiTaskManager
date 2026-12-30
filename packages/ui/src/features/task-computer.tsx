import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient, DeskStatus } from "@ayanami-task/client";
import { DesktopIcon as Desktop } from "@phosphor-icons/react/dist/icons/Desktop";
import { useDialogs } from "../components/atm-dialogs.js";
import { MutationErrorAlert } from "../components/async-state.js";
import type { Notify } from "../contracts.js";
import { useI18n, useT } from "../i18n/index.js";
import { AGENT_STEP, type HandoverDelivery } from "../i18n/zh-CN/tasks.js";
import { DESK_STATUS_QUERY_KEY, deskDelivery, deskPeerAway } from "./desk-sync-support.js";

/** 任务归哪台电脑、能交给哪几台（ADR-021 §3）。第一台电脑的 `site` 是 0。 */
export type TaskComputer = { site: number; name: string; here: boolean };

/** 交接的回执。`code`：看过代码；`clean_dir`：那个目录里没有要带的；`warning`：有一部分没带过去。 */
type Assigned = {
  to: string | null;
  here: boolean;
  count: number;
  code?: string;
  clean_dir?: string;
  warning?: string;
};

/** 代码带上了没有。没有要带的，写明看的是哪个目录：Agent 中途换了工作区时看得出来。 */
export function HandoverCode({ assigned }: { assigned: Pick<Assigned, "code" | "clean_dir"> }) {
  const t = useT().tasks.computer;
  if (assigned.clean_dir) return <p>{t.noCode(assigned.clean_dir)}</p>;
  return assigned.code ? <p>{t.codeAlong}</p> : null;
}

/** 有代码没带过去：是哪些照服务端说的，下一步换成界面上能做的。 */
export function HandoverWarning({ warning }: { warning: string }) {
  const { lang, t: catalog } = useI18n();
  const t = catalog.tasks.computer;
  const facts = warning.replace(AGENT_STEP, "");
  return (
    <>
      {lang === "zh-CN" ? (
        <p>{facts}</p>
      ) : (
        <p>
          {t.codeLeft} <code data-diagnostic="">{facts}</code>
        </p>
      )}
      {facts === warning ? null : <p>{t.pushAgain}</p>}
    </>
  );
}

/**
 * 交出去之后到了没有。这台是主机时，对方在线就几秒来取一次，取走了没有这边不知道；经自建中继的也不知道。
 */
export function handoverDelivery(status: DeskStatus): HandoverDelivery {
  if (status.link !== "lan") return "waiting";
  if (status.hosting) return deskPeerAway(status) ? "waiting" : "soon";
  return deskDelivery(status) === "delivered" ? "reached" : "waiting";
}

/** 归别的电脑时才有：哪台来做。 */
export function TaskComputerBadge({
  assignedTo,
}: {
  assignedTo?: TaskComputer | null | undefined;
}) {
  const t = useT().tasks.computer;
  if (!assignedTo || assignedTo.here) return null;
  return (
    <span className="atm-badge atm-task-computer" title={t.badge(assignedTo.name)}>
      <Desktop size={12} weight="bold" aria-hidden="true" />
      <span>{assignedTo.name}</span>
    </span>
  );
}

/** 任务表「负责人」一格：谁在做，归别的电脑时带上是哪台。 */
export function TaskHolder({ task, unassigned }: { task: any; unassigned: string }) {
  const { desktopUser } = useT().common;
  const elsewhere = Boolean(task.assignedTo && !task.assignedTo.here);
  const name =
    task.assigneeAgentId === "USER"
      ? desktopUser
      : (task.assigneeAgentId ?? (elsewhere ? null : unassigned));
  if (!elsewhere) return <>{name}</>;
  return (
    <div className="atm-task-holder">
      {name ? <span>{name}</span> : null}
      <TaskComputerBadge assignedTo={task.assignedTo} />
    </div>
  );
}

/** 抽屉操作行里的「交给 <电脑名>」；已经归别的电脑时是「拿回本机」。没有别的电脑时什么都不画。 */
export function TaskHandover({
  client,
  project,
  taskKey,
  computers,
  assignedTo,
  onChanged,
  notify,
}: {
  client: AyanamiClient;
  project: string;
  taskKey: string;
  computers: readonly TaskComputer[];
  assignedTo: TaskComputer | null;
  onChanged: () => Promise<unknown>;
  notify: Notify;
}) {
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const t = useT().tasks.computer;
  /** 刚交出去的结果；同步完一轮之前是「正在传」。 */
  const [handed, setHanded] = useState<(Assigned & { delivery: HandoverDelivery }) | null>(null);

  // 交出就会叫醒同步，这里等那一轮做完再看到了没有。对方不在时连接要等满十秒，所以不挡着界面。
  const checkReached = async () => {
    const delivery = await client
      .syncDeskNow()
      .then(() => client.getDeskStatus())
      .then(
        (status) => {
          queryClient.setQueryData(DESK_STATUS_QUERY_KEY, status);
          return handoverDelivery(status);
        },
        () => "waiting" as const,
      );
    setHanded((current) => current && { ...current, delivery });
  };
  const assign = useMutation({
    mutationFn: async ({ to, note }: { to: string; note?: string }) => {
      const result = await client.tasks.patchAsUser(project, {
        opId: `ui-assign-${crypto.randomUUID()}`,
        task_key: taskKey,
        operation: "assign",
        assign_to: to,
        ...(note ? { note } : {}),
      });
      return result.assigned as Assigned;
    },
    onSuccess: async (assigned) => {
      if (assigned.here) {
        setHanded(null);
        notify(t.takenBack);
      } else {
        setHanded({ ...assigned, delivery: "sending" });
        void checkReached();
      }
      await onChanged();
    },
  });
  const handTo = async ({ site, name }: TaskComputer) => {
    const note = await dialogs.prompt({
      title: t.handTo(name),
      label: t.note,
      placeholder: t.notePlaceholder,
      confirmLabel: t.handTo(name),
      multiline: true,
      optional: true,
      maxLength: 500,
    });
    // 按机器号交：名字可能重。
    if (note !== null) assign.mutate({ to: `S${site}`, note });
  };

  const others = computers.filter((computer) => !computer.here);
  if (!others.length) return null;
  const away = Boolean(assignedTo && !assignedTo.here);
  return (
    <>
      {away ? (
        <button
          type="button"
          className="atm-button"
          disabled={assign.isPending}
          onClick={() => assign.mutate({ to: "here" })}
        >
          {t.takeBack}
        </button>
      ) : (
        others.map((computer) => (
          <button
            type="button"
            className="atm-button"
            key={computer.site}
            disabled={assign.isPending}
            onClick={() => void handTo(computer)}
          >
            {t.handTo(computer.name)}
          </button>
        ))
      )}
      <MutationErrorAlert error={assign.error} className="atm-drawer-action-result" />
      {away && handed ? (
        <div
          className="atm-sync-note atm-drawer-action-result"
          data-tone={
            handed.warning ? "warning" : handed.delivery === "reached" ? "success" : "info"
          }
          role="status"
        >
          <p>{t.handed(handed.to ?? "", handed.count - 1, handed.delivery)}</p>
          <HandoverCode assigned={handed} />
          {handed.warning ? <HandoverWarning warning={handed.warning} /> : null}
        </div>
      ) : null}
    </>
  );
}
