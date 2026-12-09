import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { XIcon as X } from "@phosphor-icons/react/dist/icons/X";
import type { AyanamiClient, ImportSourceRef } from "@ayanami-task/client";
import { useDialogs } from "../components/atm-dialogs.js";
import { Empty, LoadingRows, MutationErrorAlert } from "../components/async-state.js";
import type { PresenceRootProps } from "../components/presence.js";
import type { Notify } from "../contracts.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { useI18n, type Catalog } from "../i18n/index.js";
import { backupKindLabel, formatTime } from "../presentation.js";

/**
 * 导入预览的警告（ADR-018 第 4 节）：界面应答的 `warningCodes` 与 `warnings` 一一对应，按码取目录；
 * 没有码（旧应答）或认不出的码显示 `warnings` 原文。
 */
export function importWarnings(
  preview: { warnings?: unknown; warningCodes?: unknown },
  t: Catalog,
): string[] {
  const warnings = Array.isArray(preview.warnings) ? preview.warnings.map(String) : [];
  const codes = Array.isArray(preview.warningCodes) ? preview.warningCodes : [];
  const byCode = t.errors.importWarning as Record<string, string | undefined>;
  return warnings.map((warning, index) => {
    const code = codes[index];
    return (typeof code === "string" && byCode[code]) || warning;
  });
}

export function ProjectDataModal({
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
  const dialogs = useDialogs();
  const i18n = useI18n();
  const t = i18n.t.data.projectData;
  const shared = i18n.t.data.backup;
  const dialogRef = useDialogAccessibility(close, presenceRootProps["data-presence"] !== "closing");
  const backups = useQuery({
    queryKey: ["backups", project],
    queryFn: () => client.backups.list(project),
  });
  const [source, setSource] = useState<{ name: string; content: string } | null>(null);
  const [preview, setPreview] = useState<Record<string, any> | null>(null);
  const createBackup = useMutation({
    mutationFn: () => client.backups.create(project),
    onSuccess: async () => {
      await backups.refetch();
      notify(t.created);
    },
  });
  const restore = useMutation({
    // 只恢复这个项目：3.0 的备份是整库的，要指明范围（2.0 忽略这个请求体）。
    mutationFn: (id: string) => client.backups.restore(id, { scope: "PROJECT", project }),
    onSuccess: async () => {
      await queryClient.invalidateQueries();
      notify(t.restored);
    },
  });
  const exportData = useMutation({
    mutationFn: (format: "aytproj" | "json" | "csv") => client.data.exportProject(project, format),
    onSuccess: async (result) => {
      notify(t.export.done(String(result.path)));
      await queryClient.invalidateQueries({ queryKey: ["import-sources"] });
    },
  });
  // 导入项目包：导出目录里的 .aytproj（含 2.0 的导出）与 2.x 的项目备份，导入为新项目。
  const importSources = useQuery({
    queryKey: ["import-sources"],
    queryFn: () => client.data.importSources(),
  });
  const [packagePreview, setPackagePreview] = useState<Record<string, any> | null>(null);
  const [importCode, setImportCode] = useState("");
  const previewPackage = useMutation({
    mutationFn: (source: ImportSourceRef) => client.data.previewImport(source),
    onSuccess: (result) => {
      setPackagePreview(result);
      setImportCode(String(result.codeTaken ? result.suggestedCode : (result.project?.code ?? "")));
    },
  });
  const applyPackage = useMutation({
    // 按钮只在有预览时出现，这里只是兜底：没有预览就什么都不做。
    mutationFn: async () =>
      packagePreview
        ? client.data.applyImport(packagePreview.source as ImportSourceRef, importCode.trim())
        : null,
    onSuccess: async (result) => {
      if (!result) return;
      setPackagePreview(null);
      await queryClient.invalidateQueries();
      notify(t.packages.imported(String(result.code)));
    },
  });
  const packageRows = [
    ...(importSources.data?.packages ?? []).map((item) => ({
      key: `package:${String(item.origin)}:${String(item.name)}`,
      source: item.source as ImportSourceRef,
      title: String(item.name),
      sub: t.packages.packageSub(
        item.origin === "LEGACY_EXPORTS",
        formatTime(String(item.modifiedAt ?? ""), i18n),
        (Number(item.sizeBytes ?? 0) / 1024).toFixed(1),
      ),
    })),
    ...(importSources.data?.legacyBackups ?? [])
      .filter((item) => item.importable === "AS_PROJECT")
      .map((item) => ({
        key: `legacy:${String(item.id)}`,
        source: item.source as ImportSourceRef,
        title: t.packages.legacyTitle(
          item.project ? String(item.project) : null,
          String(item.reason ?? ""),
        ),
        sub: t.packages.sizeSub(
          formatTime(String(item.createdAt ?? ""), i18n),
          (Number(item.sizeBytes ?? 0) / 1024).toFixed(1),
        ),
      })),
  ];
  const previewImport = useMutation({
    // 「生成预览」在没选文件时不可点；这里同样只是兜底。
    mutationFn: async () =>
      source
        ? client.data.previewAgentTask({
            project,
            content: source.content,
            sourceName: source.name,
          })
        : null,
    onSuccess: (result) => {
      if (result) setPreview(result);
    },
  });
  const applyImport = useMutation({
    mutationFn: async () =>
      source && preview
        ? client.data.applyAgentTask({
            project,
            content: source.content,
            sourceName: source.name,
            expectedSha256: preview.sha256,
          })
        : null,
    onSuccess: async (result) => {
      if (!result) return;
      await queryClient.invalidateQueries();
      notify(result.alreadyImported ? t.agentTask.notifyAlready : t.agentTask.imported);
    },
  });
  return (
    <div {...presenceRootProps} className="atm-modal-backdrop">
      <section
        ref={dialogRef}
        className="atm-modal wide"
        role="dialog"
        aria-modal="true"
        aria-labelledby="data-tools-title"
        tabIndex={-1}
      >
        <header className="atm-modal-head">
          <h2 id="data-tools-title">{t.title}</h2>
          <button
            className="atm-button atm-icon-button"
            onClick={close}
            aria-label={i18n.t.common.close}
          >
            <X size={17} />
          </button>
        </header>
        <div className="atm-modal-body atm-form">
          <section className="atm-section">
            <div className="atm-actions" style={{ justifyContent: "space-between" }}>
              <div>
                <h3>{t.backups}</h3>
                <div className="atm-row-sub">{t.backupsHint}</div>
              </div>
              <button
                className="atm-button primary"
                disabled={createBackup.isPending}
                onClick={() => createBackup.mutate()}
              >
                {shared.create}
              </button>
            </div>
            <div className="atm-panel" style={{ marginTop: 12 }}>
              {backups.isLoading ? (
                <LoadingRows count={2} />
              ) : backups.data?.length ? (
                <div className="atm-list">
                  {backups.data.map((backup) => (
                    <div className="atm-row" key={backup.id}>
                      <div>
                        <div className="atm-row-title">
                          {shared.rowTitle(
                            backup.scope === "STORE",
                            backupKindLabel(backup.reason ?? backup.kind, i18n),
                            (Number(backup.sizeBytes) / 1024).toFixed(1),
                          )}
                        </div>
                        <div className="atm-row-sub">
                          {formatTime(backup.createdAt, i18n)} ·{" "}
                          {backup.verifiedAt ? shared.verified : shared.unverified}
                        </div>
                      </div>
                      <button
                        className="atm-button danger"
                        disabled={restore.isPending}
                        onClick={async () => {
                          if (
                            await dialogs.confirm({
                              title: t.confirmRestore.title,
                              message: t.confirmRestore.message,
                              confirmLabel: shared.restore,
                              tone: "danger",
                            })
                          )
                            restore.mutate(String(backup.id));
                        }}
                      >
                        {shared.restore}
                      </button>
                    </div>
                  ))}
                </div>
              ) : (
                <Empty title={t.emptyTitle} text={shared.emptyText} />
              )}
            </div>
          </section>
          <section className="atm-section">
            <h3>{t.export.title}</h3>
            <div className="atm-row-sub" style={{ marginBottom: 10 }}>
              {t.export.hint}
            </div>
            <div className="atm-actions">
              <button
                className="atm-button"
                disabled={exportData.isPending}
                onClick={() => exportData.mutate("aytproj")}
              >
                {t.export.aytproj}
              </button>
              <button
                className="atm-button"
                disabled={exportData.isPending}
                onClick={() => exportData.mutate("json")}
              >
                {t.export.json}
              </button>
              <button
                className="atm-button"
                disabled={exportData.isPending}
                onClick={() => exportData.mutate("csv")}
              >
                {t.export.csv}
              </button>
            </div>
          </section>
          <section className="atm-section">
            <h3>{t.packages.title}</h3>
            <div className="atm-row-sub" style={{ marginBottom: 10 }}>
              {t.packages.hint}
            </div>
            <div className="atm-panel">
              {importSources.isLoading ? (
                <LoadingRows count={2} />
              ) : packageRows.length ? (
                <div className="atm-list">
                  {packageRows.map((row) => (
                    <div className="atm-row" key={row.key}>
                      <div>
                        <div className="atm-row-title">{row.title}</div>
                        <div className="atm-row-sub">{row.sub}</div>
                      </div>
                      <button
                        className="atm-button"
                        disabled={previewPackage.isPending}
                        onClick={() => previewPackage.mutate(row.source)}
                      >
                        {t.packages.preview}
                      </button>
                    </div>
                  ))}
                </div>
              ) : (
                <Empty title={t.packages.emptyTitle} text={t.packages.emptyText} />
              )}
            </div>
            {packagePreview ? (
              <div
                className="atm-panel-body"
                style={{ marginTop: 8 }}
                data-testid="package-preview"
              >
                <div>
                  {t.packages.summary(
                    String(packagePreview.project?.code),
                    String(packagePreview.project?.name),
                    packagePreview.counts?.work_items !== undefined
                      ? Number(packagePreview.counts.work_items)
                      : null,
                    Number(packagePreview.attachments ?? 0),
                  )}
                </div>
                {packagePreview.codeTaken ? (
                  <div className="atm-row-sub">
                    {t.packages.codeTaken(String(packagePreview.project?.code))}
                  </div>
                ) : null}
                <div className="atm-field" style={{ marginTop: 10 }}>
                  <label htmlFor="import-code">{t.packages.code}</label>
                  <input
                    id="import-code"
                    value={importCode}
                    maxLength={12}
                    onChange={(event) => setImportCode(event.target.value.toUpperCase())}
                  />
                </div>
                <div className="atm-actions" style={{ marginTop: 10 }}>
                  <button
                    className="atm-button primary"
                    disabled={!importCode.trim() || applyPackage.isPending}
                    onClick={() => applyPackage.mutate()}
                  >
                    {t.packages.apply}
                  </button>
                  <button className="atm-button" onClick={() => setPackagePreview(null)}>
                    {i18n.t.common.cancel}
                  </button>
                </div>
              </div>
            ) : null}
          </section>
          <section className="atm-section">
            <h3>{t.agentTask.title}</h3>
            <div className="atm-field">
              <label htmlFor="agenttask-file">{t.agentTask.file}</label>
              <input
                id="agenttask-file"
                type="file"
                accept=".md,text/markdown,text/plain"
                onChange={async (event) => {
                  const file = event.target.files?.[0];
                  setPreview(null);
                  setSource(file ? { name: file.name, content: await file.text() } : null);
                }}
              />
            </div>
            <div className="atm-actions" style={{ marginTop: 10 }}>
              <button
                className="atm-button"
                disabled={!source || previewImport.isPending}
                onClick={() => previewImport.mutate()}
              >
                {t.agentTask.preview}
              </button>
              {preview ? (
                <button
                  className="atm-button primary"
                  disabled={preview.alreadyImported || applyImport.isPending}
                  onClick={() => applyImport.mutate()}
                >
                  {preview.alreadyImported ? t.agentTask.alreadyImported : t.agentTask.apply}
                </button>
              ) : null}
            </div>
            {preview ? (
              <div className="atm-panel-body" style={{ marginTop: 8 }}>
                {t.agentTask.summary(
                  Number(preview.objectiveCount),
                  Number(preview.milestoneCount),
                  Number(preview.taskCount),
                  Number(preview.recordCount),
                )}
                {importWarnings(preview, i18n.t).map((warning, index) => (
                  <div className="atm-row-sub" key={`${index}:${warning}`}>
                    {t.agentTask.warning(warning)}
                  </div>
                ))}
              </div>
            ) : null}
          </section>
          <MutationErrorAlert
            errors={[
              createBackup.error,
              restore.error,
              exportData.error,
              importSources.error,
              previewPackage.error,
              applyPackage.error,
              previewImport.error,
              applyImport.error,
            ]}
          />
        </div>
        <footer className="atm-modal-foot">
          <button className="atm-button" onClick={close}>
            {i18n.t.common.close}
          </button>
        </footer>
      </section>
    </div>
  );
}
