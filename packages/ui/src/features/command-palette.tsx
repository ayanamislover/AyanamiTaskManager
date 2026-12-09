import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowRightIcon as ArrowRight } from "@phosphor-icons/react/dist/icons/ArrowRight";
import type { AyanamiClient } from "@ayanami-task/client";
import { Empty, ErrorState, LoadingRows } from "../components/async-state.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { useT } from "../i18n/index.js";

export function CommandPalette({
  client,
  close,
  onProject,
  onTask,
}: {
  client: AyanamiClient;
  close: () => void;
  onProject: (code: string) => void;
  onTask: (project: string, key: string) => void;
}) {
  const all = useT();
  const t = all.shell.palette;
  const dialogRef = useDialogAccessibility(close);
  const [query, setQuery] = useState("");
  const result = useQuery({
    queryKey: ["search", query],
    queryFn: () => client.search(query),
    enabled: query.trim().length > 0,
  });
  // 搜索页是 camelCase（protocol 的 SearchHit）；2.0 这里读成了 entity_key，点开任务永远走不到。
  const hits = result.data?.hits ?? [];
  return (
    <div
      className="atm-modal-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <section
        ref={dialogRef}
        className="atm-modal atm-command"
        role="dialog"
        aria-modal="true"
        aria-label={t.aria}
        tabIndex={-1}
      >
        <input
          data-dialog-autofocus
          aria-label={t.aria}
          placeholder={t.placeholder}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
        {query && result.isLoading ? (
          <LoadingRows count={3} />
        ) : query && result.error ? (
          <ErrorState error={result.error} />
        ) : query && hits.length === 0 ? (
          <Empty title={t.emptyTitle} text={t.emptyText} />
        ) : (
          <div className="atm-command-results">
            {hits.map((hit, index) => (
              <button
                className="atm-row"
                key={`${hit.entityKey}:${index}`}
                onClick={() => {
                  if (hit.entityType === "WORK_ITEM" && hit.project)
                    onTask(hit.project, hit.entityKey);
                  else if (hit.project) onProject(hit.project);
                  close();
                }}
              >
                <div>
                  <div className="atm-row-title">{hit.title}</div>
                  <div className="atm-row-sub">
                    {hit.entityKey} · {hit.project ?? all.common.quickTask}
                  </div>
                </div>
                <ArrowRight size={16} />
              </button>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
