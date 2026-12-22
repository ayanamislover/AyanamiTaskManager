import { useEffect, useState, type KeyboardEvent } from "react";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { ArrowRightIcon as ArrowRight } from "@phosphor-icons/react/dist/icons/ArrowRight";
import type { AyanamiClient, RegisteredProject } from "@ayanami-task/client";
import { Empty, ErrorState, LoadingRows } from "../components/async-state.js";
import { useDialogAccessibility } from "../hooks/use-dialog-accessibility.js";
import { useT } from "../i18n/index.js";

/** 停止输入这么久才去查：不必每敲一个字母都查一遍。 */
const DEBOUNCE_MS = 120;
const MAX_PROJECTS = 5;

type Row = { id: string; title: string; sub: string; open: () => void };

/** 按名称或代码找项目：项目列表已经在手里，不用等服务端；代码或名称以它开头的排前面。 */
export function matchingProjects(
  projects: readonly RegisteredProject[],
  query: string,
): RegisteredProject[] {
  const wanted = query.trim().toLocaleLowerCase();
  if (!wanted) return [];
  const rank = (project: RegisteredProject) => {
    const texts = [project.code, project.name].map((text) => text.toLocaleLowerCase());
    if (texts.some((text) => text.startsWith(wanted))) return 0;
    return texts.some((text) => text.includes(wanted)) ? 1 : 2;
  };
  return projects
    .map((project) => ({ project, rank: rank(project) }))
    .filter((entry) => entry.rank < 2)
    .sort((left, right) => left.rank - right.rank)
    .slice(0, MAX_PROJECTS)
    .map((entry) => entry.project);
}

export function CommandPalette({
  client,
  projects,
  close,
  onProject,
  onTask,
  onRecord,
  onQuick,
}: {
  client: AyanamiClient;
  projects: readonly RegisteredProject[];
  close: () => void;
  onProject: (code: string) => void;
  onTask: (project: string, key: string) => void;
  onRecord: (project: string, key: string) => void;
  onQuick: () => void;
}) {
  const all = useT();
  const t = all.shell.palette;
  const dialogRef = useDialogAccessibility(close);
  const [query, setQuery] = useState("");
  const [term, setTerm] = useState("");
  const [active, setActive] = useState(0);
  // 回车时结果还没跟上输入：先记着，等结果到了再打开，不打开上一次查询的第一条。
  const [openWhenReady, setOpenWhenReady] = useState(false);
  const wanted = query.trim();
  useEffect(() => {
    const timer = window.setTimeout(() => setTerm(wanted), wanted ? DEBOUNCE_MS : 0);
    return () => window.clearTimeout(timer);
  }, [wanted]);
  const result = useQuery({
    queryKey: ["search", term],
    queryFn: () => client.search(term),
    enabled: term.length > 0,
    // 换关键词时留着上一次的结果，新的到了再换：不然每敲一下都闪一遍骨架、面板高度跟着跳。
    placeholderData: keepPreviousData,
  });
  // 眼前的命中是不是当前关键词的：不是就只能看，点它、Tab 过去按回车都不打开。
  const matching = term === wanted && !result.isPlaceholderData;
  const settled = matching && !result.isFetching;
  // 搜索页是 camelCase（protocol 的 SearchHit）；2.0 这里读成了 entity_key，点开任务永远走不到。
  const hits = wanted ? (result.data?.hits ?? []) : [];
  const projectRows: Row[] = matchingProjects(projects, wanted).map((project) => ({
    id: `project:${project.code}`,
    title: project.name,
    sub: `${t.project} · ${project.code}`,
    open: () => onProject(project.code),
  }));
  const rows: Row[] = [
    ...projectRows,
    ...hits.map((hit, index) => ({
      id: `${hit.entityKey}:${index}`,
      title: hit.title,
      sub: `${hit.entityKey} · ${hit.project ?? all.common.quickTask}`,
      open: () => {
        if (!hit.project) onQuick();
        else if (hit.entityType === "WORK_ITEM") onTask(hit.project, hit.entityKey);
        else if (hit.entityType === "RECORD") onRecord(hit.project, hit.entityKey);
        else onProject(hit.project);
      },
    })),
  ];
  const current = Math.max(0, Math.min(active, rows.length - 1));
  const choose = (row: Row | undefined) => {
    if (!row) return;
    row.open();
    close();
  };
  useEffect(() => {
    if (!openWhenReady || !settled) return;
    setOpenWhenReady(false);
    choose(rows[current]);
  });
  const onKeyDown = (event: KeyboardEvent) => {
    // 输入法选字时的回车、方向键归输入法。
    if (event.nativeEvent.isComposing) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (rows.length)
        setActive((current + (event.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length);
    } else if (event.key === "Enter" && wanted) {
      event.preventDefault();
      if (settled || current < projectRows.length) choose(rows[current]);
      else setOpenWhenReady(true);
    }
  };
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
          role="combobox"
          aria-label={t.aria}
          aria-expanded={rows.length > 0}
          aria-controls="atm-command-results"
          {...(rows.length ? { "aria-activedescendant": `atm-command-${current}` } : {})}
          placeholder={t.placeholder}
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setActive(0);
            setOpenWhenReady(false);
          }}
          onKeyDown={onKeyDown}
        />
        {!wanted ? null : rows.length ? (
          <div className="atm-command-results" id="atm-command-results" role="listbox">
            {rows.map((row, index) => (
              <button
                className="atm-row"
                id={`atm-command-${index}`}
                key={row.id}
                role="option"
                aria-selected={index === current}
                ref={(element) => {
                  if (element && index === current) element.scrollIntoView?.({ block: "nearest" });
                }}
                onMouseMove={() => setActive(index)}
                onClick={() => {
                  if (matching || index < projectRows.length) choose(row);
                }}
              >
                <div>
                  <div className="atm-row-title">{row.title}</div>
                  <div className="atm-row-sub">{row.sub}</div>
                </div>
                <ArrowRight size={16} />
              </button>
            ))}
          </div>
        ) : result.error ? (
          <ErrorState error={result.error} />
        ) : result.data === undefined ? (
          <LoadingRows count={3} />
        ) : (
          <Empty title={t.emptyTitle} text={t.emptyText} />
        )}
      </section>
    </div>
  );
}
