import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AyanamiClient, ReviewDispatchView, ReviewEngine } from "@ayanami-task/client";
import { AtmSelect } from "../components/atm-select.js";
import { LoadingRows, MutationErrorAlert, SectionLoadError } from "../components/async-state.js";
import type { Notify } from "../contracts.js";
import { useI18n } from "../i18n/index.js";
import { featureAbsent, featureUnavailable, modelInput } from "./mobile-sync-support.js";

export const REVIEW_DISPATCH_QUERY_KEY = ["review-dispatch"] as const;

const ENGINES: readonly ReviewEngine[] = ["codex", "claude"];
const EFFORTS: Record<ReviewEngine, readonly string[]> = {
  codex: ["minimal", "low", "medium", "high", "xhigh"],
  claude: ["low", "medium", "high", "xhigh", "max"],
};
const TIMEOUTS = [15, 30, 60, 120, 240] as const;

/** 设置页「自动评审」（ATM-T-1286）：开关、评审方、时限、模型与推理强度。 */
export function ReviewDispatchPanel({ client, notify }: { client: AyanamiClient; notify: Notify }) {
  const config = useQuery({
    queryKey: REVIEW_DISPATCH_QUERY_KEY,
    queryFn: () => client.getReviewDispatch(),
  });
  const t = useI18n().t.reviewDispatch;
  if (featureAbsent(config.error)) return null;
  return (
    <section
      className="atm-panel atm-settings-review-dispatch"
      aria-labelledby="review-dispatch-title"
    >
      <div className="atm-panel-head">
        <h2 id="review-dispatch-title">{t.title}</h2>
      </div>
      <div className="atm-panel-body">
        {config.data ? (
          <ReviewDispatchSettings client={client} view={config.data} notify={notify} />
        ) : config.error && featureUnavailable(config.error) ? (
          <p className="atm-sync-note">{t.hostWithout}</p>
        ) : config.error && !config.isFetching ? (
          <SectionLoadError message={t.loadFailed} onRetry={() => void config.refetch()} />
        ) : (
          <LoadingRows count={2} />
        )}
      </div>
    </section>
  );
}

function ReviewDispatchSettings({
  client,
  view,
  notify,
}: {
  client: AyanamiClient;
  view: ReviewDispatchView;
  notify: Notify;
}) {
  const queryClient = useQueryClient();
  const i18n = useI18n();
  const t = i18n.t.reviewDispatch;
  const [engine, setEngine] = useState<ReviewEngine>(view.engine);
  const [timeoutMinutes, setTimeoutMinutes] = useState(String(view.timeoutMinutes));
  const [model, setModel] = useState(view.model ?? "");
  const [effort, setEffort] = useState(view.effort ?? "");
  const parsedModel = modelInput(model, i18n.t);
  const dirty =
    engine !== view.engine ||
    Number(timeoutMinutes) !== view.timeoutMinutes ||
    parsedModel.model !== view.model ||
    (effort || null) !== view.effort;
  const refresh = () => queryClient.invalidateQueries({ queryKey: REVIEW_DISPATCH_QUERY_KEY });
  const toggle = useMutation({
    mutationFn: () => client.updateReviewDispatch({ enabled: !view.enabled }),
    onSuccess: async () => {
      await refresh();
      notify(view.enabled ? t.turnedOff : t.turnedOn);
    },
  });
  const save = useMutation({
    mutationFn: () =>
      client.updateReviewDispatch({
        engine,
        timeoutMinutes: Number(timeoutMinutes),
        model: parsedModel.model,
        effort: effort || null,
      }),
    onSuccess: async () => {
      await refresh();
      notify(t.saved);
    },
  });
  // 换评审方时模型与推理强度回到它的默认：另一个评审方的取值对它没有意义。
  const pickEngine = (next: string) => {
    const value = next as ReviewEngine;
    if (value === engine) return;
    setEngine(value);
    setModel("");
    setEffort("");
  };
  const timeouts: number[] = TIMEOUTS.includes(view.timeoutMinutes as (typeof TIMEOUTS)[number])
    ? [...TIMEOUTS]
    : [...TIMEOUTS, view.timeoutMinutes].sort((a, b) => a - b);
  const engineName = t.engines[view.engine];
  return (
    <div className="atm-dispatch-layout">
      <div className="atm-dispatch-rows">
        <div className="atm-row">
          <div>
            <div className="atm-row-title">{t.toggle}</div>
            <div className="atm-row-sub">{t.toggleHint}</div>
          </div>
          <button
            className="atm-button"
            type="button"
            aria-pressed={view.enabled}
            disabled={toggle.isPending}
            onClick={() => toggle.mutate()}
          >
            {toggle.isPending
              ? t.toggling
              : view.enabled
                ? i18n.t.common.toggle.on
                : i18n.t.common.toggle.off}
          </button>
        </div>
        <div className="atm-row">
          <div>
            <div className="atm-row-title">{engineName}</div>
            {view.available ? null : (
              <div className="atm-row-sub">{t.notFoundDetail(engineName)}</div>
            )}
          </div>
          <span className={`atm-badge ${view.available ? "success" : "warning"}`}>
            {view.available ? t.found : t.notFound}
          </span>
        </div>
      </div>
      <div className="atm-form">
        <div className="atm-dispatch-fields">
          <div className="atm-field">
            <label htmlFor="review-dispatch-engine">{t.fields.engine}</label>
            <AtmSelect
              id="review-dispatch-engine"
              ariaLabel={t.fields.engine}
              value={engine}
              options={ENGINES.map((value) => ({ value, label: t.engines[value] }))}
              onChange={pickEngine}
            />
          </div>
          <div className="atm-field">
            <label htmlFor="review-dispatch-timeout">{t.fields.timeout}</label>
            <AtmSelect
              id="review-dispatch-timeout"
              ariaLabel={t.fields.timeout}
              value={timeoutMinutes}
              options={timeouts.map((m) => ({ value: String(m), label: t.minutes(m) }))}
              onChange={setTimeoutMinutes}
            />
          </div>
          <div className="atm-field">
            <label htmlFor="review-dispatch-model">{t.fields.model}</label>
            <input
              id="review-dispatch-model"
              autoComplete="off"
              spellCheck={false}
              placeholder={t.modelDefault[engine]}
              aria-invalid={parsedModel.problem ? true : undefined}
              value={model}
              onChange={(event) => setModel(event.target.value)}
            />
            {parsedModel.problem ? (
              <small className="atm-field-problem" role="alert">
                {parsedModel.problem}
              </small>
            ) : null}
          </div>
          <div className="atm-field">
            <label htmlFor="review-dispatch-effort">{t.fields.effort}</label>
            <AtmSelect
              id="review-dispatch-effort"
              ariaLabel={t.fields.effort}
              value={effort}
              options={[
                { value: "", label: t.effortDefault[engine] },
                ...EFFORTS[engine].map((value) => ({ value, label: value })),
              ]}
              onChange={setEffort}
            />
          </div>
        </div>
        <MutationErrorAlert errors={[toggle.error, save.error]} />
        <div className="atm-sync-form-actions">
          <button
            className="atm-button primary"
            type="button"
            disabled={!dirty || Boolean(parsedModel.problem) || save.isPending}
            onClick={() => save.mutate()}
          >
            {i18n.t.common.saveSettings}
          </button>
        </div>
      </div>
    </div>
  );
}
