import { draftOf, reviewRequest, type PlanDraft, type ProposedPlan, type ResolvePlanRequest } from "../../../lib/plan";

/** Reviews in progress, by call: leaving the chat and coming back loses nothing. */
const drafts = new Map<string, PlanDraft>();

export const planDraft = (callId: string, plan: ProposedPlan): PlanDraft => drafts.get(callId) ?? draftOf(plan);
export const keepPlanDraft = (callId: string, draft: PlanDraft) => void drafts.set(callId, draft);
export const dropPlanDraft = (callId: string) => void drafts.delete(callId);

/** Approves the plan as the user left it so far. */
export const approvalOf = (callId: string, plan: ProposedPlan): ResolvePlanRequest => reviewRequest(plan, planDraft(callId, plan), "approve");
