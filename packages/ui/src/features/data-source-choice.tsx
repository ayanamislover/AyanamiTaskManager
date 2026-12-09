import { useState } from "react";
import { CheckCircleIcon as CheckCircle } from "@phosphor-icons/react/dist/icons/CheckCircle";
import { useDialogs } from "../components/atm-dialogs.js";
import { LoadingRows, MutationErrorAlert, PageHead } from "../components/async-state.js";
import { moveRovingFocus } from "../components/keyboard-interactions.js";
import type { DataSourceChoice, DataSourceConflictCause, DataSourceState } from "../contracts.js";
import { useI18n, type Catalog } from "../i18n/index.js";

/**
 * 数据源冲突（07 §7）：3.0 判断不了该用哪一边的数据，等用户在这里二选一。
 * 选择只经桌面桥交给宿主（只认 User）；做决定之前服务不读写任何项目数据，Agent 也连不上。
 * 原因（`cause`）是宿主给的码，叫法与说明在目录里；`reason` 与上一次失败的 `error` 是诊断原话，不翻译。
 */
const CHOICES: readonly DataSourceChoice[] = ["KEEP_V3", "RECONVERT"];

/** 某一边在这种原因下做不成：给出说明，选项不可选。 */
function unavailable(
  cause: DataSourceConflictCause,
  choice: DataSourceChoice,
  t: Catalog,
): string | null {
  if (choice === "KEEP_V3" && cause === "OTHER_SOURCE") return t.data.sourceChoice.keepBlocked;
  if (choice === "RECONVERT" && cause === "LEGACY_GONE")
    return t.data.sourceChoice.reconvertBlocked;
  return null;
}

export function DataSourceChoicePage({
  source,
  choose,
}: {
  source: DataSourceState;
  choose: (choice: DataSourceChoice) => Promise<void>;
}) {
  const dialogs = useDialogs();
  const { t } = useI18n();
  const texts = t.data.sourceChoice;
  const cause = source.state === "SOURCE_CONFLICT" ? source.cause : "RECORD";
  const usable = CHOICES.filter((choice) => !unavailable(cause, choice, t));
  const [selected, setSelected] = useState<DataSourceChoice | null>(
    usable.length === 1 ? usable[0]! : null,
  );
  const [failed, setFailed] = useState<unknown>(null);
  const [submitting, setSubmitting] = useState(false);

  if (source.state !== "SOURCE_CONFLICT") {
    return (
      <div className="atm-source-choice">
        <PageHead title={texts.starting} description={texts.startingHint} />
        <section className="atm-panel" aria-busy="true">
          <LoadingRows count={3} />
        </section>
      </div>
    );
  }

  const option = selected ? { choice: selected, ...texts.options[selected] } : null;
  // 按协议的原因类型核对目录覆盖：新增原因而目录没跟上时这里编译失败。
  const causes: Record<DataSourceConflictCause, string> = texts.causes;
  const submit = async () => {
    if (!option) return;
    const confirmed = await dialogs.confirm({
      title: texts.confirmTitle(option.label),
      message: option.confirm,
      confirmLabel: option.label,
      tone: "primary",
    });
    if (!confirmed) return;
    setFailed(null);
    setSubmitting(true);
    try {
      await choose(option.choice);
    } catch (error) {
      setFailed(error);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="atm-source-choice">
      <PageHead title={texts.title} description={texts.description(causes[cause])} />
      <section className="atm-panel">
        <div className="atm-panel-head">
          <h2>{texts.which}</h2>
        </div>
        <div className="atm-panel-body atm-source-choice-body">
          <div className="atm-notification-options" role="radiogroup" aria-label={texts.groupAria}>
            {CHOICES.map((choice, index) => {
              const candidate = { choice, ...texts.options[choice] };
              const blocked = unavailable(cause, choice, t);
              const checked = selected === candidate.choice;
              return (
                <button
                  className="atm-notification-option"
                  data-selected={checked ? "true" : "false"}
                  type="button"
                  role="radio"
                  aria-checked={checked}
                  disabled={Boolean(blocked) || submitting}
                  tabIndex={checked || (selected === null && index === 0) ? 0 : -1}
                  onClick={() => setSelected(candidate.choice)}
                  onKeyDown={(event) =>
                    moveRovingFocus(event, {
                      selector: '[role="radio"]:not(:disabled)',
                      index: usable.indexOf(candidate.choice),
                      count: usable.length,
                      vertical: true,
                      onMove: (next) => setSelected(usable[next]!),
                    })
                  }
                  key={candidate.choice}
                >
                  <span className="atm-notification-radio" aria-hidden="true">
                    {checked ? <CheckCircle size={17} weight="fill" /> : null}
                  </span>
                  <span>
                    <strong>{candidate.label}</strong>
                    <small>{blocked ?? candidate.description}</small>
                  </span>
                </button>
              );
            })}
          </div>
          {failed ? (
            <MutationErrorAlert error={failed} prefix={texts.previousFailedPrefix} />
          ) : source.error ? (
            // 宿主启动失败的原话没有码，是诊断文本（ADR-018 第 4 节）。
            <div className="atm-inline-error" role="alert">
              {texts.previousFailed(source.error)}
            </div>
          ) : null}
          <dl className="atm-source-choice-detail">
            <dt>{t.common.reasonVerbatim}</dt>
            <dd>
              <code data-diagnostic="">{source.reason}</code>
            </dd>
            {source.since ? (
              <>
                <dt>{texts.since}</dt>
                <dd>{source.since}</dd>
              </>
            ) : null}
          </dl>
          <div className="atm-actions">
            <button
              className="atm-button primary"
              type="button"
              disabled={!option || submitting}
              onClick={() => void submit()}
            >
              {submitting ? texts.submitting : option ? texts.continue(option.label) : texts.pick}
            </button>
          </div>
        </div>
      </section>
    </div>
  );
}
