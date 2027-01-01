import { Fragment } from "react";
import type { AgentIntegrationAction, AgentIntegrationReport } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import {
  AgentIntegrationBadge,
  agentClientLabel,
  agentIntegrationErrorMessage,
  integrationState,
} from "../presentation.js";

/** 设置页「Agent 接入」里的一张客户端卡片：MCP、规则、Skill 各自的状态，和一组操作。 */
export function AgentIntegrationCard({
  report,
  pending,
  onAction,
}: {
  report: AgentIntegrationReport;
  pending: boolean;
  onAction(action: AgentIntegrationAction): void;
}) {
  const i18n = useI18n();
  const t = i18n.t.agents.integration;
  const overall = integrationState(report);
  const primaryAction: AgentIntegrationAction =
    overall === "MODIFIED" ? "REPAIR" : overall === "NEEDS_UPDATE" ? "UPDATE" : "INSTALL";
  const primaryLabel =
    primaryAction === "REPAIR" ? t.repair : primaryAction === "UPDATE" ? t.update : t.install;
  // Claude Code 缺 CLI、Kimi Code 与 Grok Build 没装（~/.kimi-code、~/.grok 不存在）都算「本体不在」。
  const cliUnavailable = !report.cliAvailable;
  const installNeedsCli = cliUnavailable && !report.mcpInstalled;
  return (
    <article className="atm-integration-card">
      <header>
        <strong>{agentClientLabel(report.client)}</strong>
        <AgentIntegrationBadge state={overall} />
      </header>
      <div className="atm-integration-checks">
        <span>{t.mcp}</span>
        <AgentIntegrationBadge state={report.mcpInstalled ? "INSTALLED" : "NOT_INSTALLED"} />
        {report.sharesRuleAndSkillsWith ? (
          <>
            <span>{t.ruleAndSkills}</span>
            <span className="atm-row-sub">
              {t.sharedWith(agentClientLabel(report.sharesRuleAndSkillsWith))}
            </span>
          </>
        ) : (
          <>
            <span>{t.globalRule}</span>
            <AgentIntegrationBadge state={report.rule.state} />
            {report.skills.skills.map((skill) => (
              <Fragment key={skill.name}>
                <span>{skill.name}</span>
                <AgentIntegrationBadge state={skill.state} />
              </Fragment>
            ))}
          </>
        )}
        {cliUnavailable ? (
          <>
            <span>{report.client === "CLAUDE_CODE" ? t.cli : t.client}</span>
            <span className="atm-row-sub">
              {report.client === "CLAUDE_CODE"
                ? t.cliMissing
                : t.clientMissing(agentClientLabel(report.client))}
            </span>
          </>
        ) : null}
      </div>
      {report.repairError ? (
        <div className="atm-inline-error" role="alert">
          {t.repairFailed(agentIntegrationErrorMessage(report.repairError, i18n) ?? "")}
        </div>
      ) : null}
      <div className="atm-actions">
        <button className="atm-button" disabled={pending} onClick={() => onAction("PREVIEW")}>
          {t.preview}
        </button>
        {overall !== "INSTALLED" ? (
          <button
            className="atm-button primary"
            disabled={pending || installNeedsCli}
            onClick={() => onAction(primaryAction)}
          >
            {primaryLabel}
          </button>
        ) : null}
        {overall !== "NOT_INSTALLED" ? (
          <button
            className="atm-button danger"
            disabled={pending || cliUnavailable}
            onClick={() => onAction("UNINSTALL")}
          >
            {t.uninstall}
          </button>
        ) : null}
      </div>
    </article>
  );
}
