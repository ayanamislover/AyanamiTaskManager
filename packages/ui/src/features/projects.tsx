import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowCounterClockwiseIcon as ArrowCounterClockwise } from "@phosphor-icons/react/dist/icons/ArrowCounterClockwise";
import { ArrowRightIcon as ArrowRight } from "@phosphor-icons/react/dist/icons/ArrowRight";
import { CaretDownIcon as CaretDown } from "@phosphor-icons/react/dist/icons/CaretDown";
import { PlusIcon as Plus } from "@phosphor-icons/react/dist/icons/Plus";
import { XIcon as X } from "@phosphor-icons/react/dist/icons/X";
import { TrashIcon as Trash } from "@phosphor-icons/react/dist/icons/Trash";
import type { AyanamiClient } from "@ayanami-task/client";
import { AtmSelect } from "../components/atm-select.js";
import { useDialogs } from "../components/atm-dialogs.js";
import {
  Empty,
  ErrorState,
  isCommittedError,
  LoadingRows,
  MutationErrorAlert,
  PageHead,
  SectionLoadError,
  uncommittedError,
} from "../components/async-state.js";
import { Presence, type PresenceRootProps } from "../components/presence.js";
import type { DesktopBridge, McpClient, Notify } from "../contracts.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { AGENT_CLIENT_NAMES, useI18n } from "../i18n/index.js";
import { Status, formatTime, statusLabel } from "../presentation.js";
import { useProjectOrder, useProjectReorder } from "../project-order.js";
import { DeletedBackupRecovery } from "./deleted-backup-recovery.js";
import { copyAndNotify } from "./mobile-sync-support.js";

export function ProjectWizard({
  client,
  close,
  notify,
  onCreated,
  desktop,
  ...presenceRootProps
}: {
  client: AyanamiClient;
  close: () => void;
  notify: Notify;
  onCreated: (code: string) => void;
  desktop?: DesktopBridge;
} & PresenceRootProps) {
  const i18n = useI18n();
  const t = i18n.t.projects.wizard;
  const queryClient = useQueryClient();
  const dialogRef = useDialogAccessibility(close, presenceRootProps["data-presence"] !== "closing");
  const [step, setStep] = useState(0);
  const [connection, setConnection] = useState<"" | "testing" | "ok">("");
  const [form, setForm] = useState({
    name: "",
    code: "",
    path: "",
    description: "",
    mode: "AUTO",
    objective: "",
    milestone: "",
  });
  const configs = useQuery({
    queryKey: ["wizard-mcp-configs"],
    queryFn: () => desktop!.getMcpConfigs!(),
    enabled: step === 2 && Boolean(desktop?.getMcpConfigs),
  });
  const install = useMutation({
    mutationFn: (target: McpClient) => desktop!.installMcp!(target),
    onSuccess: (result) => notify(t.installed(result.path)),
    onError: (error) => notify(t.installFailed(i18n.errorText(error))),
  });
  const mutation = useMutation({
    mutationFn: async () => {
      const project = await client.projects.create({
        name: form.name,
        sourcePath: form.path.trim() || null,
        description: form.description,
        coordinationMode: form.mode as "SOLO" | "AUTO" | "MULTI",
        ...(form.code.trim() ? { code: form.code.trim() } : {}),
      });
      if (form.objective.trim()) {
        const objective = await client.projects.createObjectiveAsUser(project.code, {
          opId: `ui-objective-${crypto.randomUUID()}`,
          title: form.objective.trim(),
          description: "",
          definitionOfDone: [],
        });
        if (form.milestone.trim())
          await client.projects.createMilestoneAsUser(project.code, {
            opId: `ui-milestone-${crypto.randomUUID()}`,
            objectiveId: objective.id,
            title: form.milestone.trim(),
            description: "",
          });
      }
      return project;
    },
    onSuccess: async (project) => {
      await queryClient.invalidateQueries();
      notify(t.created(project.code));
      close();
      onCreated(project.code);
    },
  });
  const field = (key: keyof typeof form, value: string) =>
    setForm((current) => ({ ...current, [key]: value }));
  return (
    <div {...presenceRootProps} className="atm-modal-backdrop" role="presentation">
      <section
        ref={dialogRef}
        className="atm-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="project-wizard-title"
        tabIndex={-1}
      >
        <header className="atm-modal-head">
          <h2 id="project-wizard-title">{t.title}</h2>
          <button
            className="atm-button atm-icon-button"
            aria-label={i18n.t.common.close}
            onClick={close}
          >
            <X size={17} />
          </button>
        </header>
        <div className="atm-modal-body">
          <div className="atm-actions" style={{ marginBottom: 20 }}>
            {[t.steps.basics, t.steps.goals, t.steps.agents].map((label, index) => (
              <span key={label} className={`atm-badge ${step === index ? "primary" : ""}`}>
                {label}
              </span>
            ))}
          </div>
          {step === 0 ? (
            <div className="atm-form">
              <div className="atm-form-grid">
                <div className="atm-field">
                  <label htmlFor="project-name">{t.name}</label>
                  <input
                    id="project-name"
                    value={form.name}
                    onChange={(e) => field("name", e.target.value)}
                    data-dialog-autofocus
                  />
                </div>
                <div className="atm-field">
                  <label htmlFor="project-code">{t.code}</label>
                  <input
                    id="project-code"
                    value={form.code}
                    onChange={(e) => field("code", e.target.value.toUpperCase())}
                    placeholder={t.codePlaceholder}
                  />
                </div>
              </div>
              <div className="atm-field">
                <label htmlFor="project-path">{t.path}</label>
                <input
                  id="project-path"
                  value={form.path}
                  onChange={(e) => field("path", e.target.value)}
                  placeholder={t.pathPlaceholder}
                />
                <small>{t.pathHint}</small>
              </div>
              <div className="atm-field">
                <label htmlFor="project-description">{t.description}</label>
                <textarea
                  id="project-description"
                  value={form.description}
                  onChange={(e) => field("description", e.target.value)}
                />
              </div>
              <div className="atm-field">
                <label htmlFor="project-mode">{t.mode}</label>
                <AtmSelect
                  id="project-mode"
                  ariaLabel={t.mode}
                  value={form.mode}
                  options={(["SOLO", "AUTO", "MULTI"] as const).map((value) => ({
                    value,
                    label: i18n.t.status.other[value],
                  }))}
                  onChange={(mode) => field("mode", mode)}
                />
              </div>
            </div>
          ) : step === 1 ? (
            <div className="atm-form">
              <div className="atm-field">
                <label htmlFor="project-objective">{t.objective}</label>
                <input
                  id="project-objective"
                  value={form.objective}
                  onChange={(e) => field("objective", e.target.value)}
                  data-dialog-autofocus
                />
                <small>{t.objectiveHint}</small>
              </div>
              <div className="atm-field">
                <label htmlFor="project-milestone">{t.milestone}</label>
                <input
                  id="project-milestone"
                  value={form.milestone}
                  onChange={(e) => field("milestone", e.target.value)}
                />
              </div>
            </div>
          ) : (
            <div className="atm-form">
              <div className="atm-row">
                <div>
                  <div className="atm-row-title">{form.name}</div>
                  <div className="atm-row-sub">
                    {form.code || t.autoCode} · {statusLabel(form.mode, i18n)} ·{" "}
                    {form.path || t.noPath}
                  </div>
                </div>
                <Status value={connection === "ok" ? "ACTIVE" : "UNKNOWN"} />
              </div>
              {desktop?.getMcpConfigs ? (
                <>
                  <div className="atm-row-sub">{t.mcpHint}</div>
                  <div className="atm-actions">
                    {(["CODEX", "CLAUDE", "CLAUDE_CODE", "KIMI_CODE"] as const).map((target) => (
                      <button
                        key={target}
                        className="atm-button"
                        disabled={install.isPending || !desktop.installMcp}
                        onClick={() => install.mutate(target)}
                      >
                        {t.installTo(AGENT_CLIENT_NAMES[target])}
                      </button>
                    ))}
                    <button
                      className="atm-button"
                      disabled={!configs.data || !desktop.copyText}
                      onClick={() =>
                        void copyAndNotify(
                          desktop,
                          configs.data!.stdio,
                          i18n.t.settings.mcp.copied(t.copyConfig),
                          notify,
                          i18n,
                        )
                      }
                    >
                      {t.copyConfig}
                    </button>
                    <button
                      className="atm-button"
                      onClick={async () => {
                        setConnection("testing");
                        await client.status();
                        setConnection("ok");
                      }}
                    >
                      {t.testConnection}
                    </button>
                  </div>
                  <div className="atm-row-sub">
                    {connection
                      ? t.connection[connection]
                      : configs.isLoading
                        ? t.connection.loadingConfigs
                        : t.connection.idle}
                  </div>
                </>
              ) : (
                <div className="atm-row-sub">{t.browserHint}</div>
              )}
            </div>
          )}
          <MutationErrorAlert errors={[mutation.error, install.error]} style={{ marginTop: 14 }} />
        </div>
        <footer className="atm-modal-foot">
          {step > 0 ? (
            <button className="atm-button" onClick={() => setStep(step - 1)}>
              {t.back}
            </button>
          ) : null}
          {step < 2 ? (
            <button
              className="atm-button primary"
              disabled={step === 0 && !form.name.trim()}
              onClick={() => setStep(step + 1)}
            >
              {t.next} <ArrowRight size={16} />
            </button>
          ) : (
            <button
              className="atm-button primary"
              disabled={!form.name.trim() || mutation.isPending}
              onClick={() => mutation.mutate()}
            >
              {mutation.isPending ? t.creating : t.submit}
            </button>
          )}
        </footer>
      </section>
    </div>
  );
}

export function ProjectsPage({
  client,
  onProject,
  notify,
  desktop,
}: {
  client: AyanamiClient;
  onProject: (code: string) => void;
  notify: Notify;
  desktop?: DesktopBridge;
}) {
  const t = useI18n().t.projects;
  const [wizard, setWizard] = useState(false);
  const query = useQuery({ queryKey: ["projects"], queryFn: () => client.projects.list() });
  // 卡片和侧栏读同一份手动顺序，两处永远一致。
  const projectOrder = useProjectOrder(client);
  const projects = projectOrder.apply(query.data ?? []);
  const reorder = useProjectReorder(
    projects.map((project) => project.id),
    projectOrder,
    "horizontal",
  );
  return (
    <>
      <PageHead
        title={t.title}
        description={t.description}
        actions={
          <button className="atm-button primary" onClick={() => setWizard(true)}>
            <Plus size={16} />
            {t.create}
          </button>
        }
      />
      {query.isLoading ? (
        <LoadingRows count={5} />
      ) : query.error ? (
        <ErrorState error={query.error} />
      ) : projects.length === 0 ? (
        <section className="atm-panel">
          <Empty
            title={t.emptyTitle}
            text={t.emptyText}
            action={
              <button className="atm-button primary" onClick={() => setWizard(true)}>
                {t.createFirst}
              </button>
            }
          />
        </section>
      ) : (
        <section className="atm-project-grid">
          {projects.map((project) => (
            <article className="atm-project" key={project.id} {...reorder(project.id)}>
              <button className="atm-project-main" onClick={() => onProject(project.code)}>
                <div>
                  <span className="atm-project-code">{project.code}</span>
                  <Status value={project.lifecycle} />
                </div>
                <h2>{project.name}</h2>
                <p>{project.description || t.noDescription}</p>
                <div className="atm-project-footer">
                  <span className="atm-row-sub">{project.sourcePaths[0] ?? t.noSourcePath}</span>
                  <ArrowRight size={18} />
                </div>
              </button>
            </article>
          ))}
        </section>
      )}
      <ProjectTrash client={client} notify={notify} />
      <DeletedBackupRecovery client={client} notify={notify} onProject={onProject} />
      <Presence present={wizard} inertWhenClosing>
        {wizard ? (
          <ProjectWizard
            client={client}
            close={() => setWizard(false)}
            notify={notify}
            onCreated={onProject}
            {...(desktop ? { desktop } : {})}
          />
        ) : null}
      </Presence>
    </>
  );
}

/**
 * 项目页的垃圾箱分区（ATM-T-0492）。
 *
 * 原来恢复按钮写在项目网格里，但网格的数据来自 client.projects.list()，而那个接口从来不返回
 * TRASHED 项目——按钮永远渲染不出来，「移入垃圾箱」成了单向操作。垃圾箱单独取数，
 * 默认折叠，没有被删的项目时整块不出现。
 */
export function ProjectTrash({ client, notify }: { client: AyanamiClient; notify: Notify }) {
  const i18n = useI18n();
  const t = i18n.t.projects.trash;
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  // null = 用户还没动过：有 Agent 等着授权时默认展开，否则默认折叠（ATM-T-0494）。
  const [collapsedChoice, setCollapsed] = useState<boolean | null>(null);
  const trashed = useQuery({
    queryKey: ["projects", "trash"],
    queryFn: () => client.projects.trashed(),
  });
  const restore = useMutation({
    mutationFn: (code: string) => client.projects.restore(code),
    onSuccess: async (project) => {
      await queryClient.invalidateQueries();
      notify(t.restored(project.code));
    },
  });
  const purge = useMutation({
    // 用户输入的确认词原样交给服务端核对，不在界面里替用户填。
    mutationFn: ({ code, version, typed }: { code: string; version: number; typed: string }) =>
      client.projects.purge(code, version, typed),
    onSuccess: async ({ code }) => {
      await queryClient.invalidateQueries();
      notify(t.purged(code));
    },
    // 删除已经生效、只是有文件留到下次启动再清：刷新列表，并用通知说明清理待重试。
    // 不放进垃圾箱面板的错误条：删的是最后一个项目时，面板会随列表清空一起消失。
    onError: async (error) => {
      if (!isCommittedError(error)) return;
      await queryClient.invalidateQueries();
      notify(i18n.errorText(error));
    },
  });
  const confirmPurge = async (project: { code: string; name: string; version: number }) => {
    const typed = await dialogs.prompt({
      title: t.purgeTitle(project.name),
      label: t.purgeLabel(project.code),
      placeholder: project.code,
      maxLength: 40,
      confirmLabel: t.purge,
      tone: "danger",
      verbatim: true,
    });
    if (typed === null) return;
    purge.mutate({ code: project.code, version: project.version, typed });
  };
  const decide = useMutation({
    mutationFn: ({ id, approve }: { id: string; approve: boolean }) =>
      approve
        ? client.projects.approveRestoreRequest(id)
        : client.projects.rejectRestoreRequest(id),
    // 处理完最后一条请求后「默认展开」的条件就没了；用户正看着这块，不能让它当面收起来。
    onMutate: () => setCollapsed((value) => value ?? false),
    onSuccess: async ({ request, project }) => {
      await queryClient.invalidateQueries();
      notify(
        request.status === "APPROVED"
          ? t.approved(project.code, request.requestedBy)
          : t.rejected(project.code, request.requestedBy),
      );
    },
  });
  const projects = trashed.data ?? [];
  const pending = projects.filter((project) => project.restoreRequest).length;
  // 首读失败时数量未知：默认展开把错误亮出来，计数写「—」而不是「0」。
  const unreadable = Boolean(trashed.error) && trashed.data === undefined;
  const collapsed = collapsedChoice ?? (pending === 0 && !unreadable);
  const busy = restore.isPending || decide.isPending || purge.isPending;
  if (!trashed.error && projects.length === 0) return null;
  return (
    <section
      className={`atm-panel atm-engineering atm-project-trash${collapsed ? " is-collapsed" : ""}`}
      aria-label={t.aria}
    >
      <div className="atm-panel-head">
        <button
          type="button"
          className="atm-engineering-toggle"
          aria-label={collapsed ? t.expandAria : t.collapseAria}
          aria-expanded={!collapsed}
          aria-controls="project-trash-content"
          onClick={() => setCollapsed(!collapsed)}
        >
          <CaretDown size={17} aria-hidden="true" />
          <span>
            <strong>{t.heading(unreadable ? null : projects.length)}</strong>
            <small>
              {unreadable ? t.unreadable : pending ? t.pendingRequests(pending) : t.hint}
            </small>
          </span>
        </button>
        {pending ? <span className="atm-badge warning">{t.pendingBadge(pending)}</span> : null}
      </div>
      <div id="project-trash-content" hidden={collapsed}>
        {trashed.error ? (
          <SectionLoadError
            message={unreadable ? t.loadFailed : t.refreshFailed}
            onRetry={() => void trashed.refetch()}
          />
        ) : null}
        {unreadable ? (
          <ErrorState error={trashed.error} />
        ) : (
          <div className="atm-panel-body atm-project-grid">
            {projects.map((project) => (
              <article className="atm-project" key={project.id}>
                <div className="atm-project-main" aria-disabled="true">
                  <div>
                    <span className="atm-project-code">{project.code}</span>
                    <Status value={project.lifecycle} />
                  </div>
                  <h2>{project.name}</h2>
                  <p>{project.description || i18n.t.projects.noDescription}</p>
                  <div className="atm-project-footer">
                    <span className="atm-row-sub">
                      {project.sourcePaths[0] ?? i18n.t.projects.noSourcePath}
                    </span>
                  </div>
                </div>
                {project.restoreRequest ? (
                  <>
                    <div className="atm-inline-warning atm-restore-request" role="status">
                      <strong>{t.requestTitle(project.restoreRequest.requestedBy)}</strong>
                      <span>
                        {project.restoreRequest.sourceCwd ?? t.noSourceCwd} ·{" "}
                        {formatTime(project.restoreRequest.updatedAt, i18n)}
                        {project.restoreRequest.requestCount > 1
                          ? ` · ${t.requestCount(project.restoreRequest.requestCount)}`
                          : ""}
                      </span>
                    </div>
                    <div className="atm-actions atm-trash-card-actions">
                      <button
                        className="atm-button primary"
                        aria-label={t.approveAria(project.name)}
                        disabled={busy}
                        onClick={() =>
                          decide.mutate({ id: project.restoreRequest!.id, approve: true })
                        }
                      >
                        <ArrowCounterClockwise size={16} />
                        {t.approve}
                      </button>
                      <button
                        className="atm-button"
                        aria-label={t.rejectAria(project.name)}
                        disabled={busy}
                        onClick={() =>
                          decide.mutate({ id: project.restoreRequest!.id, approve: false })
                        }
                      >
                        <X size={16} />
                        {t.reject}
                      </button>
                      <button
                        className="atm-button danger"
                        aria-label={t.purgeAria(project.name)}
                        disabled={busy}
                        onClick={() => void confirmPurge(project)}
                      >
                        <Trash size={16} />
                        {t.purge}
                      </button>
                    </div>
                  </>
                ) : (
                  <div className="atm-actions atm-trash-card-actions">
                    <button
                      className="atm-button"
                      aria-label={t.restoreAria(project.name)}
                      disabled={busy}
                      onClick={() => restore.mutate(project.code)}
                    >
                      <ArrowCounterClockwise size={16} />
                      {t.restore}
                    </button>
                    <button
                      className="atm-button danger"
                      aria-label={t.purgeAria(project.name)}
                      disabled={busy}
                      onClick={() => void confirmPurge(project)}
                    >
                      <Trash size={16} />
                      {t.purge}
                    </button>
                  </div>
                )}
              </article>
            ))}
          </div>
        )}
        <MutationErrorAlert
          error={restore.error ?? decide.error ?? uncommittedError(purge.error)}
        />
      </div>
    </section>
  );
}
