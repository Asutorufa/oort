/** Cross-protocol agent handoff (#200). */

import { request } from "./client";
import type { ResolvePlanRequest } from "../lib/plan";
import type { CardProtocol } from "./missionControl";
import type { ApprovalPolicy, HandoffStatus, HandoffWorktreeMode, ReasoningEffort, SessionDetail, SessionSummary } from "./types";

export type HandoffBackend = CardProtocol;
export type PacketMode = "distilled" | "fast";
export type DeliveryMode = "send_now" | "prefill_composer";

/** A session at the other end of a handoff. */
export interface HandoffPeer {
  session_id: string;
  title: string;
  backend: HandoffBackend;
  /** The external agent's name, or the model of a native session. */
  agent: string;
  status: HandoffStatus | null;
  worktree_mode: HandoffWorktreeMode | null;
  running: boolean;
}

export interface HandoffView {
  status: HandoffStatus | null;
  worktree_mode: HandoffWorktreeMode | null;
  /** Another session works in this one's files. */
  workspace_locked: boolean;
  backend: HandoffBackend;
  parent?: HandoffPeer;
  children: HandoffPeer[];
}

/** A reviewed plan (#201) for the receiving agent to carry out. */
export interface PlanHandoff {
  call_id: string;
  review: ResolvePlanRequest;
}

export interface HandoffTarget {
  target_protocol: HandoffBackend;
  target_preset_id?: string;
  target_provider_id?: string;
  target_agent_id?: string;
}

export interface HandoffPreview {
  packet_markdown: string;
  estimated_tokens: number;
  token_budget: number;
  workspace_summary: string;
  branch: string | null;
  dirty_files_count: number;
  /** The mode that wrote the brief: `fast` when a model could not. */
  mode: PacketMode;
  fallback_reason?: string;
}

export interface HandoffRequest extends HandoffTarget {
  target_model?: string;
  reasoning_effort?: ReasoningEffort;
  acp_config?: Record<string, string | boolean>;
  approval_policy?: ApprovalPolicy;
  worktree_mode: HandoffWorktreeMode;
  carry_uncommitted?: boolean;
  start_goal?: boolean;
  stop_source_process?: boolean;
  packet_text: string;
  plan?: PlanHandoff;
}

export interface ReturnPreview {
  parent_session_id: string;
  parent_title: string;
  return_markdown: string;
  estimated_tokens: number;
  token_budget: number;
  diff_summary: { branch: string | null; files: number; additions: number; deletions: number };
  verification: { command: string; passed: boolean }[];
  process_alive: boolean;
  mode: PacketMode;
  fallback_reason?: string;
}

export interface ReturnRequest {
  return_text: string;
  delivery_mode: DeliveryMode;
  stop_child_process?: boolean;
}

export const handoff = {
  preview: (id: string, req: HandoffTarget & { mode: PacketMode; refresh?: boolean; worktree_mode: HandoffWorktreeMode; plan?: PlanHandoff }) =>
    request<HandoffPreview>("POST", `/sessions/${id}/handoff/preview`, req),
  start: (id: string, req: HandoffRequest) => request<{ session: SessionSummary; goal_error?: string }>("POST", `/sessions/${id}/handoff`, req),
  returnPreview: (id: string, mode: PacketMode, refresh?: boolean) =>
    request<ReturnPreview>("POST", `/sessions/${id}/handoff/return/preview`, refresh ? { mode, refresh: true } : { mode }),
  deliver: (id: string, req: ReturnRequest) =>
    request<{ parent_session_id: string; returned_at: number; return_text: string }>("POST", `/sessions/${id}/handoff/return`, req),
  reclaim: (id: string) => request<SessionDetail>("POST", `/sessions/${id}/handoff/reclaim`),
};
