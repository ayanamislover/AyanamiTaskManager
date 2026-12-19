import { PageHead } from "../components/async-state.js";
import type { DataSourceState } from "../contracts.js";
import { useI18n } from "../i18n/index.js";

type LegacyData = Extract<DataSourceState, { state: "LEGACY_DATA" }>;

const releaseUrl = (version: string) =>
  `https://github.com/ayanamislover/AyanamiTaskManager/releases/tag/v${version}`;

/**
 * 只有 2.x 的数据（ATM-D-806）：这个版本不带转换，宿主不服务、不建空库、不动旧数据。
 * 用户先装宿主给的那个版本转换一次，再升级回来。
 */
export function LegacyDataPage({
  source,
  copy,
}: {
  source: LegacyData;
  copy: (text: string, label: string) => Promise<void>;
}) {
  const { t: all } = useI18n();
  const t = all.data.legacyData;
  const url = releaseUrl(source.version);
  return (
    <div className="atm-source-choice">
      <PageHead title={t.title} description={t.description} />
      <section className="atm-panel">
        <div className="atm-panel-head">
          <h2>{t.convert(source.version)}</h2>
        </div>
        <div className="atm-panel-body atm-source-choice-body">
          <ol className="atm-damaged-steps">
            <li>{t.stepInstall(source.version)}</li>
            <li>{t.stepOpen(source.version)}</li>
            <li>{t.stepUpgrade}</li>
          </ol>
          <code className="atm-damaged-command">{url}</code>
          <div className="atm-actions">
            <button
              className="atm-button primary"
              type="button"
              onClick={() => void copy(url, t.copyLabel)}
            >
              {t.copy}
            </button>
          </div>
          <dl className="atm-source-choice-detail">
            <dt>{all.common.reasonVerbatim}</dt>
            <dd>
              <code data-diagnostic="">{source.reason}</code>
            </dd>
            <dt>{t.dataDir}</dt>
            <dd>{source.dataDir}</dd>
          </dl>
        </div>
      </section>
    </div>
  );
}
