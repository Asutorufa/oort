import { request } from "./client";

export type ApprovalRuleScope = "global" | "workspace" | "session";
export type ApprovalMatchType = "prefix" | "glob" | "regex" | "exact";
export type ApprovalRuleAction = "allow" | "deny";
export type ApprovalReviewerKind = "disabled" | "chat_model" | "systemone" | "webhook" | "local_onnx";

export interface ApprovalRule {
  id: string;
  scope: ApprovalRuleScope;
  workspace_root?: string | null;
  tool_name: string;
  match_type: ApprovalMatchType;
  pattern: string;
  action: ApprovalRuleAction;
  note?: string | null;
  hit_count: number;
  last_used_at?: string | null;
  created_at: string;
}

export interface CreateApprovalRuleInput {
  scope: "global" | "workspace";
  workspace_root?: string | null;
  tool_name: string;
  match_type: ApprovalMatchType;
  pattern: string;
  action: ApprovalRuleAction;
  note?: string | null;
}

export interface PatchApprovalRuleInput {
  scope?: "global" | "workspace";
  workspace_root?: string | null;
  tool_name?: string;
  match_type?: ApprovalMatchType;
  pattern?: string;
  action?: ApprovalRuleAction;
  note?: string | null;
}

export interface ApprovalReviewerSettings {
  enabled: boolean;
  kind: ApprovalReviewerKind;
  provider_id?: string | null;
  model?: string | null;
  endpoint_url?: string | null;
  max_arg_bytes: number;
  allow_threshold?: number | null;
  deny_threshold?: number | null;
  updated_at?: string | null;
}

export interface LocalReviewerStatus {
  feature_enabled: boolean;
  installed: boolean;
  model_dir: string;
  manifest?: {
    model_id: string;
    temperature: number;
    sha256: string;
  } | null;
  feedback_pending_count: number;
}

export interface LocalReviewerActionResult {
  ok: boolean;
  model_dir: string;
}

export interface EvaluateApprovalRequest {
  tool_name: string;
  args: unknown;
  workspace_root?: string | null;
  include_reviewer?: boolean;
}

export interface EvaluateApprovalResponse {
  decision: "allow" | "deny" | "ask";
  source: "invariant" | "rule" | "reviewer" | "fallback";
  target: string;
  matched_rule_id?: string | null;
  reason?: string | null;
  reviewer_verdict?: { verdict: "allow" | "deny" | "ask"; reason: string } | null;
  suggested_match_type: ApprovalMatchType;
  suggested_pattern: string;
}

export const approvalRules = {
  list: (workspace?: string | null) =>
    request<ApprovalRule[]>(
      "GET",
      workspace ? `/approval-rules?workspace=${encodeURIComponent(workspace)}` : "/approval-rules",
    ),
  create: (input: CreateApprovalRuleInput) => request<ApprovalRule>("POST", "/approval-rules", input),
  update: (id: string, patch: PatchApprovalRuleInput) =>
    request<ApprovalRule>("PATCH", `/approval-rules/${encodeURIComponent(id)}`, patch),
  remove: (id: string) => request<void>("DELETE", `/approval-rules/${encodeURIComponent(id)}`),
  evaluate: (req: EvaluateApprovalRequest) =>
    request<EvaluateApprovalResponse>("POST", "/approval-rules/evaluate", req),
  getReviewer: () => request<ApprovalReviewerSettings>("GET", "/approval-reviewer"),
  saveReviewer: (settings: Omit<ApprovalReviewerSettings, "updated_at">) =>
    request<ApprovalReviewerSettings>("PUT", "/approval-reviewer", settings),
  getLocalReviewerStatus: () =>
    request<LocalReviewerStatus>("GET", "/approval-rules/reviewer/status"),
  downloadDefaultReviewer: (model_dir?: string | null) =>
    request<LocalReviewerActionResult>("POST", "/approval-rules/reviewer/download", {
      model_dir: model_dir || null,
    }),
  reloadLocalReviewer: (model_dir?: string | null) =>
    request<LocalReviewerActionResult>("POST", "/approval-rules/reviewer/reload", {
      model_dir: model_dir || null,
    }),
};

/** Client-side mirror of `suggest_rule_pattern` for instant inline approval card suggestions. */
export function suggestRuleForCall(
  toolName: string,
  args: unknown,
  workspaceRoot?: string | null,
): { matchType: ApprovalMatchType; pattern: string } {
  const obj = args && typeof args === "object" ? (args as Record<string, unknown>) : {};
  if (toolName === "run_command") {
    const cmd = typeof obj.command === "string" ? obj.command.trim() : "";
    const parts = cmd.split(/\s+/).filter(Boolean);
    if (parts.length === 0) return { matchType: "prefix", pattern: "*" };
    if (parts.length >= 2 && !parts[1].startsWith("-")) {
      return { matchType: "prefix", pattern: `${parts[0]} ${parts[1]}` };
    }
    return { matchType: "prefix", pattern: parts[0] };
  }
  if (["read_file", "write_file", "edit_file", "save_attachment", "glob", "grep_files"].includes(toolName)) {
    let raw = typeof obj.path === "string" ? obj.path : typeof obj.file_path === "string" ? obj.file_path : "";
    raw = raw.trim().replace(/\\/g, "/");
    if (workspaceRoot) {
      const ws = workspaceRoot.trim().replace(/\\/g, "/").replace(/\/+$/, "");
      if (raw.startsWith(`${ws}/`)) raw = raw.slice(ws.length + 1);
    }
    raw = raw.replace(/^\.\//, "");
    return { matchType: "glob", pattern: raw || "**/*" };
  }
  return { matchType: "exact", pattern: "*" };
}

/** Suggests a rule from an Inspector `approval_evaluated` log payload. */
export function suggestRuleFromTarget(
  toolName: string,
  target: string,
): { matchType: ApprovalMatchType; pattern: string } {
  if (toolName === "run_command") {
    const parts = target.trim().split(/\s+/).filter(Boolean);
    if (parts.length >= 2 && !parts[1].startsWith("-")) {
      return { matchType: "prefix", pattern: `${parts[0]} ${parts[1]}` };
    }
    return { matchType: "prefix", pattern: parts[0] || "*" };
  }
  if (["read_file", "write_file", "edit_file", "save_attachment", "glob", "grep_files"].includes(toolName)) {
    return { matchType: "glob", pattern: target || "**/*" };
  }
  return { matchType: "exact", pattern: "*" };
}
