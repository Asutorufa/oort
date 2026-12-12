import { useState, type ReactNode } from "react";
import type { ToolCall, ToolResult } from "../../../api/types";
import { CheckIcon, ChevronDown, PencilIcon, ShareIcon, Spinner, XIcon } from "../../../brand/Icons";
import { useT, type Key } from "../../../i18n";
import { parsePlan, parseReview, planMarkdown, type PlanReviewResult, type ProposedPlan, type ReviewedStep } from "../../../lib/plan";
import { Inline } from "../../../widgets/Inline";
import { Collapse } from "../../ui";
import { Markdown } from "../LazyMarkdown";
import { usePlanReview } from "./context";
import { CopyPlanButton } from "./PlanParts";
import { PlanReview } from "./PlanReview";
import { PlanStepRow } from "./PlanStepRow";

/** A `propose_plan` call (#201): under review, or what became of it. */
export function PlanCard({ call, result, streaming }: { call: ToolCall; result?: ToolResult; streaming?: boolean }) {
  const env = usePlanReview();
  const plan = parsePlan(call.arguments);
  const review = result ? parseReview(result.content) : null;
  // Arguments the tool refused: the model corrects them in its next call.
  if (result && !review) return null;
  if (review) return plan && <ReviewedPlan call={call} plan={plan} review={review} />;
  if (!streaming && plan && env?.pending.has(call.id)) return <PlanReview call={call} plan={plan} preview={env.pending.get(call.id)} env={env} />;
  return <DraftPlan plan={plan} />;
}

/** The plan while it is being written. */
function DraftPlan({ plan }: { plan: ProposedPlan | null }) {
  const t = useT();
  return (
    <section className="plan-card">
      <header className="plan-card-head">
        <Spinner size={13} />
        <span className="plan-card-title">{plan?.title || t("plan.writing")}</span>
      </header>
      {plan && plan.steps.length > 0 && (
        <ol className="plan-rows">
          {plan.steps.map((s, i) => (
            <PlanStepRow key={s.id} step={s} number={i + 1} skipped={false} onOpenFile={() => {}} />
          ))}
        </ol>
      )}
    </section>
  );
}

const OUTCOME: Record<PlanReviewResult["status"], Key> = {
  approved: "plan.status.approved",
  revision_requested: "plan.status.revision",
  cancelled: "plan.status.cancelled",
  handed_off: "plan.status.handedOff",
};

/** A plan after its review. The approved one shows its progress; the others stay folded. */
function ReviewedPlan({ call, plan, review }: { call: ToolCall; plan: ProposedPlan; review: PlanReviewResult }) {
  const t = useT();
  const env = usePlanReview();
  const approved = review.status === "approved";
  const current = approved && env?.approvedCall === call.id;
  const [open, setOpen] = useState(current);
  const shown = review.plan ?? plan;
  const reviewedSteps: ReviewedStep[] = shown.steps;
  const progress = new Map((current ? (env?.steps ?? []) : []).map((s) => [s.id, s.status]));
  const steps = reviewedSteps.map((s) => ({ step: s, skipped: s.status === "skipped", note: s.user_note, status: progress.get(s.id) }));
  const skipped = steps.filter((s) => s.skipped).length;
  const done = steps.filter((s) => s.status === "done").length;
  const active = steps.length - skipped;
  const finished = current && active > 0 && done >= active;

  const counts: ReactNode = approved
    ? [current ? t("plan.progress", { done, total: active }) : t("plan.steps", { count: active }), skipped > 0 && t("plan.skippedCount", { count: skipped })].filter(Boolean).join(" · ")
    : t("plan.steps", { count: steps.length });
  return (
    <section className={`plan-card reviewed ${review.status}`}>
      <header className="plan-card-head">
        <span className={`plan-state-icon ${approved ? "ok" : ""}`}>
          {approved ? <CheckIcon size={12} stroke={2.4} /> : review.status === "cancelled" ? <XIcon size={11} /> : review.status === "handed_off" ? <ShareIcon size={11} /> : <PencilIcon size={11} />}
        </span>
        <span className="plan-card-title">
          {t(OUTCOME[review.status])} · v{review.version}
          <span className="plan-card-name">{shown.title}</span>
        </span>
        <span className={`plan-pill-s mono ${finished ? "ok" : ""}`}>{counts}</span>
        <span className="spacer" />
        <CopyPlanButton text={() => planMarkdown(shown)} />
        <button type="button" className={`plan-fold ${open ? "open" : ""}`} aria-expanded={open} onClick={() => setOpen((o) => !o)}>
          <span>{t(open ? "plan.hideSteps" : "plan.showSteps")}</span>
          <ChevronDown size={13} />
        </button>
      </header>
      <Collapse open={open}>
        {review.user_note && (
          <div className="plan-overall">
            <b>{t("plan.yourNote")}</b> {review.user_note}
          </div>
        )}
        {!approved && shown.summary && (
          <div className="plan-summary">
            <Markdown text={shown.summary} />
          </div>
        )}
        {approved ? (
          <ol className="plan-progress">
            {steps.map(({ step, skipped, note, status }, i) => {
              const state = skipped || status === "skipped" ? "skipped" : (status ?? "pending");
              return (
                <li key={step.id} className={state} title={step.description || undefined}>
                  <span className="plan-progress-icon">{state === "done" ? <CheckIcon size={12} stroke={2.4} /> : state === "in_progress" ? <Spinner size={12} /> : <i />}</span>
                  <span className="plan-row-title">
                    {i + 1}. <Inline text={step.title} />
                  </span>
                  {note && (
                    <span className="plan-pill-s accent" title={note}>
                      {t("plan.noteApplied")}
                    </span>
                  )}
                  <span className="spacer" />
                  {(current || state === "skipped") && <span className="plan-progress-state mono">{t(`plan.step.${state}` as Key)}</span>}
                </li>
              );
            })}
          </ol>
        ) : (
          <ol className="plan-rows">
            {steps.map(({ step, skipped, note }, i) => (
              <PlanStepRow key={step.id} step={step} number={i + 1} skipped={skipped} note={note} onOpenFile={(p) => env?.openFile(p)} />
            ))}
          </ol>
        )}
      </Collapse>
    </section>
  );
}
