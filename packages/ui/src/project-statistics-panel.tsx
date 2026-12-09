import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CaretDownIcon as CaretDown } from "@phosphor-icons/react/dist/icons/CaretDown";
import type { AyanamiClient } from "@ayanami-task/client";
import { MutationErrorAlert, SectionLoadError } from "./components/async-state.js";
import { useI18n, type I18n } from "./i18n/index.js";

/**
 * 读不出项目指标时说什么（W8g，W2 peer r3 P2-02）。读（`metrics.read`）从不当场扫：
 * - `NO_SOURCE_PATH`：项目没有源码目录，刷新也没用；
 * - `NO_DATA`，或只有任务指标、还没有项目指标（`available` 为真而 `project` 为空）：还没统计过，去点「刷新统计」；
 * - 刷新时 git 失败（`METRICS_FAILED`）等：中文界面显示服务端给的说明；英文界面按状态取文字，
 *   服务端的原话作为诊断原样附在下面（ADR-018 第 4 节）。
 */
export function engineeringUnavailable(
  data: {
    available?: boolean;
    reason?: string | null;
    message?: string | null;
    project?: unknown;
  },
  i18n: I18n,
): { title: string; detail: string; diagnostic: string | null } {
  const say = i18n.t.project.metrics.unavailable;
  if (data.reason === "NO_SOURCE_PATH")
    return { title: say.title, detail: say.noSource, diagnostic: null };
  if (data.reason === "NO_DATA" || (data.available && !data.project))
    return { title: say.noDataTitle, detail: say.noData, diagnostic: null };
  if (i18n.lang === "zh-CN")
    return { title: say.title, detail: data.message ?? say.notGit, diagnostic: null };
  return { title: say.title, detail: say.notGit, diagnostic: data.message ?? null };
}

export function EngineeringMetricsPanel({
  client,
  projectCode,
  formatCapturedAt,
}: {
  client: AyanamiClient;
  projectCode: string;
  formatCapturedAt: (value?: string | null) => string;
}) {
  const queryClient = useQueryClient();
  const i18n = useI18n();
  const m = i18n.t.project.metrics;
  const count = (value: unknown) => i18n.format.number(Number(value));
  const [collapsed, setCollapsed] = useState(true);
  const engineering = useQuery({
    queryKey: ["engineering-metrics", projectCode],
    queryFn: () => client.projects.engineeringMetrics(projectCode),
    enabled: !collapsed,
  });
  const refresh = useMutation({
    mutationFn: () => client.projects.engineeringMetrics(projectCode, undefined, true),
    onSuccess: (value) => queryClient.setQueryData(["engineering-metrics", projectCode], value),
  });

  return (
    <section
      className={`atm-panel atm-engineering${collapsed ? " is-collapsed" : ""}`}
      aria-label={m.aria}
    >
      <div className="atm-panel-head">
        <button
          type="button"
          className="atm-engineering-toggle"
          aria-label={m.toggle(collapsed)}
          aria-expanded={!collapsed}
          aria-controls="engineering-metrics-content"
          onClick={() => setCollapsed((value) => !value)}
        >
          <CaretDown size={17} aria-hidden="true" />
          <span>
            <strong>{m.title}</strong>
            <small>{m.subtitle}</small>
          </span>
        </button>
        {!collapsed ? (
          <button
            className="atm-button"
            disabled={refresh.isPending}
            onClick={() => refresh.mutate()}
          >
            {refresh.isPending ? m.refreshing : m.refresh}
          </button>
        ) : null}
      </div>
      <div id="engineering-metrics-content" hidden={collapsed}>
        <MutationErrorAlert error={refresh.error} />
        {engineering.isLoading ? (
          <div className="atm-panel-body" style={{ display: "grid", gap: 9 }}>
            {Array.from({ length: 2 }, (_, index) => (
              <div className="atm-skeleton" key={index} />
            ))}
          </div>
        ) : engineering.isError ? (
          <div className="atm-panel-body">
            <SectionLoadError message={m.loadFailed} onRetry={() => void engineering.refetch()} />
          </div>
        ) : engineering.data?.available && engineering.data.project ? (
          <div className="atm-engineering-body">
            <div className="atm-engineering-kpis">
              <div>
                <span>{m.sourceLoc}</span>
                <strong>{count(engineering.data.project.sourceLoc)}</strong>
              </div>
              <div>
                <span>{m.testLoc}</span>
                <strong>{count(engineering.data.project.testLoc)}</strong>
              </div>
              <div>
                <span>{m.files}</span>
                <strong>{count(engineering.data.project.fileCount)}</strong>
              </div>
              <div>
                <span>{m.dependencies}</span>
                <strong>{count(engineering.data.project.dependencyCount)}</strong>
              </div>
              <div>
                <span>{m.netLoc7d}</span>
                <strong>{count(engineering.data.project.netLoc7d)}</strong>
              </div>
              <div>
                <span>{m.netLoc30d}</span>
                <strong>{count(engineering.data.project.netLoc30d)}</strong>
              </div>
            </div>
            {Math.abs(Number(engineering.data.project.netLoc7d)) > 5_000 ? (
              <div className="atm-inline-warning">{m.largeChange}</div>
            ) : null}
            <div className="atm-form-grid">
              <div>
                <h3>{m.largestFiles}</h3>
                {(engineering.data.project.largestFiles as any[]).map((item) => (
                  <div className="atm-metric-file" key={item.path}>
                    <span>{item.path}</span>
                    <strong>{m.loc(String(item.loc))}</strong>
                  </div>
                ))}
              </div>
              <div>
                <h3>{m.highChurn}</h3>
                {(engineering.data.project.highChurnFiles as any[]).map((item) => (
                  <div className="atm-metric-file" key={item.path}>
                    <span>{item.path}</span>
                    <strong>{item.churn}</strong>
                  </div>
                ))}
              </div>
            </div>
            <div className="atm-row-sub">
              {m.head(
                String(engineering.data.project.head).slice(0, 10),
                formatCapturedAt(engineering.data.project.capturedAt),
              )}
            </div>
          </div>
        ) : engineering.data ? (
          <UnavailableNote note={engineeringUnavailable(engineering.data, i18n)} />
        ) : null}
      </div>
    </section>
  );
}

function UnavailableNote({ note }: { note: ReturnType<typeof engineeringUnavailable> }) {
  return (
    <div className="atm-panel-body">
      <div className="atm-row-title">{note.title}</div>
      <div className="atm-row-sub">{note.detail}</div>
      {note.diagnostic ? (
        <code className="atm-row-sub" data-diagnostic="">
          {note.diagnostic}
        </code>
      ) : null}
    </div>
  );
}
