import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CaretDownIcon as CaretDown } from "@phosphor-icons/react/dist/icons/CaretDown";
import type { AyanamiClient } from "@ayanami-task/client";
import { useDialogs } from "../components/atm-dialogs.js";
import { ErrorState, LoadingRows, MutationErrorAlert } from "../components/async-state.js";
import type { Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { backupKindLabel, formatTime } from "../presentation.js";

/** Historical whole-store snapshots are User-only. A recovered project is imported with a fresh
 * identity; this panel never rolls back or overwrites any project in the current database. */
export function DeletedBackupRecovery({
  client,
  notify,
  onProject,
}: {
  client: AyanamiClient;
  notify: Notify;
  onProject: (code: string) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const [selectedBackup, setSelectedBackup] = useState<string | null>(null);
  const dialogs = useDialogs();
  const i18n = useI18n();
  const t = i18n.t.data.deletedRecovery;
  const queryClient = useQueryClient();
  const backups = useQuery({
    queryKey: ["backups", "deleted-project-recovery"],
    queryFn: () => client.backups.list(),
    enabled: expanded,
  });
  const catalog = useQuery({
    queryKey: ["backups", selectedBackup, "deleted-projects"],
    queryFn: () => client.backups.deletedProjects(selectedBackup!),
    enabled: expanded && Boolean(selectedBackup),
  });
  const restore = useMutation({
    mutationFn: ({
      backupId,
      projectId,
      code,
    }: {
      backupId: string;
      projectId: string;
      code: string;
    }) => client.backups.importDeletedProject(backupId, projectId, code),
    onSuccess: async (result) => {
      await queryClient.invalidateQueries();
      const code = String(result.code);
      notify(t.imported(code));
      onProject(code);
    },
  });
  const recover = async (item: {
    id: string;
    code: string;
    name: string;
    codeTaken: boolean;
    suggestedCode: string | null;
    importedAs: string | null;
  }) => {
    if (!selectedBackup) return;
    let code = item.code;
    if (item.codeTaken) {
      const entered = await dialogs.prompt({
        title: t.prompt.title(item.name),
        label: t.prompt.label(item.code),
        placeholder: item.suggestedCode ?? "",
        maxLength: 12,
        confirmLabel: t.prompt.confirm,
      });
      if (!entered) return;
      code = entered;
    }
    const confirmed = await dialogs.confirm({
      title: t.confirm.title,
      message: t.confirm.message(item.name, code),
      confirmLabel: t.confirm.confirm,
    });
    if (confirmed) restore.mutate({ backupId: selectedBackup, projectId: item.id, code });
  };
  return (
    <section
      className={`atm-panel atm-engineering atm-deleted-backup-recovery${expanded ? "" : " is-collapsed"}`}
      aria-label={t.aria}
    >
      <div className="atm-panel-head">
        <button
          type="button"
          className="atm-engineering-toggle"
          aria-expanded={expanded}
          aria-controls="deleted-backup-recovery-content"
          onClick={() => setExpanded((value) => !value)}
        >
          <CaretDown size={17} aria-hidden="true" />
          <span>
            <strong>{t.title}</strong>
            <small>{t.hint}</small>
          </span>
        </button>
      </div>
      <div id="deleted-backup-recovery-content" hidden={!expanded} className="atm-panel-body">
        {backups.isLoading ? <LoadingRows count={2} /> : null}
        {backups.error ? <ErrorState error={backups.error} /> : null}
        {backups.data?.length === 0 ? <p className="atm-row-sub">{t.noBackups}</p> : null}
        <div className="atm-deleted-backup-list">
          {backups.data?.map((backup) => (
            <button
              type="button"
              className={`atm-button${selectedBackup === backup.id ? " is-selected" : ""}`}
              aria-pressed={selectedBackup === backup.id}
              key={String(backup.id)}
              onClick={() => setSelectedBackup(String(backup.id))}
            >
              {backupKindLabel(backup.reason ?? backup.kind, i18n)} ·{" "}
              {formatTime(String(backup.createdAt), i18n)}
            </button>
          ))}
        </div>
        {catalog.isLoading ? <LoadingRows count={2} /> : null}
        {catalog.error ? <ErrorState error={catalog.error} /> : null}
        {catalog.data && catalog.data.projects.length === 0 ? (
          <p className="atm-row-sub">{t.noProjects}</p>
        ) : null}
        {catalog.data?.projects.map((item) => (
          <div className="atm-row atm-deleted-backup-project" key={item.id}>
            <div>
              <strong>{item.name}</strong>
              <div className="atm-row-sub">
                {item.code}
                {item.importedAs
                  ? t.importedAs(item.importedAs)
                  : item.codeTaken
                    ? t.codeTaken
                    : ""}
              </div>
            </div>
            <button
              type="button"
              className="atm-button"
              disabled={restore.isPending}
              onClick={() => void recover(item)}
            >
              {t.apply}
            </button>
          </div>
        ))}
        <MutationErrorAlert error={restore.error} />
      </div>
    </section>
  );
}
