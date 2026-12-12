/** Proposed plans (#201): the arguments and reviews of `propose_plan`, and what the card shows. */

import type { ApprovalPolicy, PlanStep, RawMessage, SessionDetail, SessionMode } from "../api/types";

export const PROPOSE_PLAN = "propose_plan";

export interface ProposedStep {
  id: string;
  title: string;
  description?: string;
  files?: string[];
  verification?: string | null;
  optional?: boolean;
}

export interface ProposedPlan {
  title: string;
  summary?: string;
  steps: ProposedStep[];
  risks_and_assumptions?: string[];
  out_of_scope?: string[];
  verification_commands?: string[];
}

export interface ReviewedStep extends ProposedStep {
  status?: "pending" | "skipped";
  user_note?: string;
}

/** A `propose_plan` result. */
export interface PlanReviewResult {
  status: "approved" | "revision_requested" | "cancelled" | "handed_off";
  version: number;
  user_note?: string;
  plan?: Omit<ProposedPlan, "steps"> & { steps: ReviewedStep[] };
}

/** What the server attaches to a plan that waits for its review. */
export interface PlanPreview {
  version: number;
  previous?: { call_id: string; plan: unknown; review: unknown };
}

/** `POST /sessions/{id}/plan-review/{call_id}/resolve`. */
export interface ResolvePlanRequest {
  decision: "approve" | "revise" | "cancel";
  steps?: ProposedStep[];
  step_notes?: Record<string, string>;
  skipped_step_ids?: string[];
  verification_commands?: string[];
  overall_note?: string;
  approval_policy?: ApprovalPolicy;
  create_worktree?: boolean;
  clear_context?: boolean;
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v: unknown) => (typeof v === "string" ? v : "");
const strings = (v: unknown) => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string" && x.trim() !== "") : []);

/** The plan in call arguments. Tolerant, because it also reads arguments still being written. */
export function parsePlan(args: unknown): ProposedPlan | null {
  if (!isObject(args)) return null;
  const steps = (Array.isArray(args.steps) ? args.steps : []).filter(isObject).flatMap((s, i): ReviewedStep[] => {
    if (!str(s.title)) return [];
    return [
      {
        id: str(s.id) || `step-${i + 1}`,
        title: str(s.title),
        description: str(s.description),
        files: strings(s.files),
        verification: str(s.verification) || null,
        optional: s.optional === true,
        ...(s.status === "skipped" || s.status === "pending" ? { status: s.status } : {}),
        ...(str(s.user_note) ? { user_note: str(s.user_note) } : {}),
      },
    ];
  });
  if (!str(args.title) && steps.length === 0) return null;
  return {
    title: str(args.title),
    summary: str(args.summary),
    steps,
    risks_and_assumptions: strings(args.risks_and_assumptions),
    out_of_scope: strings(args.out_of_scope),
    verification_commands: strings(args.verification_commands),
  };
}

const STATUSES = ["approved", "revision_requested", "cancelled", "handed_off"];

export function parseReview(content: unknown): PlanReviewResult | null {
  let v = content;
  if (typeof v === "string") {
    try {
      v = JSON.parse(v);
    } catch {
      return null;
    }
  }
  if (!isObject(v) || !STATUSES.includes(str(v.status))) return null;
  return {
    status: v.status as PlanReviewResult["status"],
    version: typeof v.version === "number" ? v.version : 1,
    user_note: str(v.user_note) || undefined,
    plan: (parsePlan(v.plan) as PlanReviewResult["plan"] | null) ?? undefined,
  };
}

/** The last approved plan of a history, with the call that proposed it. */
export function lastApproved(raw: RawMessage[]): { callId: string; review: PlanReviewResult; seq: number } | null {
  for (let i = raw.length - 1; i >= 0; i--) {
    for (const p of raw[i].content) {
      if (p.kind !== "tool_result" || p.is_error || !p.content.includes('"approved"')) continue;
      if (p.name && p.name !== PROPOSE_PLAN) continue;
      const review = parseReview(p.content);
      if (review?.status === "approved" && review.plan) return { callId: p.tool_call_id, review, seq: raw[i].seq };
    }
  }
  return null;
}

/** The steps the tracker starts with when a plan is approved. */
export const trackerSteps = (review: PlanReviewResult): PlanStep[] =>
  (review.plan?.steps ?? []).map((s) => ({ id: s.id, title: s.title, status: s.status === "skipped" ? "skipped" : "pending" }));

/** The plan waiting for a review, if any. */
export function pendingPlan(detail: Pick<SessionDetail, "pending_approvals">): { callId: string; version: number } | null {
  const p = detail.pending_approvals.find((a) => a.call.name === PROPOSE_PLAN);
  return p ? { callId: p.call.id, version: (p.preview as PlanPreview | undefined)?.version ?? 1 } : null;
}

// ----- the user's review ---------------------------------------------------------------------

/** What the user has changed so far. */
export interface PlanDraft {
  steps: ProposedStep[];
  notes: Record<string, string>;
  skipped: string[];
  commands: string[];
  note: string;
}

export const draftOf = (plan: ProposedPlan): PlanDraft => ({
  steps: plan.steps,
  notes: {},
  skipped: [],
  commands: plan.verification_commands ?? [],
  note: "",
});

/** An id no step of the plan has yet. */
export function newStepId(steps: ProposedStep[]): string {
  const used = new Set(steps.map((s) => s.id));
  let n = 1;
  while (used.has(`user-${n}`)) n++;
  return `user-${n}`;
}

export function moveStep(steps: ProposedStep[], from: number, to: number): ProposedStep[] {
  if (from === to || to < 0 || to >= steps.length) return steps;
  const out = [...steps];
  out.splice(to, 0, ...out.splice(from, 1));
  return out;
}

const tidy = (s: ProposedStep): ProposedStep => ({
  id: s.id,
  title: s.title.trim(),
  ...(s.description?.trim() ? { description: s.description.trim() } : {}),
  ...(s.files?.length ? { files: s.files } : {}),
  ...(s.verification ? { verification: s.verification } : {}),
  ...(s.optional ? { optional: true } : {}),
});

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** The request for a decision on `plan` as the user left it; unchanged parts are left out. */
export function reviewRequest(plan: ProposedPlan, draft: PlanDraft, decision: ResolvePlanRequest["decision"]): ResolvePlanRequest {
  // A step added and never named is dropped.
  const steps = draft.steps.map(tidy).filter((s) => s.title);
  const ids = new Set(steps.map((s) => s.id));
  const notes = Object.entries(draft.notes).flatMap(([id, n]) => (ids.has(id) && n.trim() ? [[id, n.trim()]] : []));
  const skipped = draft.skipped.filter((id) => ids.has(id));
  return {
    decision,
    ...(same(steps, plan.steps.map(tidy)) ? {} : { steps }),
    ...(notes.length ? { step_notes: Object.fromEntries(notes) } : {}),
    ...(skipped.length ? { skipped_step_ids: skipped } : {}),
    ...(same(draft.commands, plan.verification_commands ?? []) ? {} : { verification_commands: draft.commands }),
    ...(draft.note.trim() ? { overall_note: draft.note.trim() } : {}),
  };
}

/** Notes and skips, as the buttons count them. `changed`: there is something to revise. */
export function reviewCounts(plan: ProposedPlan, draft: PlanDraft) {
  const req = reviewRequest(plan, draft, "revise");
  const notes = Object.keys(req.step_notes ?? {}).length + (req.overall_note ? 1 : 0);
  const skipped = req.skipped_step_ids?.length ?? 0;
  const active = draft.steps.filter((s) => s.title.trim() && !draft.skipped.includes(s.id)).length;
  return { notes, skipped, active, changed: Object.keys(req).length > 1 };
}

// ----- versions ------------------------------------------------------------------------------

export interface StepChange {
  kind: "added" | "revised";
  before?: ProposedStep;
  /** What the user had noted on the step. */
  note?: string;
  newFiles: string[];
}

export interface PlanDiff {
  changes: Record<string, StepChange>;
  removed: ProposedStep[];
}

const body = (s: ProposedStep) => {
  const { id: _, ...rest } = tidy(s);
  return rest;
};

/** What changed from the version the user sent back (`review`: with their notes) to `next`. */
export function diffPlans(before: ProposedPlan, review: PlanReviewResult | null, next: ProposedPlan): PlanDiff {
  const old = new Map(before.steps.map((s) => [s.id, s]));
  const notes = new Map((review?.plan?.steps ?? []).map((s) => [s.id, s.user_note]));
  const changes: PlanDiff["changes"] = {};
  for (const s of next.steps) {
    const was = old.get(s.id);
    if (was && same(body(was), body(s))) continue;
    const had = new Set(was?.files ?? []);
    changes[s.id] = {
      kind: was ? "revised" : "added",
      before: was,
      note: notes.get(s.id),
      newFiles: was ? (s.files ?? []).filter((f) => !had.has(f)) : [],
    };
  }
  const kept = new Set(next.steps.map((s) => s.id));
  return { changes, removed: before.steps.filter((s) => !kept.has(s.id)) };
}

export const planFiles = (steps: ProposedStep[]) => new Set(steps.flatMap((s) => s.files ?? [])).size;

/** The plan as Markdown, for the clipboard. */
export function planMarkdown(plan: ProposedPlan, draft?: PlanDraft): string {
  const out = [`# ${plan.title}`];
  if (plan.summary) out.push(plan.summary);
  const steps = (draft?.steps ?? plan.steps).filter((s) => s.title.trim());
  out.push(
    steps
      .map((s, i) => {
        const skipped = draft?.skipped.includes(s.id);
        const note = draft?.notes[s.id]?.trim();
        return [
          `${i + 1}. ${skipped ? `~~${s.title}~~` : `**${s.title}**`}${s.optional ? " _(optional)_" : ""}`,
          s.description && `   ${s.description.replace(/\n/g, "\n   ")}`,
          s.files?.length && `   - Files: ${s.files.map((f) => `\`${f}\``).join(", ")}`,
          s.verification && `   - Verify: \`${s.verification}\``,
          note && `   - Note: ${note}`,
        ]
          .filter(Boolean)
          .join("\n");
      })
      .join("\n"),
  );
  const list = (title: string, items?: string[], code = false) => {
    if (items?.length) out.push(`## ${title}\n${items.map((x) => `- ${code ? `\`${x}\`` : x}`).join("\n")}`);
  };
  list("Risks and assumptions", plan.risks_and_assumptions);
  list("Out of scope", plan.out_of_scope);
  list("Verification", draft?.commands ?? plan.verification_commands, true);
  return `${out.join("\n\n")}\n`;
}

// ----- mode ----------------------------------------------------------------------------------

type ModeSource = Pick<SessionDetail, "acp" | "lineage" | "session_mode">;

const isPlanId = (v: unknown) => typeof v === "string" && v.split(/[#/]/).pop() === "plan";

/** Whether the session can be switched to Plan Mode; an external agent needs one of its own. */
export function canPlan({ acp, lineage }: ModeSource): boolean {
  if (lineage.parent_session_id) return false;
  if (!acp || acp.protocol === "codex_app_server") return true;
  return !!acp.config_options?.some((o) => o.id === "collaboration_mode") || acp.modes.some((m) => isPlanId(m.id));
}

/** The mode in force: an external agent may have been switched by its own controls. */
export function modeOf({ acp, session_mode }: ModeSource): SessionMode {
  const own = acp?.config_options?.find((o) => o.id === "collaboration_mode");
  if (own) return isPlanId(own.current_value) ? "plan" : "act";
  if (acp?.mode && acp.modes.some((m) => isPlanId(m.id))) return isPlanId(acp.mode) ? "plan" : "act";
  return session_mode ?? "act";
}
