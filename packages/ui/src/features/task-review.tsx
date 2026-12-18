import { useI18n } from "../i18n/index.js";

/** 任务 full 视图里的复核信息（ATM-T-1286）：被审任务是 `review`，REVIEW 任务是 `reviewRequest`。 */
type Dispatch = {
  state?: string;
  engine?: string;
  reason?: string;
  message?: string;
  fix?: string;
  verdict?: string;
  request?: string;
};

type ReviewSource = {
  review?: { rounds?: number; dispatch?: Dispatch } | null;
  reviewRequest?: {
    key?: string;
    round?: number;
    dispatch?: Dispatch;
    /** 真实的提交（不论是派单器代交的还是人工接手的）。 */
    /** `withFollowups`：带跟进的通过（提交列存成 APPROVED，完整结论在 VERIFICATION 记录里）。 */
    submission?: { verdict?: string; withFollowups?: boolean } | null;
  } | null;
};

const TONE: Record<string, string> = {
  QUEUED: "primary",
  RUNNING: "primary",
  SUCCEEDED: "success",
  FAILED: "danger",
};

/**
 * 抽屉里的「复核」一节：第几轮、这一轮派给评审方之后的进展。失败时给出原因与怎么办。
 * 两边都没有复核信息（没复核过、单轮也没派单）时什么都不画。
 */
export function TaskReviewSection({ task }: { task: ReviewSource }) {
  const i18n = useI18n();
  const t = i18n.t.reviewDispatch;
  const request = task.reviewRequest ?? null;
  const summary = task.review ?? null;
  // 已经提交了就以提交为准：人工接手、派单失败后又交上的，都不再显示派单的失败（peer R1-9）。派单器代交的用它
  // 记下的完整结论（提交列把 APPROVED_WITH_FOLLOWUPS 存成 APPROVED）；人工交的不挂评审方的名字（peer R2-4）。
  const submitted = request?.submission?.withFollowups
    ? "APPROVED_WITH_FOLLOWUPS"
    : (request?.submission?.verdict ?? null);
  const delivered = request?.dispatch?.state === "SUCCEEDED" ? request.dispatch : null;
  const dispatch: Dispatch | null = submitted
    ? (delivered ?? { state: "SUCCEEDED", verdict: submitted })
    : (request?.dispatch ?? summary?.dispatch ?? null);
  const round = request?.round ?? null;
  const done = !request && summary?.rounds ? summary.rounds : null;
  if (!dispatch && !round && !done) return null;
  const state = dispatch?.state ?? "";
  const label = (t.drawer.state as Record<string, string>)[state];
  const engine =
    dispatch?.engine && dispatch.engine in t.engines
      ? t.engines[dispatch.engine as keyof typeof t.engines]
      : null;
  return (
    <section className="atm-section atm-task-review" data-testid="task-review">
      <h3>{t.drawer.title}</h3>
      <div className="atm-task-review-line">
        {round ? <span className="atm-badge">{t.drawer.round(round)}</span> : null}
        {done ? <span className="atm-badge">{t.drawer.done(done)}</span> : null}
        {label ? (
          <span className={`atm-badge ${TONE[state] ?? ""}`} data-state={state}>
            {label}
          </span>
        ) : null}
        {engine ? <span className="atm-row-sub">{engine}</span> : null}
        {dispatch?.verdict ? <span className="atm-row-sub">{dispatch.verdict}</span> : null}
      </div>
      {state === "FAILED" && dispatch?.message ? (
        <div className="atm-inline-error" title={dispatch.reason}>
          {dispatch.message}
        </div>
      ) : null}
      {state === "FAILED" && dispatch?.fix ? (
        <div className="atm-row-sub atm-task-review-fix">{dispatch.fix}</div>
      ) : null}
    </section>
  );
}
