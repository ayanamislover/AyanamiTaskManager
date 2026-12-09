import { useCallback, useEffect, useRef, useState } from "react";
import { CaretDownIcon as CaretDown } from "@phosphor-icons/react/dist/icons/CaretDown";
import type { McpBridgeObservation } from "./contracts.js";
import { useI18n } from "./i18n/index.js";

export type { McpBridgeObservation } from "./contracts.js";

const REFRESH_INTERVAL_MS = 30_000;
const MIB = 1024 * 1024;

function mib(bytes: number): string {
  return `${(bytes / MIB).toFixed(2)} MiB`;
}

/** 时间缺省按当前语言的完整日期时间（24 小时制，`i18n/format.ts`）。 */
export function McpBridgeObservationView({
  observation,
  formatDate,
}: {
  observation: McpBridgeObservation;
  formatDate?: (value: string) => string;
}) {
  const i18n = useI18n();
  const t = i18n.t.agents.bridge;
  const date = formatDate ?? i18n.format.dateTime;
  const clientCount = new Set(
    observation.bridges.map((bridge) => `${bridge.ownerName}:${bridge.ownerPid ?? "unknown"}`),
  ).size;
  return (
    <div className="atm-mcp-bridge-body">
      <div className="atm-engineering-kpis atm-mcp-bridge-kpis">
        <div>
          <span>{t.connections}</span>
          <strong>{t.connectionCount(observation.bridges.length)}</strong>
        </div>
        <div>
          <span>{t.clientProcesses}</span>
          <strong>{t.clientProcessCount(clientCount)}</strong>
        </div>
        <div>
          <span>{t.totalPrivateBytes}</span>
          <strong>{mib(observation.totalPrivateBytes)}</strong>
        </div>
      </div>
      <p className="atm-mcp-bridge-note">{t.note}</p>
      {observation.bridges.length === 0 ? (
        <div className="atm-mcp-bridge-empty">{t.empty}</div>
      ) : (
        <div className="atm-mcp-bridge-list" role="list" aria-label={t.listAria}>
          <div className="atm-mcp-bridge-row atm-mcp-bridge-header" aria-hidden="true">
            <span>{t.columns.client}</span>
            <span>{t.columns.pid}</span>
            <span>{t.columns.startedAt}</span>
            <span>{t.columns.privateBytes}</span>
          </div>
          {observation.bridges.map((bridge) => (
            <div className="atm-mcp-bridge-row" role="listitem" key={bridge.pid}>
              <div>
                <strong>{bridge.ownerName}</strong>
                <span>
                  {bridge.ownerPid === null ? t.parentUnreadable : t.ownerPid(bridge.ownerPid)}
                </span>
              </div>
              <span className="atm-key">{t.bridgePid(bridge.pid)}</span>
              <span>{date(bridge.startedAt)}</span>
              <strong>{mib(bridge.privateBytes)}</strong>
            </div>
          ))}
        </div>
      )}
      <div className="atm-mcp-bridge-sampled">{t.sampledAt(date(observation.sampledAt))}</div>
    </div>
  );
}

export function McpBridgePanel({
  load,
  formatDate,
}: {
  load: () => Promise<McpBridgeObservation>;
  formatDate?: (value: string) => string;
}) {
  const i18n = useI18n();
  const t = i18n.t.agents.bridge;
  const [collapsed, setCollapsed] = useState(true);
  const [observation, setObservation] = useState<McpBridgeObservation | null>(null);
  const [pending, setPending] = useState(false);
  // 存原始错误，渲染时按当前语言出文字（ADR-018 第 1 节：状态里存描述，不存译好的字符串）。
  const [error, setError] = useState<{ cause: unknown } | null>(null);
  const inFlight = useRef<Promise<void> | null>(null);
  const inFlightMarker = useRef<symbol | null>(null);
  const refresh = useCallback(() => {
    if (inFlight.current) return inFlight.current;
    const marker = Symbol("mcp-bridge-refresh");
    const current = (async () => {
      setPending(true);
      setError(null);
      try {
        setObservation(await load());
      } catch (reason) {
        setError({ cause: reason });
      } finally {
        setPending(false);
        if (inFlightMarker.current === marker) {
          inFlight.current = null;
          inFlightMarker.current = null;
        }
      }
    })();
    inFlightMarker.current = marker;
    inFlight.current = current;
    return current;
  }, [load]);

  useEffect(() => {
    if (collapsed) return;
    void refresh();
    const timer = window.setInterval(() => void refresh(), REFRESH_INTERVAL_MS);
    return () => window.clearInterval(timer);
  }, [collapsed, refresh]);

  return (
    <section
      className={`atm-panel atm-engineering atm-mcp-bridges${collapsed ? " is-collapsed" : ""}`}
      aria-label={t.aria}
    >
      <div className="atm-panel-head">
        <button
          type="button"
          className="atm-engineering-toggle"
          aria-label={collapsed ? t.expandAria : t.collapseAria}
          aria-expanded={!collapsed}
          aria-controls="mcp-bridge-observation-content"
          onClick={() => setCollapsed((value) => !value)}
        >
          <CaretDown size={17} aria-hidden="true" />
          <span>
            <strong>{t.title}</strong>
            <small>{t.subtitle}</small>
          </span>
        </button>
        {!collapsed ? (
          <button className="atm-button" disabled={pending} onClick={() => void refresh()}>
            {pending ? t.observing : t.refresh}
          </button>
        ) : null}
      </div>
      <div id="mcp-bridge-observation-content" hidden={collapsed}>
        {error ? (
          <div className="atm-panel-body">
            <div className="atm-inline-error" role="alert">
              {t.loadFailed(i18n.errorText(error.cause))}
            </div>
          </div>
        ) : observation ? (
          <McpBridgeObservationView
            observation={observation}
            {...(formatDate === undefined ? {} : { formatDate })}
          />
        ) : (
          <div className="atm-panel-body" aria-live="polite">
            {pending ? t.loading : t.idle}
          </div>
        )}
      </div>
    </section>
  );
}
