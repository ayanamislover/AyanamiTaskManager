import { Empty, ErrorState, LoadingRows, PageHead } from "../components/async-state.js";
import type { DamagedBackup, DataSourceState } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { isMac } from "../hooks/platform.js";
import { backupKindLabel, formatTime } from "../presentation.js";

type Damaged = Extract<DataSourceState, { state: "DAMAGED" }>;

/** 恢复命令里的目录名与参数：命令行写法，原样显示。 */
const QUARANTINE_DIR = "quarantine";
const LIST_FLAG = "--list";
const FROM_FLAG = "--from";

/**
 * 恢复命令能用的整库备份（W8h）。宿主在后台逐份核对，核对完才有列表；`recover --offline` 默认用第一份可用的，
 * 这里把它标出来，命令里要输入的 ID 和这里显示的一致。
 */
function BackupList({ source }: { source: Damaged }) {
  const i18n = useI18n();
  const t = i18n.t.data.damaged;
  if (source.backupsError) {
    // 原因是存储层的原话（诊断文本）：主句来自目录，原话不翻译（ADR-018 第 4 节）。
    return (
      <div className="atm-panel-body">
        <ErrorState message={t.listFailed(source.backupsError)} />
      </div>
    );
  }
  if (!source.backups) return <LoadingRows count={2} />;
  if (!source.backups.length) {
    return <Empty title={t.noBackupsTitle} text={t.noBackupsText} />;
  }
  const chosen = source.backups.find((backup) => backup.status === "USABLE");
  return (
    <div className="atm-list atm-damaged-backups">
      {source.backups.map((backup: DamagedBackup) => (
        <div className="atm-row" key={backup.id}>
          <div>
            <div className="atm-row-title">
              {backupKindLabel(backup.kind, i18n)} · {formatTime(backup.createdAt, i18n)}
            </div>
            <div className="atm-row-sub">
              {t.id} <code>{backup.id}</code>
              {backup.problem ? (
                <>
                  {" · "}
                  <code data-diagnostic="">{backup.problem}</code>
                </>
              ) : null}
            </div>
          </div>
          {backup.status === "USABLE" ? (
            <span className="atm-badge success">{backup === chosen ? t.chosen : t.usable}</span>
          ) : (
            <span className="atm-badge danger">{t.unusable}</span>
          )}
        </div>
      ))}
    </div>
  );
}

/**
 * 已发布的库读不出（W8f-3）：宿主不服务、不动任何文件，等用户退出 ATM 后运行 `atm recover --offline`
 * 从这一代的备份恢复。恢复要独占准入，ATM 开着时会被拒绝，所以第一步是退出。
 */
export function DamagedDatabasePage({
  source,
  copy,
}: {
  source: Damaged;
  copy: (text: string, label: string) => Promise<void>;
}) {
  const { t: all } = useI18n();
  const t = all.data.damaged;
  const mac = isMac();
  return (
    <div className="atm-source-choice">
      <PageHead title={t.title} description={t.description} />
      <section className="atm-panel">
        <div className="atm-panel-head">
          <h2>{t.restore}</h2>
        </div>
        <div className="atm-panel-body atm-source-choice-body">
          <ol className="atm-damaged-steps">
            <li>{mac ? t.stepQuitMac : t.stepQuit}</li>
            <li>
              {mac ? t.stepRun.beforeMac : t.stepRun.before}
              <code>{QUARANTINE_DIR}</code>
              {t.stepRun.after}
            </li>
            <li>{t.stepReopen}</li>
          </ol>
          <code className="atm-damaged-command">{source.command}</code>
          <div className="atm-actions">
            <button
              className="atm-button primary"
              type="button"
              onClick={() => void copy(source.command, t.copyLabel)}
            >
              {t.copy}
            </button>
          </div>
          <p className="atm-muted atm-damaged-hint">
            {t.hint.before}
            <code>{LIST_FLAG}</code>
            {t.hint.middle}
            <code>{FROM_FLAG}</code>
            {t.hint.after}
          </p>
          <dl className="atm-source-choice-detail">
            <dt>{all.common.reasonVerbatim}</dt>
            <dd>
              <code data-diagnostic="">{source.reason}</code>
            </dd>
            <dt>{t.dataDir}</dt>
            <dd>{source.dataDir}</dd>
            <dt>{t.generation}</dt>
            <dd>{source.generation}</dd>
          </dl>
        </div>
      </section>
      <section className="atm-panel">
        <div className="atm-panel-head">
          <h2>{t.backups}</h2>
        </div>
        <BackupList source={source} />
      </section>
    </div>
  );
}
