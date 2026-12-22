import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArchiveIcon as Archive } from "@phosphor-icons/react/dist/icons/Archive";
import { ArrowCounterClockwiseIcon as ArrowCounterClockwise } from "@phosphor-icons/react/dist/icons/ArrowCounterClockwise";
import { PencilSimpleIcon as Pencil } from "@phosphor-icons/react/dist/icons/PencilSimple";
import { PlayIcon as Play } from "@phosphor-icons/react/dist/icons/Play";
import { PlusIcon as Plus } from "@phosphor-icons/react/dist/icons/Plus";
import type { AyanamiClient, RegisteredProject } from "@ayanami-task/client";
import { useDialogs } from "../components/atm-dialogs.js";
import { MutationErrorAlert, PageHead } from "../components/async-state.js";
import { Presence } from "../components/presence.js";
import type { DesktopBridge, Notify } from "../contracts.js";
import { collectionIncomplete, useCursorCollection } from "../cursor-collection.js";
import { isNewProjectTaskFor, NEW_PROJECT_TASK_EVENT } from "../hooks/new-project-task.js";
import { useRequestedRecord } from "../hooks/requested-record.js";
import { useI18n } from "../i18n/index.js";
import { useQueriesSettled } from "../queries-settled.js";
import type { RouteStageSlot } from "../routes/route-stage.js";
import type { ProjectTaskView } from "./project-task-controls.js";
import { CreateRecordModal } from "./create-record-modal.js";
import { CreateTaskModal } from "./create-task-modal.js";
import { ProjectDataModal } from "./project-data-modal.js";
import { ProjectDiagnostics, useProjectDiagnostics } from "./project-diagnostics.js";
import { ProjectSummary } from "./project-summary.js";
import { ProjectTaskControls, useProjectTaskViewState } from "./project-task-controls.js";
import { ProjectTaskViews } from "./project-task-views.js";
import { ProjectUpdateModal } from "./project-update-modal.js";
import { ProjectVaultAccess } from "./vault-access.js";
import { VAULT_ACCESS_KEY } from "./vault-parts.js";
import { useRecentClosedTasks } from "./recent-closed-tasks.js";
import { copyAndNotify } from "./mobile-sync-support.js";

export function ProjectPage({
  client,
  project,
  notify,
  openTask,
  onExit,
  desktop,
  onKnowledgeDraft,
  stage,
}: {
  client: AyanamiClient;
  project: RegisteredProject;
  /** 由路由舞台传入：首屏读完时通知换上；在后台准备时收到本项目的命令就立刻换上。 */
  stage?: RouteStageSlot;
  notify: Notify;
  openTask: (key: string) => void;
  onExit: () => void;
  desktop?: DesktopBridge;
  onKnowledgeDraft?: (recordKey: string) => void | Promise<void>;
}) {
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const i18n = useI18n();
  const { t } = i18n;
  const p = t.project.page;
  const [create, setCreate] = useState(false);
  const [createRecord, setCreateRecord] = useState(false);
  const [dataTools, setDataTools] = useState(false);
  const [updateProject, setUpdateProject] = useState(false);
  // 默认只拉未结束的任务；已结束的由 useRecentClosedTasks 按结束时间倒序按需加载。
  const tasks = useCursorCollection(["tasks", project.code, "ui", "open"], (cursor) =>
    client.tasks.pageForUi(project.code, {
      closed: "0",
      limit: 100,
      ...(cursor === undefined ? {} : { cursor }),
    }),
  );
  const [wantsAllClosed, setWantsAllClosed] = useState(false);
  const closedTasks = useRecentClosedTasks(client, project.code, wantsAllClosed);
  const taskView = useProjectTaskViewState(tasks.items, closedTasks.items);
  const { view, setView, filters, setFilters, taskSort, filteredTasks, sortedTasks, onTaskSort } =
    taskView;
  useEffect(() => setWantsAllClosed(taskView.wantsAllClosed), [taskView.wantsAllClosed]);
  const [locatedRecord, setLocatedRecord] = useState<{ key: string } | null>(null);
  useRequestedRecord(project.code, (key) => {
    setView("records");
    // 每次请求都是新对象：再搜同一条也重新滚过去。
    setLocatedRecord({ key });
  });
  const events = useQuery({
    queryKey: ["events", project.code],
    queryFn: () => client.events(project.code, undefined, 100),
    enabled: view === "timeline",
  });
  const records = useCursorCollection(
    ["records", project.code],
    (cursor) => client.projects.recordPage(project.code, 100, cursor),
    view === "records",
  );
  const lifecycle = useMutation({
    mutationFn: () =>
      project.lifecycle === "ARCHIVED"
        ? client.projects.restore(project.code)
        : client.projects.archive(project.code),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: ["projects"] });
      await queryClient.invalidateQueries({ queryKey: ["overview"] });
      notify(project.lifecycle === "ARCHIVED" ? p.notifyRestored : p.notifyArchived);
    },
  });
  const rename = useMutation({
    mutationFn: (name: string) => client.projects.rename(project.code, name),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: ["projects"] });
      await queryClient.invalidateQueries({ queryKey: ["overview"] });
      notify(p.notifyRenamed);
    },
  });
  const askRename = async () => {
    rename.reset();
    const name = await dialogs.prompt({
      title: p.renameTitle,
      label: p.renameLabel,
      confirmLabel: p.renameConfirm,
      initial: project.name,
      maxLength: 200,
    });
    if (name !== null && name !== project.name) rename.mutate(name);
  };
  const trash = useMutation({
    mutationFn: () => client.projects.trash(project.code),
    onSuccess: async () => {
      await queryClient.invalidateQueries();
      notify(p.notifyTrashed);
      onExit();
    },
  });
  const pending = stage?.pending ?? false;
  const onReady = stage?.onReady;
  const onCommand = stage?.onCommand;
  useEffect(() => {
    // 只认发给本项目的命令。还在后台准备时收到，说明用户已经要在这一页干活了：
    // 立刻换上来（先带加载态），在这一页打开弹窗。
    const listener = (event: Event) => {
      if (!isNewProjectTaskFor(event, project.code)) return;
      if (pending) onCommand?.();
      setCreate(true);
    };
    window.addEventListener(NEW_PROJECT_TASK_EVENT, listener);
    return () => window.removeEventListener(NEW_PROJECT_TASK_EVENT, listener);
  }, [pending, onCommand, project.code]);
  // 首屏要一起出现的几块：任务列表、已结束任务、进度条、目标与里程碑、Agent、项目更新、
  // 健康度（来自总览）、密钥库授权、筛选条的保存视图与里程碑选项，以及当前视图自己的数据
  // （记录、时间线只在选中时才读）。全部有了结果才换上，免得先闪一遍骨架和「尚未设置」。
  const firstScreenReady = useQueriesSettled(firstScreenQueries(project.code, view));
  useEffect(() => {
    if (firstScreenReady) onReady?.();
  }, [firstScreenReady, onReady]);
  const workItems = tasks.items as any[];
  const diagnostics = useProjectDiagnostics(client, project.code);
  const diagnosticsPanel = (
    <ProjectDiagnostics
      client={client}
      projectCode={project.code}
      openTask={openTask}
      diagnostics={diagnostics}
    />
  );
  return (
    <>
      <PageHead
        title={project.name}
        titleAction={
          <button
            type="button"
            className="atm-button atm-icon-button"
            aria-label={p.rename}
            title={p.rename}
            disabled={rename.isPending}
            onClick={() => void askRename()}
          >
            <Pencil size={16} />
          </button>
        }
        description={project.description || p.description(project.code)}
        actions={
          <>
            <ProjectVaultAccess client={client} project={project} notify={notify} />
            <button className="atm-button" onClick={() => setUpdateProject(true)}>
              {p.publishUpdate}
            </button>
            <button className="atm-button" onClick={() => setDataTools(true)}>
              {p.dataTools}
            </button>
            <button
              className="atm-button"
              onClick={async () => {
                const configs = await desktop?.getMcpConfigs?.();
                if (configs && desktop?.copyText)
                  await copyAndNotify(
                    desktop,
                    p.agentRuleWithCode(configs.agentRule, project.code),
                    p.notifyAgentRuleCopied,
                    notify,
                    i18n,
                  );
                else notify(p.notifyAgentBeginHint);
              }}
            >
              <Play size={16} />
              {p.startAgent}
            </button>
            <button
              className={`atm-button ${project.lifecycle === "ARCHIVED" ? "" : "danger"}`}
              onClick={() => lifecycle.mutate()}
              disabled={lifecycle.isPending}
            >
              {project.lifecycle === "ARCHIVED" ? (
                <ArrowCounterClockwise size={16} />
              ) : (
                <Archive size={16} />
              )}
              {project.lifecycle === "ARCHIVED" ? p.restore : p.archive}
            </button>
            {project.lifecycle === "ARCHIVED" ? (
              <button
                className="atm-button danger"
                disabled={trash.isPending}
                onClick={async () => {
                  if (
                    await dialogs.confirm({
                      title: p.confirmTrash.title,
                      message: p.confirmTrash.message,
                      confirmLabel: p.confirmTrash.confirm,
                      tone: "danger",
                    })
                  )
                    trash.mutate();
                }}
              >
                {p.trash}
              </button>
            ) : null}
            {view === "records" ? (
              <button
                className="atm-button primary"
                onClick={() => setCreateRecord(true)}
                disabled={project.lifecycle !== "ACTIVE"}
              >
                <Plus size={16} />
                {p.newRecord}
              </button>
            ) : (
              <button
                className="atm-button primary"
                onClick={() => setCreate(true)}
                disabled={project.lifecycle !== "ACTIVE"}
              >
                <Plus size={16} />
                {p.newTask}
              </button>
            )}
          </>
        }
      />
      {/* 出错时诊断区自动展开并排到页首；平时折叠在页尾。 */}
      {diagnostics.atTop ? diagnosticsPanel : null}
      <ProjectSummary
        client={client}
        projectCode={project.code}
        workItems={workItems}
        tasksLoading={tasks.isLoading}
        tasksIncomplete={collectionIncomplete(tasks)}
        openTask={openTask}
      >
        <ProjectTaskControls
          client={client}
          project={project.code}
          tasks={taskView.allTasks}
          view={view}
          onViewChange={(next) => {
            setLocatedRecord(null);
            setView(next);
          }}
          filters={filters}
          onFiltersChange={setFilters}
          notify={notify}
        />
        <ProjectTaskViews
          view={view}
          tasks={tasks}
          records={records}
          locatedRecord={locatedRecord}
          pending={pending}
          events={events}
          filteredTasks={filteredTasks}
          sortedTasks={sortedTasks}
          closedRows={taskView.closedRows}
          closedTasks={closedTasks}
          taskSort={taskSort}
          onTaskSort={onTaskSort}
          onOpenTask={openTask}
          {...(onKnowledgeDraft === undefined ? {} : { onExtractKnowledge: onKnowledgeDraft })}
        />
      </ProjectSummary>
      {diagnostics.atTop ? null : diagnosticsPanel}
      <MutationErrorAlert errors={[lifecycle.error, trash.error, rename.error]} />
      <Presence present={create} inertWhenClosing>
        {create ? (
          <CreateTaskModal
            client={client}
            project={project.code}
            close={() => setCreate(false)}
            notify={notify}
          />
        ) : null}
      </Presence>
      <Presence present={createRecord} inertWhenClosing>
        {createRecord ? (
          <CreateRecordModal
            client={client}
            project={project.code}
            close={() => setCreateRecord(false)}
            notify={notify}
          />
        ) : null}
      </Presence>
      <Presence present={updateProject} inertWhenClosing>
        {updateProject ? (
          <ProjectUpdateModal
            client={client}
            project={project.code}
            close={() => setUpdateProject(false)}
            notify={notify}
          />
        ) : null}
      </Presence>
      <Presence present={dataTools} inertWhenClosing>
        {dataTools ? (
          <ProjectDataModal
            client={client}
            project={project.code}
            close={() => setDataTools(false)}
            notify={notify}
          />
        ) : null}
      </Presence>
    </>
  );
}

/** 项目页换上来之前要等的查询。视图相关的只在该视图选中时才读，所以按视图加。 */
export function firstScreenQueries(code: string, view: ProjectTaskView): unknown[][] {
  return [
    ["tasks", code, "ui", "open"],
    ["tasks", code, "ui", "closed"],
    ["tasks", code, "progress-strip"],
    ["brief", code],
    ["agents", code],
    ["project-updates", code],
    ["overview"],
    [...VAULT_ACCESS_KEY],
    // 筛选条（保存视图、里程碑选项）只在任务类视图里渲染；记录、时间线下它的查询不会
    // 被创建，放进来就永远等不齐。
    ...(view === "records" || view === "timeline"
      ? []
      : [
          ["saved-views", code],
          ["milestones", code],
        ]),
    ...(view === "records" ? [["records", code]] : []),
    ...(view === "timeline" ? [["events", code]] : []),
  ];
}
