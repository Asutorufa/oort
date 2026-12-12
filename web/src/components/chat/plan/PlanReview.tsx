import { useId, useRef, useState, type ReactNode } from "react";
import { errorText } from "../../../api";
import { APPROVAL_POLICIES, type ApprovalPolicy, type ToolCall } from "../../../api/types";
import { BranchIcon, ChevronDown, CompressIcon, HistoryIcon, PlayIcon, PlusIcon, ShareIcon, Spinner, XIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import {
  diffPlans,
  moveStep,
  newStepId,
  parsePlan,
  parseReview,
  planFiles,
  planMarkdown,
  reviewCounts,
  reviewRequest,
  type PlanDraft,
  type PlanPreview,
  type ProposedPlan,
  type ResolvePlanRequest,
  type ReviewedStep,
} from "../../../lib/plan";
import { Collapse, Popover, SegmentedControl, Select } from "../../ui";
import { Markdown } from "../LazyMarkdown";
import type { PlanReviewEnv } from "./context";
import { dropPlanDraft, keepPlanDraft, planDraft } from "./drafts";
import { CopyPlanButton, PlanCaveats } from "./PlanParts";
import { PlanStepRow, RemovedStepRow } from "./PlanStepRow";

/** Where an approved plan runs. */
type Run = Pick<ResolvePlanRequest, "create_worktree" | "clear_context">;

export function PlanReview({ call, plan, preview, env }: { call: ToolCall; plan: ProposedPlan; preview?: PlanPreview; env: PlanReviewEnv }) {
  const t = useT();
  const version = preview?.version ?? 1;
  const before = preview?.previous ? parsePlan(preview.previous.plan) : null;
  const beforeReview = preview?.previous ? parseReview(preview.previous.review) : null;
  const diff = before ? diffPlans(before, beforeReview, plan) : null;

  const [draft, setDraftState] = useState<PlanDraft>(() => planDraft(call.id, plan));
  const setDraft = (change: (d: PlanDraft) => Partial<PlanDraft>) =>
    setDraftState((d) => {
      const next = { ...d, ...change(d) };
      keepPlanDraft(call.id, next);
      return next;
    });
  const [policy, setPolicy] = useState<ApprovalPolicy | null>(null);
  const [open, setOpen] = useState(true);
  const [showDiff, setShowDiff] = useState(false);
  const [old, setOld] = useState(false);
  const [noteOpen, setNoteOpen] = useState(draft.note !== "");
  const [busy, setBusy] = useState<ResolvePlanRequest["decision"] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const counts = reviewCounts(plan, draft);
  const proposedIds = new Set(plan.steps.map((s) => s.id));
  const files = planFiles(draft.steps.filter((s) => !draft.skipped.includes(s.id)));
  const risks = plan.risks_and_assumptions?.length ?? 0;
  const revised = diff ? Object.keys(diff.changes).length + diff.removed.length : 0;

  const submit = async (decision: ResolvePlanRequest["decision"], run: Run = {}) => {
    setBusy(decision);
    setError(null);
    try {
      await env.resolve(call.id, {
        ...(decision === "cancel" ? { decision } : reviewRequest(plan, draft, decision)),
        ...(decision === "approve" ? { approval_policy: policy ?? undefined, ...run } : {}),
      });
      dropPlanDraft(call.id);
    } catch (e) {
      // Only a failed answer can be given again: after a taken one the card is on its way out.
      setError(errorText(e));
      setBusy(null);
    }
  };

  const noteSummary = [counts.notes > 0 && t("plan.notes", { count: counts.notes }), counts.skipped > 0 && t("plan.skippedCount", { count: counts.skipped })].filter(Boolean).join(" · ");
  return (
    <section className={`plan-card review ${busy ? "busy" : ""}`} data-pending={busy ? undefined : ""} aria-label={t("plan.reviewAria")}>
      <header className="plan-card-head">
        {before ? (
          <SegmentedControl<string>
            size="sm"
            className="plan-versions"
            ariaLabel={t("plan.version")}
            value={old ? "old" : "new"}
            onChange={(v) => setOld(v === "old")}
            options={[
              { value: "old", label: `v${version - 1}` },
              { value: "new", label: `v${version}` },
            ]}
          />
        ) : (
          <span className="plan-pill-s accent mono">{t("plan.versionLabel", { version })}</span>
        )}
        <span className="plan-card-title">{plan.title}</span>
        <span className={`plan-pill-s mono ${diff ? "accent" : ""}`}>
          {[t("plan.steps", { count: counts.active }), t("plan.files", { count: files }), diff ? t("plan.revisedCount", { count: revised }) : risks > 0 && t("plan.risksCount", { count: risks })].filter(Boolean).join(" · ")}
        </span>
        <span className="spacer" />
        {diff && !old && (
          <button type="button" className={`plan-tool bordered ${showDiff ? "on" : ""}`} aria-pressed={showDiff} title={t("plan.diffHint", { version: version - 1 })} onClick={() => setShowDiff((d) => !d)}>
            <HistoryIcon size={12} />
            {t("plan.diff", { version: version - 1 })}
          </button>
        )}
        <CopyPlanButton text={() => planMarkdown(plan, draft)} />
        <button type="button" className={`plan-tool icon plan-chevron ${open ? "open" : ""}`} aria-expanded={open} aria-label={t(open ? "plan.collapse" : "plan.expand")} onClick={() => setOpen((o) => !o)}>
          <ChevronDown size={14} />
        </button>
      </header>
      <Collapse open={open}>
        {old && before ? (
          <PreviousPlan plan={before} notes={beforeReview} onOpenFile={env.openFile} />
        ) : (
          <>
            {plan.summary && (
              <div className="plan-summary">
                <Markdown text={plan.summary} />
              </div>
            )}
            {diff && (
              <p className="plan-diff-line">
                {t("plan.diffSummary", { from: version - 1, to: version, changed: Object.keys(diff.changes).length, removed: diff.removed.length })}
              </p>
            )}
            <PlanCaveats plan={plan} />
            <ol className="plan-rows">
              {draft.steps.map((s, i) => (
                <PlanStepRow
                  key={s.id}
                  step={s}
                  number={i + 1}
                  skipped={draft.skipped.includes(s.id)}
                  note={draft.notes[s.id]}
                  change={diff?.changes[s.id]}
                  showBefore={showDiff}
                  onOpenFile={env.openFile}
                  editing={{
                    index: i,
                    count: draft.steps.length,
                    own: !proposedIds.has(s.id),
                    onChange: (next) => setDraft((d) => ({ steps: d.steps.map((x) => (x.id === s.id ? next : x)) })),
                    onSkip: (skip) => setDraft((d) => ({ skipped: skip ? [...d.skipped, s.id] : d.skipped.filter((id) => id !== s.id) })),
                    onNote: (note) => setDraft((d) => ({ notes: { ...d.notes, [s.id]: note } })),
                    onMove: (to) => setDraft((d) => ({ steps: moveStep(d.steps, i, to) })),
                    onDropStep: (id) =>
                      setDraft((d) => {
                        const from = d.steps.findIndex((x) => x.id === id);
                        return from < 0 ? {} : { steps: moveStep(d.steps, from, i) };
                      }),
                    onRemove: () => setDraft((d) => ({ steps: d.steps.filter((x) => x.id !== s.id) })),
                  }}
                />
              ))}
              {diff?.removed.map((s) => <RemovedStepRow key={`removed-${s.id}`} step={s} version={version} />)}
            </ol>
            <div className="plan-extras">
              <button type="button" className="plan-tool" onClick={() => setDraft((d) => ({ steps: [...d.steps, { id: newStepId([...plan.steps, ...d.steps]), title: "" }] }))}>
                <PlusIcon size={12} />
                {t("plan.addStep")}
              </button>
              {!noteOpen && (
                <button type="button" className="plan-tool" onClick={() => setNoteOpen(true)}>
                  <PlusIcon size={12} />
                  {t("plan.addOverallNote")}
                </button>
              )}
              <VerifyCommands commands={draft.commands} onChange={(commands) => setDraft(() => ({ commands }))} />
            </div>
            {noteOpen && (
              <div className="plan-overall-edit">
                <textarea
                  rows={2}
                  autoFocus={draft.note === ""}
                  value={draft.note}
                  placeholder={t("plan.overallPlaceholder")}
                  aria-label={t("plan.addOverallNote")}
                  onChange={(e) => setDraft(() => ({ note: e.target.value }))}
                  onBlur={() => draft.note.trim() === "" && setNoteOpen(false)}
                />
              </div>
            )}
          </>
        )}
      </Collapse>
      {error && (
        <p className="plan-error" role="alert">
          {error}
        </p>
      )}
      <footer className="plan-foot">
        <span className="plan-policy">
          <span>{t("plan.policy")}</span>
          <Select<ApprovalPolicy>
            variant="ghost"
            value={policy ?? env.policy}
            disabled={!!busy}
            ariaLabel={t("plan.policy")}
            onChange={setPolicy}
            options={APPROVAL_POLICIES.map((p) => ({ value: p.value, label: t(p.label), description: t(p.hint) }))}
          />
        </span>
        <div className="plan-actions">
        <button type="button" className="btn ghost" disabled={!!busy} onClick={() => void submit("cancel")}>
          {t("common.cancel")}
        </button>
        <button type="button" className="btn" disabled={!!busy || !counts.changed} title={counts.changed ? undefined : t("plan.reviseHint")} onClick={() => void submit("revise")}>
          {busy === "revise" && <Spinner size={13} />}
          {t("plan.revise")}
          {noteSummary && <span className="plan-count-note">({noteSummary})</span>}
        </button>
        <ApproveButton busy={busy === "approve"} disabled={!!busy || counts.active === 0} active={counts.active} info={[t(`policy.${policy ?? env.policy}`), noteSummary].filter(Boolean).join(" · ")} env={env} onRun={(run) => void submit("approve", run)} onHandOff={env.handOff} />
        </div>
      </footer>
    </section>
  );
}

/** The version the user sent back, with the notes they made. */
function PreviousPlan({ plan, notes, onOpenFile }: { plan: ProposedPlan; notes: ReturnType<typeof parseReview>; onOpenFile: (path: string) => void }) {
  const t = useT();
  const steps: ReviewedStep[] = notes?.plan?.steps ?? plan.steps;
  return (
    <>
      {plan.summary && (
        <div className="plan-summary">
          <Markdown text={plan.summary} />
        </div>
      )}
      {notes?.user_note && (
        <div className="plan-overall">
          <b>{t("plan.yourNote")}</b> {notes.user_note}
        </div>
      )}
      <ol className="plan-rows">
        {steps.map((s, i) => (
          <PlanStepRow key={s.id} step={s} number={i + 1} skipped={s.status === "skipped"} note={s.user_note} onOpenFile={onOpenFile} />
        ))}
      </ol>
    </>
  );
}

function VerifyCommands({ commands, onChange }: { commands: string[]; onChange: (commands: string[]) => void }) {
  const t = useT();
  const [adding, setAdding] = useState<string | null>(null);
  const add = () => {
    const c = adding?.trim();
    if (c && !commands.includes(c)) onChange([...commands, c]);
    setAdding(null);
  };
  return (
    <div className="plan-verify">
      <span>{t("plan.verify")}</span>
      {commands.map((c) => (
        <span key={c} className="plan-chip mono">
          <span className="plan-chip-text">{c}</span>
          <button type="button" aria-label={t("plan.removeCommand", { command: c })} onClick={() => onChange(commands.filter((x) => x !== c))}>
            <XIcon size={10} />
          </button>
        </span>
      ))}
      {adding === null ? (
        <button type="button" className="plan-tool icon" aria-label={t("plan.addCommand")} title={t("plan.addCommand")} onClick={() => setAdding("")}>
          <PlusIcon size={12} />
        </button>
      ) : (
        <input
          autoFocus
          className="mono"
          value={adding}
          placeholder="cargo test"
          aria-label={t("plan.addCommand")}
          onChange={(e) => setAdding(e.target.value)}
          onBlur={add}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) add();
            if (e.key === "Escape") setAdding(null);
          }}
        />
      )}
    </div>
  );
}

/** Approve here, or choose where the plan runs. */
function ApproveButton({ busy, disabled, active, info, env, onRun, onHandOff }: { busy: boolean; disabled: boolean; active: number; info: string; env: PlanReviewEnv; onRun: (run: Run) => void; onHandOff: () => void }) {
  const t = useT();
  const anchor = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const id = useId();
  const item = (icon: ReactNode, title: string, desc: string, act: () => void, badge?: string) => (
    <button
      type="button"
      role="menuitem"
      className="plan-run"
      onClick={() => {
        setOpen(false);
        act();
      }}
    >
      {icon}
      <span>
        <b>
          {title}
          {badge && <span className="plan-pill-s accent">{badge}</span>}
        </b>
        <small>{desc}</small>
      </span>
    </button>
  );
  return (
    <div className="plan-approve" ref={anchor}>
      <button type="button" className="btn primary" disabled={disabled} onClick={() => onRun({})}>
        {busy ? <Spinner size={13} /> : <PlayIcon size={12} />}
        {t("plan.approve")}
      </button>
      <button type="button" className="btn primary plan-approve-more" disabled={disabled} aria-haspopup="menu" aria-expanded={open} aria-label={t("plan.approveMore")} onClick={() => setOpen((o) => !o)}>
        <ChevronDown size={13} />
      </button>
      <Popover anchor={anchor} open={open} onClose={() => setOpen(false)} align="end" className="plan-approve-menu" role="menu" labelledBy={id}>
        <header>
          <b id={id}>{t("plan.run.title")}</b>
          <span className="mono">{t("plan.activeSteps", { count: active })}</span>
        </header>
        {item(<PlayIcon size={14} />, t("plan.run.here"), t("plan.run.hereDesc"), () => onRun({}), t("plan.run.default"))}
        {item(<CompressIcon size={14} />, t("plan.run.clear"), t("plan.run.clearDesc"), () => onRun({ clear_context: true }))}
        {env.canIsolate && item(<BranchIcon size={14} />, t("plan.run.worktree"), t("plan.run.worktreeDesc"), () => onRun({ create_worktree: true }))}
        {env.canHandOff && item(<ShareIcon size={14} />, t("plan.run.handoff"), t("plan.run.handoffDesc"), onHandOff)}
        <footer className="mono">{info}</footer>
      </Popover>
    </div>
  );
}
