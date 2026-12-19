import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient } from "@ayanami-task/client";
import { useDialogs } from "../components/atm-dialogs.js";
import { Empty, ErrorState, LoadingRows, MutationErrorAlert } from "../components/async-state.js";
import type { Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { backupKindLabel, formatTime } from "../presentation.js";

export function KnowledgeBackupPanel({
  client,
  notify,
}: {
  client: AyanamiClient;
  notify: Notify;
}) {
  const queryClient = useQueryClient();
  const dialogs = useDialogs();
  const i18n = useI18n();
  const t = i18n.t.data.knowledgeBackup;
  const shared = i18n.t.data.backup;
  const [visibleLimit, setVisibleLimit] = useState(8);
  const backups = useQuery({
    queryKey: ["backups", "knowledge"],
    queryFn: () => client.backups.list(),
  });
  const create = useMutation({
    mutationFn: () => client.backups.createKnowledge(),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: ["backups", "knowledge"] });
      notify(t.created);
    },
  });
  const restore = useMutation({
    // 只恢复知识库：3.0 的备份是整库的，要指明范围（2.0 忽略这个请求体）。
    mutationFn: (id: string) => client.backups.restore(id, { scope: "KNOWLEDGE" }),
    onSuccess: async () => {
      await queryClient.invalidateQueries();
      notify(t.restored);
    },
  });
  // 2.0 的知识库备份是 KNOWLEDGE；3.0 的备份是整库的（STORE），知识库在里面，按知识库范围恢复（peer W5 r2）。
  const knowledgeBackups = (backups.data ?? []).filter(
    (backup) => backup.scope === "KNOWLEDGE" || backup.scope === "STORE",
  );
  return (
    <section className="atm-panel" data-testid="knowledge-backup-panel">
      <MutationErrorAlert errors={[create.error, restore.error]} />
      {/* 说明放在标题与按钮那一行下面、占满卡片宽度，不和按钮抢宽度（英文说明更长，挤在按钮左边会折成五行小字）。 */}
      <div className="atm-panel-head atm-panel-head-hinted">
        <h2>{t.title}</h2>
        <button
          className="atm-button primary"
          type="button"
          disabled={create.isPending}
          onClick={() => create.mutate()}
        >
          {create.isPending ? t.creating : shared.create}
        </button>
        <div className="atm-row-sub atm-panel-hint">{t.hint}</div>
      </div>
      {backups.isLoading ? (
        <LoadingRows count={2} />
      ) : backups.error ? (
        <div className="atm-panel-body">
          <ErrorState error={backups.error} />
        </div>
      ) : knowledgeBackups.length ? (
        <>
          <div className="atm-list">
            {knowledgeBackups.slice(0, visibleLimit).map((backup) => (
              <div className="atm-row" key={String(backup.id)}>
                <div>
                  <div className="atm-row-title">
                    {shared.rowTitle(
                      backup.scope === "STORE",
                      backupKindLabel(backup.reason ?? backup.kind, i18n),
                      (Number(backup.sizeBytes ?? 0) / 1024).toFixed(1),
                    )}
                  </div>
                  <div className="atm-row-sub">
                    {formatTime(String(backup.createdAt ?? ""), i18n)} ·{" "}
                    {backup.verifiedAt ? shared.verified : shared.unverified}
                  </div>
                </div>
                <button
                  className="atm-button danger"
                  type="button"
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
          {knowledgeBackups.length > visibleLimit ? (
            <div className="atm-panel-body">
              <button
                className="atm-button"
                type="button"
                onClick={() =>
                  setVisibleLimit((limit) => Math.min(limit + 8, knowledgeBackups.length))
                }
              >
                {visibleLimit + 8 >= knowledgeBackups.length ? t.showAll : t.loadMore}
              </button>
            </div>
          ) : null}
        </>
      ) : (
        <Empty title={t.emptyTitle} text={shared.emptyText} />
      )}
    </section>
  );
}
