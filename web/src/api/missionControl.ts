/** Mission Control (#199): the live board over every top-level session. */

import type { AcpRateLimits } from "./acp";
import { request } from "./client";
import type { ApprovalPolicy, CreateSessionRequest } from "./types";

export type CardStatus = "needs_approval" | "running" | "idle" | "halted";
export type CardProtocol = "native" | "acp" | "codex_app_server";
export const CARD_STATUSES: CardStatus[] = ["needs_approval", "running", "idle", "halted"];

export interface ReviewerVerdict {
  decision: string;
  source: string;
  reason?: string;
  latency_ms: number;
  p_deny?: number;
}

export interface PendingRequest {
  request_id: string;
  /** `approval` is approved or denied; `elicitation` needs an answer. */
  kind: "approval" | "elicitation";
  tool_name: string;
  summary: string;
  reason: string;
  sandbox_mode?: string;
  reviewer_verdict?: ReviewerVerdict;
  /** The Codex subagent that raised it (`codex:tester`). */
  child_agent?: string;
  batch_eligible: boolean;
  is_secret: boolean;
}

export interface CardWorkspace {
  kind: "local" | "worktree" | "ssh" | "node";
  label: string;
  branch?: string;
  base_branch?: string;
}

export interface DiffSummary {
  files: number;
  additions: number;
  deletions: number;
}

export interface CardGoal {
  summary: string;
  status: "active" | "paused" | "completed" | "cancelled" | "other";
  progress?: string;
  controllable: boolean;
}

export interface SubagentItem {
  session_id: string;
  title: string;
  status: string;
}

export interface MissionSessionCard {
  session_id: string;
  title: string;
  project_id?: string;
  status: CardStatus;
  sub_status?: string;
  step?: string;
  protocol: CardProtocol;
  agent_name?: string;
  model: string;
  approval_policy: ApprovalPolicy;
  pinned: boolean;
  workspace?: CardWorkspace;
  diff_summary?: DiffSummary;
  pending_requests: PendingRequest[];
  queued_steers: number;
  goal?: CardGoal;
  subagents: { total: number; running: number; items: SubagentItem[] };
  /** `started_at`: when the current work began (Unix ms), on working and waiting cards only. */
  metrics: { started_at?: number; cost_usd?: number; context_pct?: number };
  process_alive?: boolean;
  halt_reason?: string;
  created_at: number;
  updated_at: number;
}

export interface AccountQuota {
  agent_id: string;
  agent_name: string;
  protocol: CardProtocol;
  limits: AcpRateLimits;
}

export interface BoardCounts {
  needs_approval: number;
  running: number;
  idle: number;
  halted: number;
  worktree_files: number;
  spend_usd: number;
  batch_eligible: number;
  /** Idle sessions beyond the requested `idle_limit` were left out. */
  has_more_idle: boolean;
}

export interface MissionSnapshot {
  cards: MissionSessionCard[];
  account_quotas: AccountQuota[];
  counts: BoardCounts;
  generated_at: number;
}

/** One message of `GET /api/mission-control/events`. */
export type BoardEvent =
  | ({ kind: "snapshot" } & MissionSnapshot)
  | { kind: "card_upsert"; card: MissionSessionCard }
  | { kind: "card_removed"; session_id: string }
  | { kind: "quota_updated"; account_quotas: AccountQuota[] }
  | { kind: "counts_updated"; counts: BoardCounts };

export interface BatchApproveResponse {
  approved: number;
  rejected: number;
  results: { session_id: string; request_id: string; approved: boolean; error?: string }[];
}

export interface DispatchRequest extends CreateSessionRequest {
  message: string;
  /** An objective for external agents that track goals (Codex app-server). */
  goal?: string;
}

/** `GET /api/sessions/:id/changes`. */
export interface ChangedFile {
  path: string;
  status: string;
  staged: boolean;
  untracked: boolean;
  insertions?: number;
  deletions?: number;
  root?: string;
}

export interface SessionChanges {
  has_workspace: boolean;
  is_git_repo: boolean;
  branch?: string;
  base?: string;
  files: ChangedFile[];
}

export const missionControl = {
  snapshot: (idleLimit?: number) =>
    request<MissionSnapshot>("GET", `/mission-control/snapshot${idleLimit ? `?idle_limit=${idleLimit}` : ""}`),
  eventsUrl: (idleLimit?: number) => `/api/mission-control/events${idleLimit ? `?idle_limit=${idleLimit}` : ""}`,
  batchApprove: (items: { session_id: string; request_id: string }[]) =>
    request<BatchApproveResponse>("POST", "/mission-control/batch-approve", { items }),
  dispatch: (req: DispatchRequest) =>
    request<{ session_id: string; goal_error?: string }>("POST", "/mission-control/dispatch", req),
  changes: (id: string) => request<SessionChanges>("GET", `/sessions/${encodeURIComponent(id)}/changes`),
  fileDiff: (id: string, path: string, root?: string) =>
    request<{ path: string; diff: string; truncated: boolean }>(
      "GET",
      `/sessions/${encodeURIComponent(id)}/changes/diff?path=${encodeURIComponent(path)}${root ? `&root=${encodeURIComponent(root)}` : ""}`,
    ),
};
