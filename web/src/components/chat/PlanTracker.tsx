import { useRef, useState } from "react";
import type { PlanStep, RawMessage } from "../../api/types";
import { CheckIcon } from "../../brand/Icons";
import { Popover } from "../ui";
import { useT } from "../../i18n";
import { lastApproved, trackerSteps } from "../../lib/plan";

/** The latest `update_plan` steps, or those of a plan approved since (#201): the plan survives reloads this way. */
export function lastPlan(raw: RawMessage[]): PlanStep[] | null {
  const approved = lastApproved(raw);
  for (let i = raw.length - 1; i >= 0; i--) {
    if (approved?.seq === raw[i].seq) return trackerSteps(approved.review);
    for (const p of [...raw[i].content].reverse()) {
      if (p.kind === "tool_call" && p.name === "update_plan") {
        const steps = (p.arguments as { steps?: PlanStep[] } | null)?.steps;
        if (Array.isArray(steps)) return steps;
      }
    }
  }
  return null;
}

function StepIcon({ status }: { status: PlanStep["status"] }) {
  if (status === "done") return <CheckIcon size={13} stroke={2} />;
  if (status === "in_progress") return <span className="plan-live" />;
  if (status === "skipped") return <span className="plan-skip">–</span>;
  return <span className="plan-todo" />;
}

/**
 * The agent's execution plan as a small count in the chat header (`● 1/3`) while there are steps left;
 * a finished one is in the header's More menu. The step is in the tooltip, all of them in the popover.
 * Visually distinct from the overarching Session Goal bar; highlights live `turn_plan_delta`
 * updates and newly appended/changed steps (#176).
 */
export function PlanPill({
  steps,
  streaming = false,
  deltaStepIds,
  open: controlledOpen,
  onOpenChange,
  hideTrigger = false,
}: {
  steps: PlanStep[];
  streaming?: boolean;
  deltaStepIds?: ReadonlySet<string>;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  hideTrigger?: boolean;
}) {
  const [internalOpen, setInternalOpen] = useState(false);
  const open = controlledOpen ?? internalOpen;
  const setOpen = (next: boolean) => {
    if (controlledOpen === undefined) setInternalOpen(next);
    onOpenChange?.(next);
  };
  const t = useT();
  const trigger = useRef<HTMLButtonElement>(null);
  const done = steps.filter((s) => s.status === "done" || s.status === "skipped").length;
  const current = steps.find((s) => s.status === "in_progress") ?? steps.find((s) => s.status === "pending");
  const finished = done === steps.length;
  const hasDelta = Boolean(streaming || (deltaStepIds && deltaStepIds.size > 0));

  return (
    <>
      {!hideTrigger && (!finished || open) && (
        <button
          ref={trigger}
          className={`plan-pill ${open ? "open" : ""} ${streaming ? "is-streaming" : ""}`}
          onClick={() => setOpen(!open)}
          aria-expanded={open}
          aria-haspopup="dialog"
          data-tip=""
          aria-label={`${t("plan.title")} ${done}/${steps.length}`}
          title={current ? `${t("plan.title")} · ${current.title}` : t("plan.show")}
        >
          {finished ? <CheckIcon size={12} stroke={2.2} /> : <span className={`plan-live ${streaming ? "pulse" : ""}`} />}
          <span className="plan-count">
            {done}/{steps.length}
          </span>
        </button>
      )}
      {/* Rendered in a portal: never clipped by the header, kept 16px inside the viewport. */}
      <Popover anchor={trigger} open={open} onClose={() => setOpen(false)} placement="bottom" align="end" className="plan-pop" role="dialog">
        <div className="plan-pop-head">
          <span className="plan-pop-title-group">
            {streaming && <span className="pulse" aria-hidden="true" />}
            <span>{t("plan.title")}</span>
            {hasDelta && <span className="plan-delta-badge mono">{t("plan.deltaBadge")}</span>}
          </span>
          <span className="plan-bar">
            <span style={{ width: `${(done / Math.max(steps.length, 1)) * 100}%` }} />
          </span>
          <span className="plan-count">
            {done}/{steps.length}
          </span>
        </div>
        <ol className="plan-steps">
          {steps.map((s) => {
            const isDelta = Boolean(deltaStepIds?.has(s.id));
            return (
              <li key={s.id} className={`${s.status} ${isDelta ? "is-delta" : ""}`}>
                <span className="plan-icon">
                  <StepIcon status={s.status} />
                </span>
                <span className="plan-step-title">{s.title}</span>
                {isDelta && <span className="plan-step-delta mono">{t("plan.deltaStep")}</span>}
              </li>
            );
          })}
        </ol>
      </Popover>
    </>
  );
}
