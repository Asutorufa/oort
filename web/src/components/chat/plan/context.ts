import { createContext, useContext } from "react";
import type { ApprovalPolicy, PlanStep } from "../../../api/types";
import type { PlanPreview, ResolvePlanRequest } from "../../../lib/plan";

/** What the plan cards of a chat (#201) need from its session. */
export interface PlanReviewEnv {
  /** Plans waiting for a review, by call. */
  pending: ReadonlyMap<string, PlanPreview | undefined>;
  policy: ApprovalPolicy;
  /** Progress of the approved plan `approvedCall`. */
  steps: PlanStep[] | null;
  approvedCall: string | null;
  /** The session has a local folder of its own checkout, so that a worktree can be made. */
  canIsolate: boolean;
  canHandOff: boolean;
  resolve: (callId: string, req: ResolvePlanRequest) => Promise<void>;
  /** Hands the plan under review off instead of approving it here. */
  handOff: () => void;
  openFile: (path: string) => void;
}

export const PlanReviewContext = createContext<PlanReviewEnv | null>(null);
export const usePlanReview = () => useContext(PlanReviewContext);
